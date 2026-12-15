use crate::lifecycle_support;
use crate::playback_sim;
use crate::studio_e2e_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use lifecycle_support::Temp;
use purloom_app::lifecycle::{create_project, Choice, Generation};
use purloom_app::studio::{
    PlaybackFactory, PreviewLoad, PreviewProgress, PreviewRead, PreviewState, PreviewVolumeAction,
    Request, Services, Studio, StudioEvent,
};
use purloom_app::{
    ActionId, ActionRegistry, AppAction, Applied, BackendEvent, ExportRequest, PlaybackState,
};
use purloom_audio_io::{AssetStore, OutputFormat, Pcm, DEFAULT_BUDGET_BYTES};
use purloom_core::{AssetId, Command, Project, Tick, TrackId};
use purloom_engine::{ExportRange, ExportRate};
use studio_e2e_support::device::{factory, Devices, MS};
use studio_e2e_support::gestures::ctx;
use studio_e2e_support::{notices, tone, Session};

const RATE: u32 = 48_000;
const RAMP: usize = 480;
const SECOND: u64 = 1_000 * MS;
const OUTPUT_CHANGED: &str =
    "The audio output changed while the file was loading. Press Preview to try again.";
const NO_OUTPUT: &str = "No audio output is available. Check your audio device.";
const SLOW_READ: &str = "Preview stopped: the audio file could not be read fast enough.";
const GONE_FILE: &str = "Preview stopped: the audio file is no longer available.";
const RESTART_OUTPUT: &str = "The audio output stopped working and stays silent. Choose View > Restart Audio Output to hear previews.";

fn session(name: &str, load: Option<PreviewLoad>, attached: bool) -> Session {
    with_device(name, load, |devices| {
        attached.then(|| factory(RATE, devices))
    })
}

fn with_device(
    name: &str,
    load: Option<PreviewLoad>,
    playback: impl FnOnce(&Devices) -> Option<PlaybackFactory>,
) -> Session {
    with_services(name, load, playback, |_| {})
}

fn with_services(
    name: &str,
    load: Option<PreviewLoad>,
    playback: impl FnOnce(&Devices) -> Option<PlaybackFactory>,
    configure: impl FnOnce(&mut Services),
) -> Session {
    let temp = Temp::new(name);
    let devices = Devices::default();
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&wakes);
    let mut services = Services::headless();
    services.wake = Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    services.playback = playback(&devices);
    services.preview = load;
    configure(&mut services);
    Session {
        studio: Studio::empty(services),
        devices,
        wakes,
        temp,
        now: 0.0,
        trail: Vec::new(),
    }
}

fn song_in(mut session: Session, files: &[(&str, usize)]) -> Session {
    let folder = session.path("song");
    let created = session.studio.request(Request::New { folder });
    assert_eq!(created, Applied::default());
    let incoming = session.path("incoming");
    let paths: Vec<PathBuf> = files
        .iter()
        .enumerate()
        .map(|(seed, (file, frames))| tone(&incoming.join(file), *frames, RATE, seed as u64 + 1))
        .collect();
    let generation = session.studio.generation();
    let imported = session.studio.import_project_audio(generation, paths);
    assert_eq!(imported, Applied::default());
    session.idle();
    if session.devices.count() > 0 {
        session.settle();
    }
    session.events();
    session
}

fn song(name: &str, load: Option<PreviewLoad>, files: &[(&str, usize)]) -> Session {
    song_in(session(name, load, true), files)
}

fn gain_song(name: &str, files: &[(&str, usize)]) -> Session {
    let session = with_device(name, None, |devices| {
        Some(ready_together::recording_port(
            devices,
            Default::default(),
            Default::default(),
        ))
    });
    song_in(session, files)
}

fn stream_song(
    name: &str,
    files: &[(&str, usize)],
    configure: impl FnOnce(&mut Services),
) -> Session {
    let session = with_services(
        name,
        None,
        |devices| {
            Some(ready_together::recording_port(
                devices,
                Default::default(),
                Default::default(),
            ))
        },
        |services| {
            services.preview_budget_bytes = 16 << 10;
            configure(services);
        },
    );
    song_in(session, files)
}

const GATE_TIMEOUT: &str = "the gate timed out and freed the reader by itself";

struct Hold {
    armed: Arc<AtomicBool>,
    open: mpsc::Sender<()>,
    lapsed: Arc<AtomicBool>,
    handed_back: Arc<AtomicUsize>,
}

impl Hold {
    fn arm(&self) {
        self.armed.store(true, Ordering::Release);
    }

    fn handed_back(&self) -> usize {
        self.handed_back.load(Ordering::SeqCst)
    }

    fn release(&self) {
        assert!(!self.lapsed.load(Ordering::SeqCst), "{GATE_TIMEOUT}");
        self.open.send(()).unwrap();
    }
}

fn holding() -> (Hold, impl FnOnce(&mut Services)) {
    let armed = Arc::new(AtomicBool::new(false));
    let lapsed = Arc::new(AtomicBool::new(false));
    let handed_back = Arc::new(AtomicUsize::new(0));
    let (open, shut) = mpsc::channel::<()>();
    let shut = Mutex::new(shut);
    let flag = Arc::clone(&armed);
    let timed_out = Arc::clone(&lapsed);
    let returned = Arc::clone(&handed_back);
    let configure = move |services: &mut Services| {
        let wake = Arc::clone(&services.wake);
        services.wake = Arc::new(move || {
            let reader = thread::current().name() == Some("purloom-preview");
            if reader && flag.swap(false, Ordering::AcqRel) {
                let waited = shut.lock().unwrap().recv_timeout(Duration::from_secs(30));
                if matches!(waited, Err(mpsc::RecvTimeoutError::Timeout)) {
                    timed_out.store(true, Ordering::SeqCst);
                }
            }
            wake();
            if reader {
                returned.fetch_add(1, Ordering::SeqCst);
            }
        });
    };
    (
        Hold {
            armed,
            open,
            lapsed,
            handed_back,
        },
        configure,
    )
}

fn wait_for(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        thread::sleep(Duration::from_millis(1));
    }
}

struct Frozen {
    polls: Arc<AtomicUsize>,
    handed_back: Arc<AtomicUsize>,
    lapsed: Arc<AtomicBool>,
    open: mpsc::Sender<()>,
}

impl Frozen {
    fn polls(&self) -> usize {
        self.polls.load(Ordering::SeqCst)
    }

    fn handed_back(&self) -> usize {
        self.handed_back.load(Ordering::SeqCst)
    }

    fn release(&self) {
        assert!(!self.lapsed.load(Ordering::SeqCst), "{GATE_TIMEOUT}");
        self.open.send(()).unwrap();
    }
}

fn freezing(request: u64, at: usize) -> (Frozen, impl FnOnce(&mut Services)) {
    let polls = Arc::new(AtomicUsize::new(0));
    let handed_back = Arc::new(AtomicUsize::new(0));
    let lapsed = Arc::new(AtomicBool::new(false));
    let (open, shut) = mpsc::channel::<()>();
    let shut = Mutex::new(shut);
    let reading = Arc::new(AtomicU64::new(0));
    let seen = Arc::clone(&polls);
    let returned = Arc::clone(&handed_back);
    let timed_out = Arc::clone(&lapsed);
    let configure = move |services: &mut Services| {
        let last = Arc::clone(&reading);
        services.preview_poll = Some(Arc::new(move |polled: u64| {
            reading.store(polled, Ordering::SeqCst);
            if polled == request && seen.fetch_add(1, Ordering::SeqCst) + 1 == at {
                let waited = shut.lock().unwrap().recv_timeout(Duration::from_secs(30));
                if matches!(waited, Err(mpsc::RecvTimeoutError::Timeout)) {
                    timed_out.store(true, Ordering::SeqCst);
                }
            }
        }));
        let wake = Arc::clone(&services.wake);
        services.wake = Arc::new(move || {
            wake();
            if thread::current().name() == Some("purloom-preview")
                && last.load(Ordering::SeqCst) == request
            {
                returned.fetch_add(1, Ordering::SeqCst);
            }
        });
    };
    (
        Frozen {
            polls,
            handed_back,
            lapsed,
            open,
        },
        configure,
    )
}

fn asset(session: &Session, name: &str) -> AssetId {
    let assets = session.studio.project().assets();
    let found = assets.values().find(|asset| asset.rel_path.ends_with(name));
    found.map(|asset| asset.id).expect("an imported asset")
}

fn play(session: &mut Session, asset: AssetId) {
    assert_eq!(session.studio.preview_asset(asset), Applied::default());
    session.until("the preview plays", |studio| {
        studio.preview() == Some((asset, PreviewState::Playing))
    });
}

fn decoded(session: &Session, asset: AssetId) -> Arc<Pcm> {
    let folder = session.studio.folder().unwrap().to_path_buf();
    let record = session
        .studio
        .project()
        .assets()
        .get(&asset)
        .unwrap()
        .clone();
    AssetStore::new(folder, DEFAULT_BUDGET_BYTES)
        .ensure(&record, RATE)
        .unwrap()
}

fn quiet_about_previews(events: &[StudioEvent]) -> bool {
    let texts = notices(events);
    texts
        .iter()
        .all(|text| !text.to_lowercase().contains("preview"))
}

fn silent(samples: &[f32]) -> bool {
    samples.iter().all(|sample| sample.to_bits() == 0)
}

fn tree(root: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            if meta.is_dir() {
                pending.push(entry.path());
            } else {
                found.push((entry.path(), meta.len(), meta.modified().unwrap()));
            }
        }
    }
    found.sort();
    found
}

struct Before {
    project: Project,
    undo: usize,
    dirty: bool,
    edits: u64,
    generation: Generation,
    files: Vec<(PathBuf, u64, SystemTime)>,
}

impl Before {
    fn of(session: &Session) -> Self {
        let studio = &session.studio;
        Self {
            project: studio.project().snapshot(),
            undo: studio.history().undo_len(),
            dirty: studio.is_dirty(),
            edits: studio.edits(),
            generation: studio.generation(),
            files: tree(studio.folder().unwrap()),
        }
    }

    fn assert_unchanged(&self, session: &Session) {
        let studio = &session.studio;
        assert_eq!(&self.project, studio.project());
        assert_eq!(self.undo, studio.history().undo_len());
        assert_eq!(self.dirty, studio.is_dirty());
        assert_eq!(self.edits, studio.edits());
        assert_eq!(self.generation, studio.generation());
        assert_eq!(self.files, tree(studio.folder().unwrap()));
    }
}

struct Gate {
    release: mpsc::Sender<()>,
    log: Arc<Mutex<Vec<AssetId>>>,
}

impl Gate {
    fn seen(&self) -> usize {
        self.log.lock().unwrap().len()
    }

    fn open(&self) {
        self.release.send(()).unwrap();
    }
}

fn gated() -> (PreviewLoad, Gate) {
    let (release, shut) = mpsc::channel::<()>();
    let log: Arc<Mutex<Vec<AssetId>>> = Arc::default();
    let seen = Arc::clone(&log);
    let load: PreviewLoad = Box::new(move |read: &PreviewRead| {
        seen.lock().unwrap().push(read.asset.id);
        shut.recv_timeout(Duration::from_secs(30))
            .map_err(|_| "the test gate stayed shut".to_owned())?;
        Ok(Arc::new(
            Pcm::new(1, vec![0.5_f32; 20_000].into_boxed_slice()).unwrap(),
        ))
    });
    (load, Gate { release, log })
}

#[test]
fn a_project_sample_previews_through_the_open_device_and_changes_nothing() {
    let mut session = song("preview-plain", None, &[("kick.wav", 96_000)]);
    let kick = asset(&session, "kick.wav");
    let before = Before::of(&session);

    assert_eq!(session.studio.preview(), None);
    assert_eq!(session.studio.preview_asset(kick), Applied::default());
    assert_eq!(
        session.studio.preview(),
        Some((kick, PreviewState::Loading))
    );
    session.until("the preview plays", |studio| {
        studio.preview() == Some((kick, PreviewState::Playing))
    });
    let wanted = decoded(&session, kick);
    let out = session.device().render(4_800);
    for frame in RAMP..4_800 {
        assert_eq!(out[2 * frame], wanted.samples[frame], "left {frame}");
        assert_eq!(out[2 * frame + 1], wanted.samples[frame], "right {frame}");
    }
    assert!(out[..2 * RAMP].iter().any(|sample| *sample != 0.0));

    session.studio.stop_preview();
    assert_eq!(session.studio.preview(), None);
    let fade = session.device().render(2_000);
    assert_eq!(fade[0], wanted.samples[4_800]);
    assert!(silent(&fade[2 * RAMP..]));

    before.assert_unchanged(&session);
    assert!(notices(&session.events()).is_empty());
}

fn reroute_to(session: &mut Session, rate: u32) {
    let device = session.device();
    device.sim.set_rate(rate);
    device.sim.emit(BackendEvent::Rerouted);
    session.until_audio("the new output runs", |status| {
        status.state == PlaybackState::Running && status.rate == Some(rate)
    });
}

#[test]
fn external_sample_streams_over_budget_and_stops_without_becoming_an_asset() {
    let mut session = stream_song("preview-external-stream", &[("song.wav", 1_200)], |_| {});
    let path = tone(&session.path("external.wav"), 9_600, RATE, 19);
    let before = session.studio.project().snapshot();
    session.studio.preview_file(&path);
    session.until("external sample resolves", |studio| {
        studio.preview_progress().is_some() || studio.preview_request().is_none()
    });
    let state = session
        .studio
        .preview_file_path()
        .map(|(p, s)| (p.to_owned(), s));
    assert_eq!(
        state,
        Some((path, PreviewState::Playing)),
        "{:?}",
        notices(&session.events())
    );
    assert!(!silent(&session.device().render(4_096)));
    session.studio.stop_preview();
    assert!(silent(&session.device().render(2_000)[2 * RAMP..]));
    assert!(session.studio.preview_request().is_none());
    assert_eq!(session.studio.project(), &before);
}

#[cfg(target_os = "linux")]
#[test]
fn external_sample_reads_no_wav_data_on_dispatch_and_streams_before_a_full_scan() {
    fn read_count() -> Option<u64> {
        fs::read_to_string("/proc/thread-self/io")
            .ok()?
            .lines()
            .find_map(|line| line.strip_prefix("rchar: ")?.parse().ok())
    }
    let first_wake = Arc::new(AtomicU64::new(u64::MAX));
    let reads = Arc::clone(&first_wake);
    let mut session = stream_song(
        "external-wav-read-ahead",
        &[("song.wav", 1_200)],
        |services| {
            let wake = Arc::clone(&services.wake);
            services.wake = Arc::new(move || {
                if thread::current().name() == Some("purloom-preview") {
                    reads.fetch_min(read_count().unwrap_or(u64::MAX), Ordering::SeqCst);
                }
                wake();
            });
        },
    );
    let path = tone(&session.path("large.wav"), 144_000, RATE, 3);
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(8 << 20)
        .unwrap();
    let Some(before) = read_count() else {
        return;
    };
    session.studio.preview_file(&path);
    let ui_read = read_count().unwrap().saturating_sub(before);
    session.until("large sample becomes audible", |s| {
        s.preview_progress().is_some() || s.preview_request().is_none()
    });
    assert!(
        session.studio.preview_progress().is_some(),
        "{:?}",
        session.events()
    );
    wait_for("sample reader never reported its first block", || {
        first_wake.load(Ordering::SeqCst) != u64::MAX
    });
    let worker_read = first_wake.load(Ordering::SeqCst);
    assert!(!silent(&session.device().render(2_048)));
    session.studio.stop_preview();
    assert!(
        ui_read < 4096 && worker_read < 1 << 20,
        "dispatch read {ui_read} bytes, reader consumed {worker_read} before its first block"
    );
}

#[test]
fn external_sample_replacement_does_not_wait_for_a_held_header_or_replay_its_failure() {
    let (frozen, configure) = freezing(1, 1);
    let mut session = stream_song("external-wav-header", &[("song.wav", 1_200)], configure);
    let corrupt = session.path("bad-header.wav");
    fs::write(&corrupt, b"not a WAV").unwrap();
    let next = tone(&session.path("next.wav"), 2_400, RATE, 28);
    session.studio.preview_file(&corrupt);
    assert_eq!(
        session.studio.preview_file_path(),
        Some((corrupt.as_path(), PreviewState::Loading))
    );
    session.until("external reader paused before opening", |_| {
        frozen.polls() == 1
    });
    session.studio.preview_file(&next);
    session.until("next file plays before the old header returns", |s| {
        s.preview_progress().is_some() || s.preview_request().is_none()
    });
    assert_eq!(
        session.studio.preview_file_path(),
        Some((next.as_path(), PreviewState::Playing))
    );
    assert!(!silent(&session.device().render(1_000)));
    frozen.release();
    for _ in 0..10 {
        session.poll();
    }
    assert_eq!(
        session.studio.preview_file_path(),
        Some((next.as_path(), PreviewState::Playing))
    );
    assert!(quiet_about_previews(&session.events()));
}

#[test]
fn external_sample_held_across_project_reopen_never_reaches_either_output() {
    let (frozen, configure) = freezing(1, 1);
    let mut session = stream_song("external-wav-reopen", &[("song.wav", 1_200)], configure);
    let path = tone(&session.path("waiting.wav"), 9_600, RATE, 72);
    let other = session.path("other");
    create_project(&other).unwrap();
    let old = session.device();
    let generation = session.studio.generation();
    session.studio.preview_file(&path);
    session.until("external reader held", |_| frozen.polls() == 1);
    session.studio.request(Request::Open { folder: other });
    if session.studio.question().is_some() {
        session.studio.answer(Choice::Discard);
    }
    session.until("another project opens", |s| s.generation() != generation);
    assert!(session.studio.preview_request().is_none());
    frozen.release();
    session.until("old reader went idle", |_| frozen.handed_back() == 1);
    session.settle();
    assert!(session.studio.preview_file_path().is_none());
    assert!(silent(&old.render(2_000)));
    assert!(silent(&session.device().render(2_000)));
    assert!(quiet_about_previews(&session.events()));
}

#[cfg(unix)]
#[test]
fn external_sample_rejects_symlinks_and_files_over_the_bound_without_starting_cue() {
    let mut session = stream_song("external-wav-refuse", &[("song.wav", 1_200)], |_| {});
    let path = tone(&session.path("sample.wav"), 9_600, RATE, 13);
    let link = session.path("link.wav");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    for file in [&link, &path] {
        if file == &path {
            fs::OpenOptions::new()
                .write(true)
                .open(file)
                .unwrap()
                .set_len((4_u64 << 30) + 1)
                .unwrap();
        }
        session.studio.preview_file(file);
        session.until("untrusted or oversized sample answered", |s| {
            s.preview_progress().is_some() || s.preview_request().is_none()
        });
        assert!(session.studio.preview_request().is_none());
        assert!(silent(&session.device().render(2_000)));
        assert!(!notices(&session.events()).is_empty());
    }
}

#[test]
fn external_sample_vanishing_after_ready_reports_once_without_sounding() {
    let (hold, configure) = holding();
    let mut session = stream_song("external-wav-delivery", &[("song.wav", 1_200)], configure);
    let path = tone(&session.path("gone.wav"), 2_400, RATE, 10);
    hold.arm();
    session.studio.preview_file(&path);
    wait_for("reader queued audio before delivery", || {
        !hold.armed.load(Ordering::Acquire)
    });
    fs::remove_file(&path).unwrap();
    hold.release();
    session.until("ready sample delivery rejected", |s| {
        s.preview_request().is_none() || s.preview_progress().is_some()
    });
    assert!(session.studio.preview_request().is_none());
    assert!(silent(&session.device().render(2_000)));
    let events = session.events();
    assert_eq!(
        notices(&events)
            .iter()
            .filter(|text| text.contains("gone.wav"))
            .count(),
        1,
        "{events:?}"
    );
}

#[test]
fn a_wav_over_the_budget_matches_the_whole_file_path_at_both_output_rates() {
    let files = [("sample.wav", 9_600)];
    let mut whole = gain_song("preview-whole-reference", &files);
    let mut streaming = stream_song("preview-stream-comparison", &files, |_| {});
    let whole_asset = asset(&whole, "sample.wav");
    let streamed_asset = asset(&streaming, "sample.wav");
    for rate in [RATE, 44_100] {
        if rate != RATE {
            reroute_to(&mut whole, rate);
            reroute_to(&mut streaming, rate);
        }
        play(&mut whole, whole_asset);
        play(&mut streaming, streamed_asset);
        let reference = whole.device().render(10_000);
        let result = streaming.device().render(10_000);
        assert_eq!(reference.len(), result.len());
        assert!(!silent(&result));
        for (index, (expected, actual)) in reference.iter().zip(&result).enumerate() {
            if rate == RATE {
                assert_eq!(expected.to_bits(), actual.to_bits(), "sample {index}");
            } else {
                assert!((*expected - *actual).abs() <= 1.0e-6_f32, "sample {index}");
            }
        }
        for session in [&mut whole, &mut streaming] {
            session.until("the file ends", |studio| studio.preview().is_none());
            assert!(quiet_about_previews(&session.events()));
        }
    }
}

#[test]
fn stopping_a_pending_stream_drops_its_late_result_and_starts_the_replacement() {
    let (frozen, configure) = freezing(1, 3);
    let mut session = stream_song(
        "preview-stream-stop-loading",
        &[("old.wav", 144_000), ("next.wav", 2_400)],
        configure,
    );
    let old = asset(&session, "old.wav");
    let next = asset(&session, "next.wav");
    session.studio.preview_asset(old);
    assert_eq!(session.studio.preview(), Some((old, PreviewState::Loading)));
    session.until("the reader is inside the file", |_| frozen.polls() == 3);

    session.studio.stop_preview();
    assert_eq!(session.studio.preview(), None);
    assert!(silent(&session.device().render(2_000)));
    frozen.release();
    session.until("the stopped request hands its own reader back", |_| {
        frozen.handed_back() == 1
    });
    assert_eq!(frozen.polls(), 3);

    play(&mut session, next);
    let expected = decoded(&session, next);
    let heard = session.device().render(2_000);
    assert_eq!(heard[2 * RAMP].to_bits(), expected.samples[RAMP].to_bits());
    assert!(quiet_about_previews(&session.events()));
}

#[test]
fn a_replacement_does_not_wait_for_an_old_read_that_is_stuck_in_the_file() {
    let (frozen, configure) = freezing(1, 3);
    let mut session = stream_song(
        "preview-stream-stuck-read",
        &[("old.wav", 144_000), ("next.wav", 2_400)],
        configure,
    );
    let old = asset(&session, "old.wav");
    let next = asset(&session, "next.wav");
    session.studio.preview_asset(old);
    session.until("the reader is inside the file", |_| frozen.polls() == 3);

    session.studio.stop_preview();
    assert_eq!(session.studio.preview(), None);
    play(&mut session, next);
    let expected = decoded(&session, next);
    let heard = session.device().render(2_000);
    assert_eq!(heard[2 * RAMP].to_bits(), expected.samples[RAMP].to_bits());

    frozen.release();
    for _ in 0..10 {
        session.poll();
    }
    assert_eq!(
        session.studio.preview(),
        Some((next, PreviewState::Playing))
    );
    assert!(quiet_about_previews(&session.events()));
}

#[test]
fn a_replacement_cannot_decode_beyond_the_total_while_a_stuck_decode_keeps_its_share() {
    let (frozen, freeze) = freezing(1, 20);
    let mut session = stream_song(
        "preview-stuck-decode-budget",
        &[("old.wav", 144_000), ("next.wav", 144_000)],
        |services| {
            freeze(services);
            services.preview_budget_bytes = 1 << 20;
        },
    );
    let old = asset(&session, "old.wav");
    let next = asset(&session, "next.wav");
    assert_eq!(session.studio.preview_asset(old), Applied::default());
    session.until("the first read is inside its decode", |_| {
        frozen.polls() == 20
    });

    session.studio.stop_preview();
    assert_eq!(session.studio.preview_asset(next), Applied::default());
    session.until("the replacement is answered", |studio| {
        studio.preview() != Some((next, PreviewState::Loading))
    });
    assert_eq!(session.studio.preview(), None);
    let events = session.events();
    let refused = notices(&events)
        .iter()
        .any(|text| text.contains("too large"));
    assert!(refused, "{events:?}");

    frozen.release();
    play(&mut session, next);
    let expected = decoded(&session, next);
    let heard = session.device().render(2_000);
    assert_eq!(heard[2 * RAMP].to_bits(), expected.samples[RAMP].to_bits());
    assert!(quiet_about_previews(&session.events()));
}

#[test]
fn a_stream_starts_before_the_end_of_the_file_and_stop_releases_the_reader() {
    let mut session = stream_song(
        "preview-stream-stop-playing",
        &[("old.wav", 144_000), ("next.wav", 2_400)],
        |_| {},
    );
    let old = asset(&session, "old.wav");
    let next = asset(&session, "next.wav");
    play(&mut session, old);
    let device = session.device();
    assert!(!silent(&device.render(1_000)));
    let progress = session.studio.preview_progress().unwrap();
    assert_eq!(progress.played_frames, 1_000);
    assert_eq!(progress.total_frames, 144_000);

    session.studio.stop_preview();
    assert_eq!(session.studio.preview(), None);
    assert!(silent(&device.render(2_000)[2 * RAMP..]));
    play(&mut session, next);
    assert!(!silent(&device.render(1_000)));
    assert!(quiet_about_previews(&session.events()));
}

#[test]
fn stopping_a_stream_whose_ring_is_nearly_drained_still_fades_over_the_whole_ramp() {
    let (hold, configure) = holding();
    let mut session = stream_song(
        "preview-stream-drained-stop",
        &[("long.wav", 144_000)],
        configure,
    );
    let long = asset(&session, "long.wav");
    let pcm = decoded(&session, long);
    hold.arm();
    play(&mut session, long);
    let device = session.device();
    assert!(!silent(&device.render(12_000)));

    session.studio.stop_preview();
    let fade = device.render(2_000);
    let inverse = 1.0_f32 / RAMP as f32;
    for frame in 0..RAMP {
        let source = if frame < 288 { 12_000 + frame } else { 12_287 };
        let gain = if frame == 0 {
            1.0
        } else {
            (RAMP - frame) as f32 * inverse
        };
        let expected = pcm.samples[source] * gain;
        assert_eq!(
            fade[2 * frame].to_bits(),
            expected.to_bits(),
            "left {frame}"
        );
        assert_eq!(
            fade[2 * frame + 1].to_bits(),
            expected.to_bits(),
            "right {frame}"
        );
    }
    assert!(silent(&fade[2 * RAMP..]));
    hold.release();
}

#[test]
fn moving_the_playing_file_releases_the_stream_and_reports_it_missing() {
    let mut session = stream_song("preview-stream-missing", &[("long.wav", 144_000)], |_| {});
    let long = asset(&session, "long.wav");
    play(&mut session, long);
    let device = session.device();
    assert!(!silent(&device.render(1_000)));

    let record = &session.studio.project().assets()[&long];
    let path = session.studio.folder().unwrap().join(&record.rel_path);
    fs::rename(path, session.path("moved.wav")).unwrap();
    session.until("the missing stream stops", |studio| {
        studio.preview().is_none()
    });
    let events = session.events();
    assert!(notices(&events).contains(&"Preview stopped: the audio file is no longer available."));
    assert!(silent(&device.render(2_000)[2 * RAMP..]));
}

#[test]
fn a_file_moved_after_its_last_frame_was_queued_is_still_reported_gone() {
    let (hold, configure) = holding();
    let mut session = stream_song("preview-stream-tail", &[("tail.wav", 9_600)], configure);
    let tail = asset(&session, "tail.wav");
    hold.arm();
    play(&mut session, tail);
    let record = &session.studio.project().assets()[&tail];
    let path = session.studio.folder().unwrap().join(&record.rel_path);
    fs::rename(path, session.path("moved.wav")).unwrap();
    let device = session.device();
    assert!(!silent(&device.render(10_000)));

    hold.release();
    session.until("the removal is reported", |studio| {
        studio.preview().is_none()
    });
    let events = session.events();
    assert!(
        notices(&events).contains(&"Preview stopped: the audio file is no longer available."),
        "{events:?}"
    );
}

#[test]
fn a_reader_freed_after_a_stop_observes_the_cancellation_before_its_last_file_check() {
    let (hold, hold_reader) = holding();
    let polls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&polls);
    let mut session = stream_song(
        "preview-stream-stop-at-tail",
        &[("tail.wav", 9_600)],
        move |services| {
            hold_reader(services);
            services.preview_poll = Some(Arc::new(move |_: u64| {
                counted.fetch_add(1, Ordering::SeqCst);
            }));
        },
    );
    let tail = asset(&session, "tail.wav");
    hold.arm();
    play(&mut session, tail);
    assert!(!silent(&session.device().render(10_000)));
    session.studio.stop_preview();
    let before = polls.load(Ordering::SeqCst);

    hold.release();
    wait_for("the stopped reader hands back", || hold.handed_back() == 2);
    assert!(polls.load(Ordering::SeqCst) > before);
}

#[test]
fn a_file_cut_short_while_it_streams_is_reported_gone() {
    let (hold, configure) = holding();
    let mut session = stream_song("preview-stream-cut", &[("long.wav", 144_000)], configure);
    let long = asset(&session, "long.wav");
    hold.arm();
    play(&mut session, long);
    let record = &session.studio.project().assets()[&long];
    let path = session.studio.folder().unwrap().join(&record.rel_path);
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_len(30_000).unwrap();

    hold.release();
    session.until("the cut file stops the stream", |studio| {
        studio.preview().is_none()
    });
    let events = session.events();
    assert!(
        notices(&events).contains(&"Preview stopped: the audio file is no longer available."),
        "{events:?}"
    );
    assert!(silent(&session.device().render(2_000)[2 * RAMP..]));
}

#[test]
fn a_starved_stream_stops_and_reports_the_slow_read_while_its_reader_is_still_held() {
    let (hold, configure) = holding();
    let mut session = stream_song(
        "preview-stream-underrun",
        &[("long.wav", 144_000)],
        configure,
    );
    let long = asset(&session, "long.wav");
    hold.arm();
    play(&mut session, long);
    let heard = session.device().render(24_000);
    assert!(!silent(&heard[..2 * 12_000]));
    assert!(silent(&heard[2 * 16_384..]));
    session.until("the starved stream stops", |studio| {
        studio.preview().is_none()
    });
    let events = session.events();
    assert!(notices(&events)
        .contains(&"Preview stopped: the audio file could not be read fast enough."));

    hold.release();
    for _ in 0..10 {
        session.poll();
    }
    assert_eq!(session.studio.preview(), None);
    assert!(quiet_about_previews(&session.events()));
}

#[test]
fn a_missing_file_reported_with_a_dry_ring_keeps_its_own_notice() {
    let (hold, configure) = holding();
    let mut session = stream_song(
        "preview-stream-gone-and-dry",
        &[("long.wav", 144_000)],
        configure,
    );
    let long = asset(&session, "long.wav");
    hold.arm();
    play(&mut session, long);
    let device = session.device();
    assert!(!silent(&device.render(12_032)));
    let record = &session.studio.project().assets()[&long];
    let path = session.studio.folder().unwrap().join(&record.rel_path);
    fs::rename(path, session.path("moved.wav")).unwrap();
    thread::sleep(Duration::from_millis(100));

    hold.release();
    wait_for("the reader reports the missing file", || {
        hold.handed_back() == 2
    });
    assert!(silent(&device.render(512)[2 * 256..]));
    session.poll();
    assert_eq!(session.studio.preview(), None);
    let events = session.events();
    assert!(notices(&events).contains(&GONE_FILE), "{events:?}");
    assert!(!notices(&events).contains(&SLOW_READ), "{events:?}");
}

#[test]
fn a_stream_that_runs_dry_in_its_last_block_stops_with_the_slow_read_notice() {
    let (hold, configure) = holding();
    let mut session = stream_song(
        "preview-stream-last-block",
        &[("tail.wav", 12_400)],
        configure,
    );
    let tail = asset(&session, "tail.wav");
    hold.arm();
    play(&mut session, tail);
    let device = session.device();
    assert!(!silent(&device.render(12_288)));
    assert!(silent(&device.render(256)));
    for _ in 0..10 {
        session.poll();
    }
    assert_eq!(session.studio.preview(), None);
    let events = session.events();
    assert!(notices(&events).contains(&SLOW_READ), "{events:?}");
    hold.release();
}

#[test]
fn stop_and_a_replacement_do_not_wait_for_a_reader_held_after_the_prebuffer() {
    let (hold, configure) = holding();
    let mut session = stream_song(
        "preview-stream-held-replace",
        &[("old.wav", 144_000), ("next.wav", 2_400)],
        configure,
    );
    let old = asset(&session, "old.wav");
    let next = asset(&session, "next.wav");
    hold.arm();
    play(&mut session, old);
    let device = session.device();
    assert!(!silent(&device.render(1_000)));

    session.studio.stop_preview();
    assert_eq!(session.studio.preview(), None);
    play(&mut session, next);
    let expected = decoded(&session, next);
    let heard = device.render(2_000);
    assert_eq!(
        heard[2 * 2 * RAMP].to_bits(),
        expected.samples[RAMP].to_bits()
    );

    hold.release();
    for _ in 0..10 {
        session.poll();
    }
    assert_eq!(
        session.studio.preview(),
        Some((next, PreviewState::Playing))
    );
    assert!(quiet_about_previews(&session.events()));
}

#[test]
fn a_stream_is_cancelled_on_reroute_and_restart_and_the_next_start_keeps_its_gain() {
    let mut session = stream_song("preview-stream-rate", &[("long.wav", 144_000)], |_| {});
    let long = asset(&session, "long.wav");
    session
        .studio
        .adjust_preview_volume(PreviewVolumeAction::SetDb(-12.0));
    play(&mut session, long);
    let device = session.device();
    assert!(!silent(&device.render(1_000)));

    let rate = 44_100;
    reroute_to(&mut session, rate);
    assert_eq!(session.studio.preview(), None);
    assert!(silent(&device.render(1_000)));
    play(&mut session, long);
    let pcm = AssetStore::new(
        session.studio.folder().unwrap().to_path_buf(),
        DEFAULT_BUDGET_BYTES,
    )
    .ensure(&session.studio.project().assets()[&long], rate)
    .unwrap();
    let gain = 10.0_f32.powf(-12.0 / 20.0);
    let heard = device.render(1_000);
    assert_eq!(heard[2 * RAMP], pcm.samples[RAMP] * gain);

    session.studio.restart_audio();
    assert_eq!(session.studio.preview(), None);
    device.advance(SECOND);
    session.until_audio("the restarted output runs", |status| {
        status.state == PlaybackState::Running && !status.compiling
    });
    assert!(silent(&device.render(1_000)));
    play(&mut session, long);
    assert_eq!(device.render(1_000)[2 * RAMP], pcm.samples[RAMP] * gain);
}

#[test]
fn preview_volume_commands_and_direct_adjustments_leave_the_saved_project_alone() {
    use AppAction::{MutePreview, PreviewVolumeDown, PreviewVolumeUp, ResetPreviewVolume};
    use PreviewVolumeAction::SetDb;

    let mut session = gain_song("preview-volume-commands", &[("kick.wav", 4_800)]);
    assert_eq!(session.studio.request(Request::Save), Applied::default());
    session.until("the save lands", |studio| {
        !studio.jobs().saving && !studio.is_dirty()
    });
    let before = Before::of(&session);
    let studio = &mut session.studio;
    let redo = studio.history().redo_len();
    assert_eq!(studio.preview_volume().label(), "+0.0 dB");
    assert_eq!(studio.preview(), None);
    assert!(studio.adjust_preview_volume(SetDb(-90.0)));
    assert_eq!(studio.preview_volume().db(), -48.0);
    assert!(!studio.adjust_preview_volume(SetDb(-90.0)));
    assert!(!studio.adjust_preview_volume(SetDb(f32::NAN)));
    assert!(!studio.adjust_preview_volume(SetDb(f32::INFINITY)));
    assert!(studio.adjust_preview_volume(SetDb(10.0)));
    assert_eq!(studio.preview_volume().db(), 0.0);
    assert!(studio.adjust_preview_volume(SetDb(-48.0)));

    for (action, id, label) in [
        (PreviewVolumeDown, "preview_volume_down", "-inf dB"),
        (PreviewVolumeUp, "preview_volume_up", "-48.0 dB"),
        (PreviewVolumeUp, "preview_volume_up", "-47.0 dB"),
        (MutePreview, "preview_volume_mute", "Muted"),
        (MutePreview, "preview_volume_mute", "-47.0 dB"),
        (ResetPreviewVolume, "preview_volume_reset", "+0.0 dB"),
    ] {
        assert!(studio.can(action));
        assert_eq!(action.shortcut_id(), Some(id));
        let defaults = ActionRegistry::builtins();
        let action_id = ActionId::builtin(id);
        assert!(defaults.trigger_labels(&action_id, false).is_empty());
        assert!(defaults.trigger_labels(&action_id, true).is_empty());
        assert!(ActionRegistry::with_shortcut_overrides(vec![(
            action_id,
            vec!["Alt+M".parse().unwrap()],
        )])
        .is_ok());
        assert_eq!(studio.perform(action, ctx()), Applied::default());
        assert_eq!(studio.preview_volume().label(), label);
    }
    assert_eq!(studio.preview(), None);
    assert_eq!(studio.preview_volume_notice(), None);
    assert!(!studio.is_dirty());
    assert_eq!(studio.history().redo_len(), redo);
    before.assert_unchanged(&session);
}

#[test]
fn muted_and_off_previews_stay_silent_while_their_positions_advance() {
    use PreviewVolumeAction::{SetDb, ToggleMute};

    let mut session = gain_song("preview-volume-silence", &[("long.wav", 4_800)]);
    let long = asset(&session, "long.wav");
    let pcm = decoded(&session, long);
    let device = session.device();
    session.studio.adjust_preview_volume(SetDb(-41.0));
    session.studio.adjust_preview_volume(ToggleMute);
    play(&mut session, long);
    assert_eq!(
        session.studio.preview_volume_notice(),
        Some("Preview is muted.")
    );
    assert!(silent(&device.render(1_000)));
    assert_eq!(
        session.studio.preview_progress(),
        Some(PreviewProgress {
            played_frames: 1_000,
            total_frames: 4_800,
            sample_rate: RATE,
        })
    );
    session.studio.adjust_preview_volume(ToggleMute);
    assert_eq!(session.studio.preview_volume().db(), -41.0);
    assert_eq!(
        session.studio.preview_volume_notice(),
        Some("Preview volume is low.")
    );
    let resumed = device.render(RAMP + 1);
    assert!(!silent(&resumed));
    let settled = pcm.samples[1_000 + RAMP] * 10.0_f32.powf(-41.0 / 20.0);
    assert_eq!(resumed[2 * RAMP], settled);
    assert_eq!(
        session.studio.preview_progress().unwrap().played_frames,
        1_481
    );
    session.studio.stop_preview();
    assert_eq!(session.studio.preview_progress(), None);
    device.render(RAMP);

    session
        .studio
        .adjust_preview_volume(SetDb(f32::NEG_INFINITY));
    play(&mut session, long);
    assert_eq!(
        session.studio.preview_volume_notice(),
        Some("Preview volume is off.")
    );
    assert!(silent(&device.render(4_800)));
    assert_eq!(
        session.studio.preview_progress().unwrap().played_frames,
        4_800
    );
    session.until("the preview ends", |studio| studio.preview().is_none());
    assert_eq!(session.studio.preview_progress(), None);
    assert_eq!(session.studio.preview_volume_notice(), None);
}

#[test]
fn a_preview_that_ends_unseen_leaves_its_start_notice_for_the_frame_that_takes_it() {
    use PreviewVolumeAction::ToggleMute;

    let mut session = gain_song(
        "preview-start-notice",
        &[("short.wav", 4_800), ("gone.wav", 4_800)],
    );
    let (short, gone) = (asset(&session, "short.wav"), asset(&session, "gone.wav"));
    let folder = session.studio.folder().unwrap().to_path_buf();
    let record = session
        .studio
        .project()
        .assets()
        .get(&gone)
        .unwrap()
        .clone();
    fs::remove_file(folder.join(&record.rel_path)).unwrap();
    let device = session.device();
    assert_eq!(session.studio.take_preview_start_notice(session.now), None);

    session.studio.adjust_preview_volume(ToggleMute);
    play(&mut session, short);
    assert_eq!(session.studio.take_preview_start_notice(session.now), None);
    device.render(4_800);
    session.until("the seen preview ends", |studio| studio.preview().is_none());
    assert_eq!(session.studio.take_preview_start_notice(session.now), None);

    play(&mut session, short);
    device.render(4_800);
    session.until("the unseen preview ends", |studio| {
        studio.preview().is_none()
    });
    let frame = session.now;
    for at in [frame, frame] {
        assert_eq!(
            session.studio.take_preview_start_notice(at),
            Some("Preview is muted.")
        );
    }
    assert_eq!(session.studio.take_preview_start_notice(frame + 0.1), None);
    assert_eq!(session.studio.take_preview_start_notice(frame), None);

    play(&mut session, short);
    device.render(4_800);
    session.until("the next-request preview ends", |studio| {
        studio.preview().is_none()
    });
    let frame = session.now;
    assert_eq!(
        session.studio.take_preview_start_notice(frame),
        Some("Preview is muted.")
    );
    assert_eq!(session.studio.preview_asset(short), Applied::default());
    assert_eq!(session.studio.take_preview_start_notice(frame), None);
    session.studio.stop_preview();

    play(&mut session, short);
    device.render(4_800);
    session.until("the taken preview ends", |studio| {
        studio.preview().is_none()
    });
    let frame = session.now;
    assert_eq!(
        session.studio.take_preview_start_notice(frame),
        Some("Preview is muted.")
    );
    session.studio.stop_preview();
    assert_eq!(session.studio.take_preview_start_notice(frame), None);

    play(&mut session, short);
    device.render(4_800);
    session.until("the stopped preview ends", |studio| {
        studio.preview().is_none()
    });
    session.studio.stop_preview();
    assert_eq!(session.studio.take_preview_start_notice(session.now), None);

    play(&mut session, short);
    device.render(4_800);
    session.until("the replaced preview ends", |studio| {
        studio.preview().is_none()
    });
    assert_eq!(session.studio.preview_asset(gone), Applied::default());
    session.until("the missing file fails", |studio| {
        studio.preview().is_none()
    });
    assert_eq!(session.studio.take_preview_start_notice(session.now), None);
}

#[test]
fn muting_before_replacing_a_nearly_finished_preview_starts_the_replacement_silent() {
    let mut session = gain_song(
        "preview-mute-replacement",
        &[("old.wav", 1_001), ("new.wav", 3_000)],
    );
    let (old, new) = (asset(&session, "old.wav"), asset(&session, "new.wav"));
    let device = session.device();
    play(&mut session, old);
    assert!(!silent(&device.render(1_000)));
    assert_eq!(
        session.studio.preview_progress().unwrap().played_frames,
        1_000
    );

    assert_eq!(
        session.studio.perform(AppAction::MutePreview, ctx()),
        Applied::default()
    );
    play(&mut session, new);
    assert_eq!(
        session.studio.preview_volume_notice(),
        Some("Preview is muted.")
    );
    let out = device.render(1_000);
    assert!(silent(&out[2..]));
    assert_eq!(
        session.studio.preview_progress(),
        Some(PreviewProgress {
            played_frames: 999,
            total_frames: 3_000,
            sample_rate: RATE,
        })
    );
    assert!(silent(&device.render(2_001)));
    session.until("the muted replacement ends", |studio| {
        studio.preview().is_none()
    });
    assert_eq!(session.studio.preview_progress(), None);
}

#[test]
fn changing_the_device_rate_preserves_preview_volume_for_the_next_start() {
    let mut session = gain_song("preview-volume-reroute", &[("long.wav", 4_800)]);
    let long = asset(&session, "long.wav");
    session
        .studio
        .adjust_preview_volume(PreviewVolumeAction::SetDb(-12.0));
    play(&mut session, long);
    let device = session.device();
    device.render(1_000);

    let new_rate = 44_100;
    device.sim.set_rate(new_rate);
    device.sim.emit(BackendEvent::Rerouted);
    session.until_audio("the new output runs", |status| {
        status.state == PlaybackState::Running && status.rate == Some(new_rate)
    });
    assert_eq!(session.studio.preview(), None);
    assert_eq!(session.studio.preview_volume().label(), "-12.0 dB");
    assert!(silent(&device.render(1_000)));

    play(&mut session, long);
    let folder = session.studio.folder().unwrap().to_path_buf();
    let record = session.studio.project().assets().get(&long).unwrap();
    let pcm = AssetStore::new(folder, DEFAULT_BUDGET_BYTES)
        .ensure(record, new_rate)
        .unwrap();
    let output = device.render(480);
    let gain = 10.0_f32.powf(-12.0 / 20.0);
    for frame in 88..480 {
        assert_eq!(
            output[2 * frame],
            pcm.samples[frame] * gain,
            "frame {frame}"
        );
    }
    assert_eq!(
        session.studio.preview_progress(),
        Some(PreviewProgress {
            played_frames: 480,
            total_frames: pcm.available_frames(),
            sample_rate: new_rate,
        })
    );
}

#[test]
fn a_second_preview_replaces_the_first_after_a_ramp() {
    let mut session = song(
        "preview-replace",
        None,
        &[("one.wav", 96_000), ("two.wav", 96_000)],
    );
    let (one, two) = (asset(&session, "one.wav"), asset(&session, "two.wav"));
    play(&mut session, one);
    let first = decoded(&session, one);
    let second = decoded(&session, two);
    let heard = session.device().render(2_000);
    assert_eq!(heard[2 * 1_999], first.samples[1_999]);

    play(&mut session, two);
    let out = session.device().render(4_800);
    assert_eq!(out[0], first.samples[2_000]);
    for frame in 2 * RAMP..4_800 {
        assert_eq!(out[2 * frame], second.samples[frame - RAMP], "left {frame}");
    }
}

#[test]
fn stop_while_the_file_is_still_loading_drops_the_late_result_and_nothing_sounds() {
    let (load, gate) = gated();
    let mut session = song("preview-stop-loading", Some(load), &[("slow.wav", 4_800)]);
    let slow = asset(&session, "slow.wav");
    assert_eq!(session.studio.preview_asset(slow), Applied::default());
    session.until("the reader holds the file", |_| gate.seen() == 1);

    session.studio.stop_preview();
    assert_eq!(session.studio.preview(), None);
    let wakes = Arc::clone(&session.wakes);
    let counted = wakes.load(Ordering::SeqCst);
    gate.open();
    session.until("the late result is taken", |_| {
        wakes.load(Ordering::SeqCst) > counted
    });
    session.poll();
    assert_eq!(session.studio.preview(), None);
    assert!(silent(&session.device().render(2_000)));
    assert!(notices(&session.events()).is_empty());
}

#[test]
fn of_three_quick_requests_the_reader_takes_the_first_and_the_newest_only() {
    let (load, gate) = gated();
    let mut session = song(
        "preview-coalesce",
        Some(load),
        &[("a.wav", 4_800), ("b.wav", 4_800), ("c.wav", 4_800)],
    );
    let (a, b, c) = (
        asset(&session, "a.wav"),
        asset(&session, "b.wav"),
        asset(&session, "c.wav"),
    );
    assert_eq!(session.studio.preview_asset(a), Applied::default());
    session.until("the reader holds a", |_| gate.seen() == 1);
    assert_eq!(session.studio.preview_asset(b), Applied::default());
    assert_eq!(session.studio.preview_asset(c), Applied::default());
    assert_eq!(session.studio.preview(), Some((c, PreviewState::Loading)));

    gate.open();
    session.until("the reader moves on to c", |_| gate.seen() == 2);
    assert_eq!(session.studio.preview(), Some((c, PreviewState::Loading)));
    gate.open();
    session.until("c plays", |studio| {
        studio.preview() == Some((c, PreviewState::Playing))
    });
    assert_eq!(*gate.log.lock().unwrap(), [a, c]);
}

#[test]
fn a_preview_that_ends_by_itself_leaves_the_studio_at_rest() {
    let mut session = song("preview-eof", None, &[("blip.wav", 4_800)]);
    let blip = asset(&session, "blip.wav");
    for _ in 0..30 {
        session.poll();
    }
    let idle = session.poll();
    assert!(!idle.wants_frame && idle.wake_at.is_none());

    play(&mut session, blip);
    let during = session.poll();
    assert!(during.wake_at.is_some() && !during.wants_frame);
    session.device().render(6_000);
    session.until("the preview ends", |studio| studio.preview().is_none());
    assert!(notices(&session.events()).is_empty());
    let after = session.poll();
    assert_eq!(
        (after.wants_frame, after.wake_at),
        (idle.wants_frame, idle.wake_at)
    );
}

#[test]
fn a_cancelled_open_keeps_the_preview_but_a_real_one_ends_it() {
    let mut session = song("preview-open", None, &[("long.wav", 96_000)]);
    let long = asset(&session, "long.wav");
    let other = session.path("other");
    create_project(&other).unwrap();
    session.studio.commit(Command::AddTrack {
        name: "Dirty".to_owned(),
    });
    play(&mut session, long);
    let generation = session.studio.generation();

    session.studio.request(Request::Open {
        folder: other.clone(),
    });
    assert!(session.studio.question().is_some());
    session.studio.answer(Choice::Cancel);
    assert_eq!(session.studio.question(), None);
    assert_eq!(session.studio.generation(), generation);
    assert_eq!(
        session.studio.preview(),
        Some((long, PreviewState::Playing))
    );
    assert!(session
        .device()
        .render(1_000)
        .iter()
        .any(|sample| *sample != 0.0));

    session.studio.request(Request::Open { folder: other });
    session.studio.answer(Choice::Discard);
    session.until("the other project opens", |studio| {
        studio.generation() != generation
    });
    assert_eq!(session.studio.preview(), None);
    assert_eq!(session.devices.count(), 2);
    session.settle();
    assert!(silent(&session.device().render(2_000)));
}

#[test]
fn replacing_the_project_stops_the_sounding_preview_on_the_old_output() {
    let mut session = song("preview-replace-stop", None, &[("long.wav", 96_000)]);
    let long = asset(&session, "long.wav");
    let other = session.path("other");
    create_project(&other).unwrap();
    session.studio.commit(Command::AddTrack {
        name: "Dirty".to_owned(),
    });
    play(&mut session, long);
    let old = session.device();
    assert!(old.render(1_000).iter().any(|sample| *sample != 0.0));
    let generation = session.studio.generation();

    session.studio.request(Request::Open { folder: other });
    session.studio.answer(Choice::Discard);
    session.until("the other project opens", |studio| {
        studio.generation() != generation
    });
    assert_eq!(session.studio.preview(), None);
    assert_eq!(session.devices.count(), 2);
    old.render(1_000);
    assert!(silent(&old.render(2_000)));
}

#[test]
fn replacing_the_project_while_the_file_loads_drops_the_late_result_without_a_notice() {
    let (load, gate) = gated();
    let mut session = song("preview-replace-load", Some(load), &[("slow.wav", 4_800)]);
    let slow = asset(&session, "slow.wav");
    let other = session.path("other");
    create_project(&other).unwrap();
    session.studio.commit(Command::AddTrack {
        name: "Dirty".to_owned(),
    });
    assert_eq!(session.studio.preview_asset(slow), Applied::default());
    session.until("the reader holds the file", |_| gate.seen() == 1);
    let old = session.device();
    let generation = session.studio.generation();
    session.events();

    session.studio.request(Request::Open { folder: other });
    session.studio.answer(Choice::Discard);
    session.until("the other project opens", |studio| {
        studio.generation() != generation
    });
    assert_eq!(session.studio.preview(), None);
    assert!(quiet_about_previews(&session.events()));

    let wakes = Arc::clone(&session.wakes);
    let counted = wakes.load(Ordering::SeqCst);
    gate.open();
    session.until("the late result is taken", |_| {
        wakes.load(Ordering::SeqCst) > counted
    });
    session.poll();
    assert_eq!(session.studio.preview(), None);
    assert!(quiet_about_previews(&session.events()));
    assert!(silent(&old.render(2_000)));
    session.settle();
    assert!(silent(&session.device().render(2_000)));
}

#[test]
fn an_accepted_exit_ends_the_preview() {
    let mut session = song("preview-exit", None, &[("long.wav", 96_000)]);
    let long = asset(&session, "long.wav");
    session.studio.commit(Command::AddTrack {
        name: "Dirty".to_owned(),
    });
    play(&mut session, long);
    session.studio.request(Request::Close);
    assert!(session.studio.question().is_some());
    assert_eq!(
        session.studio.preview(),
        Some((long, PreviewState::Playing))
    );
    session.studio.answer(Choice::Discard);
    assert_eq!(session.studio.preview(), None);
    session.until_exit();
}

#[test]
fn a_rebuilt_device_session_ends_the_preview_and_the_recovery_never_replays_it() {
    let mut session = song("preview-rebuild", None, &[("long.wav", 96_000)]);
    let long = asset(&session, "long.wav");
    play(&mut session, long);
    session.device().render(1_000);

    session.device().sim.emit(BackendEvent::Rebuild);
    session.poll();
    assert_eq!(session.studio.preview(), None);
    session.device().advance(SECOND);
    session.until_audio("the stream reopens", |status| {
        status.state == PlaybackState::Running && !status.compiling
    });
    assert_eq!(session.studio.preview(), None);
    assert!(silent(&session.device().render(2_000)));
    assert_eq!(session.status().rate, Some(RATE));
}

#[test]
fn a_device_that_changed_rate_while_the_file_loads_cancels_the_preview_at_once() {
    let (load, gate) = gated();
    let mut session = song("preview-rate", Some(load), &[("slow.wav", 4_800)]);
    let slow = asset(&session, "slow.wav");
    assert_eq!(session.studio.preview_asset(slow), Applied::default());
    session.until("the reader holds the file", |_| gate.seen() == 1);
    session.events();

    let device = session.device();
    device.sim.set_rate(44_100);
    device.sim.emit(BackendEvent::Rerouted);
    session.until("the preview is cancelled", |studio| {
        studio.preview().is_none()
    });
    let events = session.events();
    assert!(notices(&events).contains(&OUTPUT_CHANGED), "{events:?}");

    session.until_audio("the stream reopens at the new rate", |status| {
        status.state == PlaybackState::Running && status.rate == Some(44_100) && !status.compiling
    });
    let wakes = Arc::clone(&session.wakes);
    let counted = wakes.load(Ordering::SeqCst);
    gate.open();
    session.until("the late result is taken", |_| {
        wakes.load(Ordering::SeqCst) > counted
    });
    session.poll();
    assert_eq!(session.studio.preview(), None);
    assert!(quiet_about_previews(&session.events()));
    assert!(silent(&session.device().render(2_000)));
}

#[test]
fn a_device_rebuild_while_the_file_loads_cancels_the_preview_and_the_late_file_never_plays() {
    let (load, gate) = gated();
    let mut session = song("preview-rebuild-load", Some(load), &[("slow.wav", 4_800)]);
    let slow = asset(&session, "slow.wav");
    assert_eq!(session.studio.preview_asset(slow), Applied::default());
    session.until("the reader holds the file", |_| gate.seen() == 1);
    session.events();

    let device = session.device();
    device.sim.emit(BackendEvent::Rebuild);
    session.until("the preview is cancelled", |studio| {
        studio.preview().is_none()
    });
    let events = session.events();
    assert!(notices(&events).contains(&OUTPUT_CHANGED), "{events:?}");

    device.advance(SECOND);
    session.until_audio("the stream reopens", |status| {
        status.state == PlaybackState::Running && !status.compiling
    });
    let wakes = Arc::clone(&session.wakes);
    let counted = wakes.load(Ordering::SeqCst);
    gate.open();
    session.until("the late result is taken", |_| {
        wakes.load(Ordering::SeqCst) > counted
    });
    session.poll();
    assert_eq!(session.studio.preview(), None);
    assert!(silent(&session.device().render(2_000)));
}

#[test]
fn a_reroute_to_the_same_rate_ends_a_sounding_preview_and_it_does_not_come_back() {
    let mut session = song("preview-reroute-play", None, &[("long.wav", 96_000)]);
    let long = asset(&session, "long.wav");
    play(&mut session, long);
    session.device().render(1_000);
    session.events();

    session.device().sim.emit(BackendEvent::Rerouted);
    session.until("the preview ends", |studio| studio.preview().is_none());
    assert_eq!(session.status().state, PlaybackState::Running);
    session.device().render(1_000);
    assert!(silent(&session.device().render(2_000)));
    for _ in 0..5 {
        session.poll();
    }
    assert_eq!(session.studio.preview(), None);
    assert!(quiet_about_previews(&session.events()));
}

#[test]
fn a_reroute_to_the_same_rate_while_the_file_loads_cancels_the_preview_with_a_notice() {
    let (load, gate) = gated();
    let mut session = song("preview-reroute-load", Some(load), &[("slow.wav", 4_800)]);
    let slow = asset(&session, "slow.wav");
    assert_eq!(session.studio.preview_asset(slow), Applied::default());
    session.until("the reader holds the file", |_| gate.seen() == 1);
    session.events();

    session.device().sim.emit(BackendEvent::Rerouted);
    session.until("the preview is cancelled", |studio| {
        studio.preview().is_none()
    });
    let events = session.events();
    assert!(notices(&events).contains(&OUTPUT_CHANGED), "{events:?}");

    let wakes = Arc::clone(&session.wakes);
    let counted = wakes.load(Ordering::SeqCst);
    gate.open();
    session.until("the late result is taken", |_| {
        wakes.load(Ordering::SeqCst) > counted
    });
    session.poll();
    assert_eq!(session.studio.preview(), None);
    assert!(quiet_about_previews(&session.events()));
    assert!(silent(&session.device().render(2_000)));
}

#[test]
fn restarting_the_audio_output_returns_the_preview_to_idle_and_never_replays_it() {
    let mut session = song("preview-restart", None, &[("long.wav", 96_000)]);
    let long = asset(&session, "long.wav");
    play(&mut session, long);
    session.studio.restart_audio();
    assert_eq!(session.studio.preview(), None);

    let device = session.device();
    device.advance(SECOND);
    session.until("the output reopens", |_| device.sim.opens().len() == 2);
    session.until_audio("the new stream runs", |status| {
        status.state == PlaybackState::Running && !status.compiling
    });
    assert_eq!(session.studio.preview(), None);
    assert!(silent(&session.device().render(2_000)));
}

#[test]
fn the_project_changing_while_the_file_loads_drops_the_late_result_quietly() {
    let (load, gate) = gated();
    let mut session = song("preview-undo", Some(load), &[("slow.wav", 4_800)]);
    let slow = asset(&session, "slow.wav");
    assert_eq!(session.studio.preview_asset(slow), Applied::default());
    session.until("the reader holds the file", |_| gate.seen() == 1);
    assert!(session.studio.undo().changed);
    assert!(session.studio.project().assets().is_empty());
    gate.open();
    session.until("the late result is refused", |studio| {
        studio.preview().is_none()
    });
    assert!(notices(&session.events()).is_empty());
    assert!(silent(&session.device().render(2_000)));
}

#[test]
fn a_preview_says_why_it_cannot_start() {
    let mut loose = song_in(
        session("preview-unattached", None, false),
        &[("a.wav", 4_800)],
    );
    let a = asset(&loose, "a.wav");
    assert_eq!(loose.studio.preview_asset(a), Applied::default());
    assert_eq!(loose.studio.preview(), None);
    let events = loose.events();
    assert_eq!(notices(&events), [NO_OUTPUT], "{events:?}");

    let mut session = song("preview-refusals", None, &[("a.wav", 4_800)]);
    let a = asset(&session, "a.wav");
    assert_eq!(
        session.studio.preview_asset(AssetId(9_999)),
        Applied::default()
    );
    let events = session.events();
    assert_eq!(
        notices(&events),
        ["That audio file is no longer in the project."],
        "{events:?}"
    );

    session.device().sim.render_wrong_sample_type();
    session.until_audio("the stream faults", |status| {
        status.state == PlaybackState::Faulted
    });
    session.events();
    assert_eq!(session.studio.preview_asset(a), Applied::default());
    assert_eq!(session.studio.preview(), None);
    let events = session.events();
    assert_eq!(
        notices(&events),
        ["The audio output stopped working and stays silent. Choose View > Restart Audio Output to hear previews."],
        "{events:?}"
    );
}

#[test]
fn a_missing_or_changed_file_is_reported_by_name_and_nothing_sounds() {
    let mut session = song(
        "preview-files",
        None,
        &[("gone.wav", 4_800), ("edited.wav", 4_800)],
    );
    let (gone, edited) = (asset(&session, "gone.wav"), asset(&session, "edited.wav"));
    let folder = session.studio.folder().unwrap().to_path_buf();
    let path_of = |session: &Session, id: AssetId| {
        let record = session.studio.project().assets().get(&id).unwrap();
        folder.join(&record.rel_path)
    };
    fs::remove_file(path_of(&session, gone)).unwrap();
    fs::write(
        path_of(&session, edited),
        b"not the audio that was imported",
    )
    .unwrap();

    assert_eq!(session.studio.preview_asset(gone), Applied::default());
    session.until("the missing file fails", |studio| {
        studio.preview().is_none()
    });
    assert_eq!(session.studio.preview_asset(edited), Applied::default());
    session.until("the changed file fails", |studio| {
        studio.preview().is_none()
    });
    let events = session.events();
    let texts = notices(&events);
    assert!(
        texts.contains(
            &"Cannot preview gone.wav: the audio file is missing. Import it again to hear it."
        ),
        "{texts:?}"
    );
    assert!(
        texts.contains(
            &"Cannot preview edited.wav: the audio file has changed since it was imported. Import it again to hear the new version."
        ),
        "{texts:?}"
    );
    assert!(silent(&session.device().render(2_000)));
}

#[test]
fn a_preview_never_dirties_the_project_and_closing_does_not_ask_to_save() {
    let mut session = song(
        "preview-clean",
        None,
        &[("blip.wav", 4_800), ("long.wav", 96_000)],
    );
    assert_eq!(session.studio.request(Request::Save), Applied::default());
    session.until("the save lands", |studio| {
        !studio.jobs().saving && !studio.is_dirty()
    });
    session.events();
    let (blip, long) = (asset(&session, "blip.wav"), asset(&session, "long.wav"));
    let before = Before::of(&session);

    assert_eq!(session.studio.preview_asset(blip), Applied::default());
    assert!(!session.studio.is_dirty());
    session.until("blip plays", |studio| {
        studio.preview() == Some((blip, PreviewState::Playing))
    });
    assert!(!session.studio.is_dirty());
    session.device().render(6_000);
    session.until("blip ends", |studio| studio.preview().is_none());
    assert!(!session.studio.is_dirty());
    play(&mut session, long);
    session.studio.stop_preview();
    assert!(!session.studio.is_dirty());
    play(&mut session, long);
    before.assert_unchanged(&session);

    assert_eq!(session.studio.request(Request::Close), Applied::default());
    assert_eq!(session.studio.question(), None);
    assert_eq!(session.studio.preview(), None);
    session.until_exit();
    assert!(notices(&session.events()).is_empty());
}

fn export_request(output: PathBuf) -> ExportRequest {
    ExportRequest {
        output,
        engine_rate: RATE,
        rate: ExportRate::Hz(44_100),
        format: OutputFormat::Pcm24,
        dither: None,
        range: ExportRange::Arrangement,
    }
}

fn export(session: &mut Session, name: &str) -> Vec<u8> {
    let output = session.path(name);
    let applied = session.studio.start_export(export_request(output.clone()));
    assert_eq!(applied, Applied::default());
    session.until("the export ends", |studio| {
        studio.export_progress().is_none()
    });
    let events = session.events();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, StudioEvent::ExportFinished(_))),
        "{events:?}"
    );
    fs::read(output).unwrap()
}

#[test]
fn an_offline_export_is_the_same_with_and_without_a_preview_sounding() {
    let mut session = gain_song(
        "preview-export",
        &[("loop.wav", 24_000), ("probe.wav", 96_000)],
    );
    let (looped, probe) = (asset(&session, "loop.wav"), asset(&session, "probe.wav"));
    let track = Command::AddTrack {
        name: "Loop".to_owned(),
    };
    let track = TrackId(session.studio.commit(track).changes.created[0]);
    let clip = Command::AddClip {
        track,
        asset: looped,
        start: Tick(0),
        source_offset: 0,
        source_frames: 24_000,
    };
    assert!(session.studio.commit(clip).changed);
    session.settle();
    session.events();

    let quiet = export(&mut session, "quiet.wav");
    play(&mut session, probe);
    session.device().render(2_000);
    session
        .studio
        .adjust_preview_volume(PreviewVolumeAction::SetDb(-12.0));
    session.device().render(RAMP);
    let sounding = export(&mut session, "sounding.wav");
    assert!(!quiet.is_empty());
    assert!(quiet == sounding);
    assert_eq!(
        session.studio.preview(),
        Some((probe, PreviewState::Playing))
    );
}

mod ready_together {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::thread;
    use std::time::Instant;

    use purloom_app::{
        LaunchTiming, LauncherAction, LauncherState, LivePlayback, MidiRouting, PlaybackClock,
        PlaybackPort, PlaybackStatus, PreviewOutput, PreviewPhase,
    };
    use purloom_core::{ChangeSet, LoopRange};
    use purloom_engine::PreviewStream;

    use super::*;

    pub(super) type Starts = Rc<RefCell<Vec<u64>>>;
    pub(super) type Hook = Rc<RefCell<Option<Box<dyn FnOnce()>>>>;

    struct Recording {
        inner: Box<dyn PlaybackPort>,
        live: Rc<RefCell<LivePlayback>>,
        starts: Starts,
        after_status: Hook,
    }

    impl PlaybackPort for Recording {
        fn play_from(&mut self, tick: Tick) {
            self.inner.play_from(tick);
        }

        fn stop(&mut self) -> Tick {
            self.inner.stop()
        }

        fn seek(&mut self, tick: Tick) {
            self.inner.seek(tick);
        }

        fn set_loop(&mut self, range: Option<LoopRange>) {
            self.inner.set_loop(range);
        }

        fn project_changed(&mut self, project: &Project, changes: &ChangeSet) {
            self.inner.project_changed(project, changes);
        }

        fn poll(&mut self) {
            self.inner.poll();
        }

        fn status(&mut self) -> PlaybackStatus {
            let status = self.inner.status();
            if let Some(action) = self.after_status.borrow_mut().take() {
                action();
            }
            status
        }

        fn take_peaks(&mut self) -> [f32; 2] {
            self.inner.take_peaks()
        }

        fn recording_clock(&self) -> Option<PlaybackClock> {
            self.inner.recording_clock()
        }

        fn track_peaks(&self) -> Vec<(TrackId, [f32; 2])> {
            self.inner.track_peaks()
        }

        fn launcher(&mut self, action: LauncherAction, timing: LaunchTiming) -> Result<(), String> {
            self.inner.launcher(action, timing)
        }

        fn launch_from(&mut self, action: LauncherAction, tick: Tick) -> Result<(), String> {
            self.inner.launch_from(action, tick)
        }

        fn launcher_state(&self, track: TrackId) -> LauncherState {
            self.inner.launcher_state(track)
        }

        fn restart(&mut self) {
            self.inner.restart();
        }

        fn restart_pending(&self) -> bool {
            self.inner.restart_pending()
        }

        fn arm_midi(&mut self, track: Option<TrackId>) {
            self.inner.arm_midi(track);
        }

        fn midi_routing(&self) -> MidiRouting {
            self.inner.midi_routing()
        }

        fn preview_output(&mut self) -> Result<PreviewOutput, String> {
            self.inner.preview_output()
        }

        fn preview_start(
            &mut self,
            request: u64,
            output: PreviewOutput,
            pcm: Arc<Pcm>,
        ) -> Result<(), String> {
            self.starts.borrow_mut().push(request);
            self.inner.preview_start(request, output, pcm)
        }

        fn preview_start_stream(
            &mut self,
            request: u64,
            output: PreviewOutput,
            stream: PreviewStream,
        ) -> Result<(), String> {
            self.starts.borrow_mut().push(request);
            self.live
                .borrow_mut()
                .preview_start_stream(request, output, stream)
        }

        fn preview_stop(&mut self, request: u64) {
            self.inner.preview_stop(request);
        }

        fn preview_phase(&mut self, request: u64) -> PreviewPhase {
            self.inner.preview_phase(request)
        }

        fn set_preview_gain(&mut self, linear: f32) {
            self.live.borrow_mut().set_preview_gain(linear);
        }

        fn preview_played_frames(&self, request: u64, output: PreviewOutput) -> Option<u64> {
            self.live.borrow().preview_played_frames(request, output)
        }

        fn preview_ran_dry(&self, request: u64) -> bool {
            self.live.borrow().preview_ran_dry(request)
        }
    }

    pub(super) fn recording_port(
        devices: &Devices,
        starts: Starts,
        after_status: Hook,
    ) -> PlaybackFactory {
        let devices = Rc::clone(devices);
        let mut inner = factory(RATE, &devices);
        Box::new(
            move |folder: &Path, project: &Project| -> Box<dyn PlaybackPort> {
                let inner = inner(folder, project);
                Box::new(Recording {
                    inner,
                    live: devices.last().unwrap().live,
                    starts: Rc::clone(&starts),
                    after_status: Rc::clone(&after_status),
                })
            },
        )
    }

    fn recorded(name: &str, load: PreviewLoad) -> (Session, Starts) {
        let (session, starts, _) = recorded_hooked(name, load);
        (session, starts)
    }

    fn recorded_hooked(name: &str, load: PreviewLoad) -> (Session, Starts, Hook) {
        let starts: Starts = Rc::default();
        let hook: Hook = Rc::default();
        let session = with_device(name, Some(load), |devices| {
            Some(recording_port(
                devices,
                Rc::clone(&starts),
                Rc::clone(&hook),
            ))
        });
        (song_in(session, &[("slow.wav", 4_800)]), starts, hook)
    }

    fn the_read_is_ready(session: &Session, gate: &Gate) {
        let counted = session.wakes.load(Ordering::SeqCst);
        gate.open();
        let deadline = Instant::now() + Duration::from_secs(60);
        while session.wakes.load(Ordering::SeqCst) == counted {
            assert!(Instant::now() < deadline, "the reader never answered");
            thread::yield_now();
        }
    }

    #[test]
    fn a_read_and_a_same_rate_reroute_that_are_ready_in_one_poll_never_start_the_old_request() {
        let (load, gate) = gated();
        let (mut session, starts) = recorded("preview-ready-together", load);
        let slow = asset(&session, "slow.wav");
        assert_eq!(session.studio.preview_asset(slow), Applied::default());
        session.until("the reader holds the file", |_| gate.seen() == 1);
        session.events();

        session.device().sim.emit(BackendEvent::Rerouted);
        the_read_is_ready(&session, &gate);
        session.poll();

        assert_eq!(*starts.borrow(), Vec::<u64>::new());
        assert_eq!(session.studio.preview(), None);
        let events = session.events();
        assert!(notices(&events).contains(&OUTPUT_CHANGED), "{events:?}");
        assert!(silent(&session.device().render(2_000)));
    }

    #[test]
    fn the_same_ready_read_without_a_reroute_starts_exactly_once() {
        let (load, gate) = gated();
        let (mut session, starts) = recorded("preview-ready-alone", load);
        let slow = asset(&session, "slow.wav");
        assert_eq!(session.studio.preview_asset(slow), Applied::default());
        let request = session.studio.preview_request().unwrap();
        session.until("the reader holds the file", |_| gate.seen() == 1);
        session.events();

        the_read_is_ready(&session, &gate);
        session.poll();

        assert_eq!(*starts.borrow(), [request]);
        assert_eq!(
            session.studio.preview(),
            Some((slow, PreviewState::Playing))
        );
        assert!(quiet_about_previews(&session.events()));
        assert!(session
            .device()
            .render(2_000)
            .iter()
            .any(|sample| *sample != 0.0));
    }

    #[test]
    fn a_read_and_an_output_fault_that_are_ready_in_one_poll_keep_the_restart_guidance() {
        let (load, gate) = gated();
        let (mut session, starts) = recorded("preview-ready-fault", load);
        let slow = asset(&session, "slow.wav");
        assert_eq!(session.studio.preview_asset(slow), Applied::default());
        session.until("the reader holds the file", |_| gate.seen() == 1);
        session.events();

        session.device().sim.render_wrong_sample_type();
        the_read_is_ready(&session, &gate);
        session.poll();

        assert_eq!(*starts.borrow(), Vec::<u64>::new());
        assert_eq!(session.studio.preview(), None);
        let events = session.events();
        assert!(notices(&events).contains(&RESTART_OUTPUT), "{events:?}");
        assert!(!notices(&events).contains(&OUTPUT_CHANGED), "{events:?}");
    }

    fn a_device_event_right_after_the_pull_still_rebuilds_without_outside_input(
        event: BackendEvent,
    ) {
        let (load, gate) = gated();
        let (mut session, starts, hook) = recorded_hooked("preview-after-pull", load);
        let slow = asset(&session, "slow.wav");
        assert_eq!(session.studio.preview_asset(slow), Applied::default());
        session.until("the reader holds the file", |_| gate.seen() == 1);
        the_read_is_ready(&session, &gate);
        session.poll();
        assert_eq!(
            session.studio.preview(),
            Some((slow, PreviewState::Playing))
        );
        for _ in 0..3 {
            session.poll();
        }
        session.events();
        assert_eq!(starts.borrow().len(), 1);
        let device = session.device();

        let sim = device.sim.clone();
        *hook.borrow_mut() = Some(Box::new(move || sim.emit(event)));
        let mut polled = session.poll();
        assert!(
            polled.wants_frame || polled.wake_at.is_some(),
            "the poll that met the event leaves the window idle: {polled:?}"
        );
        for _ in 0..20 {
            if session.studio.preview().is_none() {
                break;
            }
            polled = session.poll();
        }
        assert_eq!(session.studio.preview(), None);
        assert_eq!(session.status().state, PlaybackState::Rebuilding);
        assert!(polled.wants_frame, "{polled:?}");

        device.advance(SECOND);
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let polled = session.poll();
            let back = device.sim.opens().len() == 2
                && session.studio.audio().is_some_and(|status| {
                    status.state == PlaybackState::Running && !status.compiling
                });
            if back {
                break;
            }
            assert!(
                polled.wants_frame || polled.wake_at.is_some(),
                "the rebuild waits for outside input: {polled:?}"
            );
            assert!(Instant::now() < deadline, "the output never came back");
            thread::yield_now();
        }
        assert_eq!(session.studio.preview(), None);
        assert_eq!(starts.borrow().len(), 1);
        assert!(silent(&device.render(2_000)));
        assert!(quiet_about_previews(&session.events()));
    }

    #[test]
    fn a_rebuild_right_after_the_pull_is_published_and_woken_for() {
        a_device_event_right_after_the_pull_still_rebuilds_without_outside_input(
            BackendEvent::Rebuild,
        );
    }

    #[test]
    fn a_lost_default_device_right_after_the_pull_is_published_and_woken_for() {
        a_device_event_right_after_the_pull_still_rebuilds_without_outside_input(
            BackendEvent::Lost,
        );
    }
}

mod browser_preset_audition {
    use super::*;
    use crate::e2e_r2_support::{HeadlessStudio, SimPlaybackPort, TempDir};
    use purloom_app::{
        lifecycle::QueuedV2Dialogs,
        studio::{CatalogEntryId, DevicePreset},
        V2Controller,
    };
    use purloom_features::{BrowserCategory, V2Action};

    const SYNTH: &str = "purloom.basic-synth";

    fn browser(rate: u32) -> (V2Controller, SimPlaybackPort, TempDir) {
        let mut rig = HeadlessStudio::new("preset-audition", rate);
        rig.studio.request(Request::New {
            folder: rig.temp.join("song"),
        });
        rig.idle();
        rig.settle_audio();
        let user = DevicePreset::new(
            "Warm Pad",
            SYNTH,
            vec![],
            [("cutoff".to_owned(), 0.1)].into(),
        );
        let root = rig.temp.join("library");
        fs::create_dir(&root).unwrap();
        fs::write(
            root.join("pad.purloom-preset"),
            serde_json::to_vec(&user).unwrap(),
        )
        .unwrap();
        rig.studio.add_library_root(root);
        let port = rig.port();
        let mut app =
            V2Controller::new(rig.studio, None, true, Box::new(QueuedV2Dialogs::default()));
        app.dispatch_actions(&[V2Action::SetBrowserCategory(BrowserCategory::Presets)]);
        app.poll_and_sync(0.0);
        (app, port, rig.temp)
    }

    fn item(app: &V2Controller, kind: &str, name: &str) -> u64 {
        let target = CatalogEntryId::FactoryPreset {
            device_kind: kind.to_owned(),
            preset_name: name.to_owned(),
        };
        app.vm()
            .browser_items
            .iter()
            .find(|i| app.sync_state().browser_catalog_target(i.id) == Some(&target))
            .unwrap_or_else(|| panic!("missing {target:?}"))
            .id
    }

    fn start(app: &mut V2Controller, name: &str) -> u64 {
        let id = item(app, SYNTH, name);
        app.dispatch_actions(&[V2Action::StartBrowserAudition(id)]);
        app.studio()
            .preview_request()
            .unwrap_or_else(|| panic!("{name} did not start: {:?}", app.notices()))
    }

    fn ready(app: &mut V2Controller, request: u64) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            app.poll_and_sync(0.1);
            let studio = app.studio();
            assert_eq!(
                studio.preview_request(),
                Some(request),
                "{:?}",
                app.notices()
            );
            assert!(studio.preview().is_none() && studio.preview_file_path().is_none());
            if studio.preview_progress().is_some() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "preview never reached the output"
            );
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn render(port: &SimPlaybackPort, rate: u32, frames: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(2 * frames);
        for at in (0..frames).step_by(511) {
            let n = (frames - at).min(511);
            out.extend(port.render(n));
            port.advance(n as u64 * 1_000_000_000 / u64::from(rate));
        }
        assert!(out.iter().all(|v| v.is_finite()));
        out
    }

    fn click_speaker(app: &mut V2Controller, row: u64, time: f64) {
        use purloom_features::sidebar::ID_ITEM_AUDITION_BASE;
        use purloom_ui_core::{InputEvent, Modifiers, PointerButton};
        let pos = app
            .workbench()
            .hit_stack()
            .get(ID_ITEM_AUDITION_BASE.child(row))
            .expect("speaker in the visible row")
            .rect
            .center();
        let click = [
            InputEvent::PointerDown {
                pos,
                button: PointerButton::Primary,
                mods: Modifiers::default(),
                time: time - 0.02,
            },
            InputEvent::PointerUp {
                pos,
                button: PointerButton::Primary,
                time,
            },
        ];
        assert_eq!(
            app.step(960, 600, 1.0, 0.016, &click, time).frame.actions,
            [V2Action::StartBrowserAudition(row)]
        );
    }

    #[test]
    fn real_browser_clip_activation_keeps_the_speaker_bound_to_the_sounding_source() {
        use purloom_ui_core::{InputEvent, Key, Modifiers};

        let mut rig = HeadlessStudio::new("browser-source-cue", RATE);
        rig.studio.request(Request::New {
            folder: rig.temp.join("song"),
        });
        rig.idle();
        let track = rig.commit(Command::AddTrack {
            name: "样本".to_owned(),
        });
        let source = tone(&rig.temp.join("phrase.wav"), 48_000, RATE, 21);
        rig.studio
            .import_project_audio(rig.studio.generation(), vec![source]);
        rig.idle();
        let asset = *rig.studio.project().assets().keys().next().unwrap();
        let clip = rig.studio.insert_catalog_entry(
            &CatalogEntryId::ProjectAsset(asset),
            TrackId(*track.changes.created.first().unwrap()),
            Tick(0),
        );
        assert!(clip.changed, "{clip:?}");
        rig.settle_audio();
        let port = rig.port();
        let mut app =
            V2Controller::new(rig.studio, None, true, Box::new(QueuedV2Dialogs::default()));
        app.dispatch_actions(&[V2Action::SetBrowserCategory(BrowserCategory::Clips)]);
        app.poll_and_sync(0.0);
        app.step(960, 600, 1.0, 0.016, &[], 0.01);
        let row = app.vm().browser_items[0].id;
        let before = app.studio().project().snapshot();
        click_speaker(&mut app, row, 0.05);
        let key = |key| {
            [InputEvent::Key {
                key,
                mods: Modifiers::default(),
            }]
        };
        assert_eq!(
            app.step(960, 600, 1.0, 0.016, &key(Key::Right), 0.10)
                .frame
                .actions,
            [V2Action::StopBrowserAudition]
        );
        assert_eq!(
            app.step(960, 600, 1.0, 0.016, &key(Key::Enter), 0.15)
                .frame
                .actions,
            [V2Action::TriggerBrowserItem(row)]
        );
        let deadline = Instant::now() + Duration::from_secs(15);
        while app.studio().preview_progress().is_none() {
            app.poll_and_sync(0.20);
            assert!(
                app.studio().preview_request().is_some() && Instant::now() < deadline,
                "{:?}",
                app.notices()
            );
            thread::yield_now();
        }
        assert_eq!(app.studio().preview(), Some((asset, PreviewState::Playing)));
        assert!(!silent(&render(&port, RATE, 4_000)));
        assert_eq!(port.out.telemetry().take_peaks(), [0.0; 2]);
        assert_eq!(
            app.step(960, 600, 1.0, 0.016, &key(Key::Right), 0.30)
                .frame
                .actions,
            [V2Action::StopBrowserAudition]
        );
        assert!(app.studio().preview_request().is_none());
        assert_eq!(app.studio().project(), &before);
    }

    #[test]
    fn real_browser_speakers_reach_the_factory_voices_and_stop_by_keyboard() {
        use purloom_features::sidebar::{is_auditionable_item, ID_ITEM_AUDITION_BASE};
        use purloom_ui_core::{InputEvent, Key, Modifiers};

        let (mut app, port, _temp) = browser(RATE);
        let before = app.studio().project().snapshot();
        let mut enabled = app
            .vm()
            .browser_items
            .iter()
            .filter(|it| is_auditionable_item(it, BrowserCategory::Presets))
            .map(|it| it.id)
            .collect::<Vec<_>>();
        let mut expected =
            ["Init", "Warm Pad", "Pluck Lead", "Sub Bass"].map(|name| item(&app, SYNTH, name));
        enabled.sort_unstable();
        expected.sort_unstable();
        assert_eq!(enabled, expected);

        app.dispatch_actions(&[V2Action::SetBrowserQuery("Warm Pad".to_owned())]);
        app.step(960, 600, 1.0, 0.016, &[], 0.01);
        let factory = item(&app, SYNTH, "Warm Pad");
        let user = app
            .vm()
            .browser_items
            .iter()
            .find(|it| it.entry_key.starts_with("preset:user:") && it.name == "Warm Pad")
            .expect("same-named user preset is visible");
        let hits = app.workbench().hit_stack();
        assert!(hits.get(ID_ITEM_AUDITION_BASE.child(user.id)).is_none());
        click_speaker(&mut app, factory, 0.05);
        let request = app.studio().preview_request().unwrap();
        assert_eq!(app.studio().preview_preset_name(), Some("Warm Pad"));
        ready(&mut app, request);
        assert!(!silent(&render(&port, RATE, 12_000)));
        assert_eq!(port.out.telemetry().take_peaks(), [0.0; 2]);
        let right = [InputEvent::Key {
            key: Key::Right,
            mods: Modifiers::default(),
        }];
        assert_eq!(
            app.step(960, 600, 1.0, 0.016, &right, 0.4).frame.actions,
            [V2Action::StopBrowserAudition]
        );
        assert!(app.studio().preview_request().is_none());
        assert!(silent(&port.render(2_000)[2 * RAMP..]));
        assert_eq!(app.studio().project(), &before);
        assert!(!app.studio().is_dirty());
    }

    #[test]
    fn four_factory_rows_sound_distinct_in_cue_then_end_without_editing_the_song() {
        let (mut app, port, _temp) = browser(RATE);
        let before = app.studio().project().snapshot();
        let history = |s: &Studio| {
            (
                s.revision(),
                s.edits(),
                s.is_dirty(),
                s.history().undo_len(),
                s.history().redo_len(),
            )
        };
        let initial = history(app.studio());
        let files = tree(app.studio().folder().unwrap());
        let mut heard: Vec<Vec<f32>> = Vec::new();
        for name in ["Init", "Warm Pad", "Pluck Lead", "Sub Bass"] {
            let request = start(&mut app, name);
            ready(&mut app, request);
            let first = render(&port, RATE, 12_000);
            let meters = port.out.telemetry();
            assert_eq!(meters.take_peaks(), [0.0; 2]);
            assert!(meters.take_cue_peaks().iter().any(|v| *v > 1e-5));
            assert!(first.iter().any(|v| v.abs() > 1e-5), "{name} is silent");
            assert!(
                heard
                    .iter()
                    .all(|prev| prev.iter().zip(&first).any(|(a, b)| (a - b).abs() > 1e-5)),
                "{name} repeats another sound"
            );
            heard.push(first);
            assert_eq!(
                app.studio().preview_progress(),
                Some(PreviewProgress {
                    played_frames: 12_000,
                    total_frames: 96_000,
                    sample_rate: RATE
                })
            );
            render(&port, RATE, 84_000);
            assert_eq!(
                app.studio().preview_progress().unwrap().played_frames,
                96_000
            );
            app.poll_and_sync(2.1);
            assert_eq!(app.studio().preview_request(), None);
            assert!(silent(&port.render(512)));
            assert!(!app.studio().audio().unwrap().playing);
        }
        assert_eq!(app.studio().project(), &before);
        assert_eq!(history(app.studio()), initial);
        assert_eq!(tree(app.studio().folder().unwrap()), files);
    }

    #[test]
    fn replacing_and_stopping_a_preset_cannot_resurrect_an_older_render() {
        let rate = 44_100;
        let (mut app, port, _temp) = browser(rate);
        let pending = start(&mut app, "Warm Pad");
        let current = start(&mut app, "Pluck Lead");
        assert_ne!(pending, current);
        ready(&mut app, current);
        let first = render(&port, rate, 8_192);
        assert!(first.iter().any(|v| v.abs() > 1e-5));
        assert_eq!(
            app.studio().preview_progress(),
            Some(PreviewProgress {
                played_frames: 8_192,
                total_frames: 88_200,
                sample_rate: rate
            })
        );
        let replacement = start(&mut app, "Sub Bass");
        assert_ne!(replacement, current);
        ready(&mut app, replacement);
        let switched = render(&port, rate, 8_192);
        assert!(switched[2048..].iter().any(|v| v.abs() > 1e-5));
        assert!(app.studio().preview_progress().unwrap().played_frames > 7_000);
        app.dispatch_actions(&[V2Action::StopBrowserAudition]);
        assert_eq!(app.studio().preview_request(), None);
        assert_eq!(app.studio().preview_progress(), None);
        assert!(silent(&port.render(2_000)[2 * RAMP..]));
        let again = start(&mut app, "Pluck Lead");
        ready(&mut app, again);
        assert!(
            first == render(&port, rate, 8_192),
            "a cancelled preset displaced the selected sound"
        );
    }

    #[test]
    fn external_sample_speaker_reaches_cue_without_import_then_hands_over_to_synth() {
        use purloom_features::sidebar::ID_ITEM_AUDITION_BASE;
        use purloom_ui_core::{InputEvent, Modifiers, PointerButton};

        let (mut app, port, temp) = browser(RATE);
        let path = tone(&temp.join("library/外部采样.wav"), 9_600, RATE, 42);
        app.studio_mut().refresh_library();
        let before = app.studio().project().snapshot();
        app.dispatch_actions(&[V2Action::SetBrowserCategory(BrowserCategory::Samples)]);
        app.step(960, 600, 1.0, 0.016, &[], 0.01);
        let target = CatalogEntryId::SampleFile(path.clone());
        let id = app
            .vm()
            .browser_items
            .iter()
            .find(|i| app.sync_state().browser_catalog_target(i.id) == Some(&target))
            .expect("external WAV appears under Samples")
            .id;
        let pos = app
            .workbench()
            .hit_stack()
            .get(ID_ITEM_AUDITION_BASE.child(id))
            .expect("external WAV speaker")
            .rect
            .center();
        let click = [
            InputEvent::PointerDown {
                pos,
                button: PointerButton::Primary,
                mods: Modifiers::default(),
                time: 0.03,
            },
            InputEvent::PointerUp {
                pos,
                button: PointerButton::Primary,
                time: 0.05,
            },
        ];
        assert_eq!(
            app.step(960, 600, 1.0, 0.016, &click, 0.05).frame.actions,
            [V2Action::StartBrowserAudition(id)]
        );
        let request = app
            .studio()
            .preview_request()
            .expect("external sample queued");
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            app.poll_and_sync(0.1);
            assert_eq!(
                app.studio().preview_request(),
                Some(request),
                "{:?}",
                app.notices()
            );
            if app.studio().preview_progress().is_some() {
                break;
            }
            assert!(Instant::now() < deadline, "sample never reached Cue");
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(
            app.studio().preview_file_path(),
            Some((path.as_path(), PreviewState::Playing))
        );
        let out = render(&port, RATE, 4_096);
        assert!(out.iter().any(|v| v.abs() > 1e-5));
        let meters = port.out.telemetry();
        assert_eq!(meters.take_peaks(), [0.0; 2]);
        assert!(meters.take_cue_peaks().iter().any(|v| *v > 1e-5));

        app.dispatch_actions(&[V2Action::SetBrowserCategory(BrowserCategory::Presets)]);
        app.poll_and_sync(0.2);
        let next = start(&mut app, "Pluck Lead");
        assert_ne!(request, next);
        ready(&mut app, next);
        assert!(!silent(&render(&port, RATE, 4_096)[2 * RAMP..]));
        app.dispatch_actions(&[V2Action::StopBrowserAudition]);
        assert!(silent(&port.render(2_000)[2 * RAMP..]));
        assert_eq!(app.studio().project(), &before);
        assert!(!app.studio().is_dirty());
    }

    #[test]
    fn external_sample_missing_after_scan_names_the_file_without_import_or_output() {
        let (mut app, port, temp) = browser(RATE);
        let path = tone(&temp.join("library/未找到.wav"), 9_600, RATE, 13);
        app.studio_mut().refresh_library();
        app.dispatch_actions(&[V2Action::SetBrowserCategory(BrowserCategory::Samples)]);
        app.poll_and_sync(0.1);
        let target = CatalogEntryId::SampleFile(path.clone());
        let id = app
            .vm()
            .browser_items
            .iter()
            .find(|i| app.sync_state().browser_catalog_target(i.id) == Some(&target))
            .expect("catalog entry")
            .id;
        let before = app.studio().project().snapshot();
        fs::remove_file(path).unwrap();
        let _ = app.take_notices();
        app.dispatch_actions(&[V2Action::StartBrowserAudition(id)]);
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            app.poll_and_sync(0.2);
            if app.studio().preview_request().is_none() {
                break;
            }
            assert!(Instant::now() < deadline, "missing sample never settled");
            thread::sleep(Duration::from_millis(1));
        }
        assert!(
            app.notices().iter().any(|n| n.contains("未找到.wav")),
            "{:?}",
            app.notices()
        );
        assert!(silent(&port.render(2_000)));
        assert_eq!(app.studio().project(), &before);
    }

    #[test]
    fn external_sample_catalog_cannot_bypass_the_saved_project_digest() {
        let (mut app, port, temp) = browser(RATE);
        let incoming = tone(&temp.join("source.wav"), 9_600, RATE, 74);
        let generation = app.studio().generation();
        app.studio_mut()
            .import_project_audio(generation, vec![incoming]);
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            app.poll_and_sync(0.1);
            if app.studio().jobs().importing == 0 && app.studio().pending_waveforms() == 0 {
                break;
            }
            assert!(Instant::now() < deadline, "asset import stalled");
            thread::sleep(Duration::from_millis(1));
        }
        let asset = app
            .studio()
            .project()
            .assets()
            .values()
            .next()
            .unwrap()
            .clone();
        let path = app.studio().folder().unwrap().join(&asset.rel_path);
        app.studio_mut().add_library_root(path.parent().unwrap());
        app.dispatch_actions(&[V2Action::SetBrowserCategory(BrowserCategory::Samples)]);
        app.poll_and_sync(0.2);
        let rows: Vec<_> = app.vm().browser_items.iter().map(|i| i.id).collect();
        assert_eq!(
            rows.len(),
            1,
            "project and library entries must deduplicate"
        );
        let id = rows[0];
        assert_eq!(
            app.sync_state().browser_catalog_target(id),
            Some(&CatalogEntryId::ProjectAsset(asset.id))
        );
        let before = app.studio().project().snapshot();
        tone(&path, 9_600, RATE, 97);
        let _ = app.take_notices();
        app.dispatch_actions(&[V2Action::StartBrowserAudition(id)]);
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            app.poll_and_sync(0.3);
            if app.studio().preview_request().is_none() || app.studio().preview_progress().is_some()
            {
                break;
            }
            assert!(Instant::now() < deadline, "changed asset never settled");
            thread::sleep(Duration::from_millis(1));
        }
        assert!(app.studio().preview_request().is_none());
        assert!(
            app.notices()
                .iter()
                .any(|n| n.contains("changed since it was imported")),
            "{:?}",
            app.notices()
        );
        assert!(silent(&port.render(2_000)));
        assert_eq!(app.studio().project(), &before);
    }

    #[test]
    fn effects_and_lookalike_user_presets_do_not_claim_audition_or_start_voices() {
        let (mut app, port, _temp) = browser(RATE);
        let user = app.vm().browser_items.iter().find(|i| i.name=="Warm Pad" && matches!(app.sync_state().browser_catalog_target(i.id),Some(CatalogEntryId::UserPreset{device_kind,..}) if device_kind==SYNTH)).unwrap().id;
        let fx = item(&app, "purloom.chorus", "Jet Flanger");
        for id in [user, fx] {
            let _ = app.take_notices();
            app.dispatch_actions(&[V2Action::StartBrowserAudition(id)]);
            assert_eq!(app.studio().preview_request(), None);
            assert!(
                app.notices().iter().any(|msg| msg.contains("不能单独试听")),
                "{:?}",
                app.notices()
            );
            assert!(silent(&port.render(512)));
        }
        app.dispatch_actions(&[V2Action::StartBrowserAudition(u64::MAX)]);
        assert_eq!(app.studio().preview_request(), None);
        assert!(!app.studio().is_dirty());
    }
}
