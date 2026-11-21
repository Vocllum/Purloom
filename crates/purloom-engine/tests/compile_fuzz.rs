mod compile_common;

use std::collections::BTreeSet;

use compile_common::{bits, nearest, reference_start, samples, SplitMix, Studio, BUDGET};
use purloom_audio_io::{resampled_frames, AssetFailure, AssetStore, Pcm};
use purloom_core::{AssetId, Clip, Command, Project, Tempo, TempoMap, Tick, TrackId};
use purloom_devices::ModuleRegistry;
use purloom_engine::{
    audible, compile, prepare_assets, Compiled, Diagnostic, DiagnosticKind, GraphDiag, Severity,
    Subject, MAX_OVERLAP, MAX_PLAN_FRAMES,
};

const RATES: [u32; 8] = [
    8_000, 11_025, 22_050, 44_100, 48_000, 96_000, 192_000, 384_000,
];
const NATIVES: [u32; 6] = [8_000, 22_050, 44_100, 48_000, 96_000, 192_000];
const TEMPOS: [u32; 6] = [10_000, 60_000, 120_000, 133_300, 240_000, 999_000];
const CASES: u64 = 2_000;

struct Case {
    studio: Studio,
    store: AssetStore,
    rate: u32,
    initial: u32,
    changes: Vec<(i64, u32)>,
    available: BTreeSet<AssetId>,
}

fn generate(seed: u64) -> Case {
    let mut random = SplitMix(seed.wrapping_mul(0x2545_F491_4F6C_DD1D) ^ 0x0F0F);
    let mut studio = Studio::new();
    let rate = random.pick(&RATES);
    let initial = random.pick(&TEMPOS);
    let mut tick = 0;
    let changes: Vec<(i64, u32)> = (0..random.below(4))
        .map(|_| {
            tick += random.between(1, 3_000);
            (tick, random.pick(&TEMPOS))
        })
        .collect();
    let changes_ticks: Vec<(Tick, Tempo)> = changes
        .iter()
        .map(|&(at, milli)| (Tick(at), Tempo::from_milli_bpm(milli).unwrap()))
        .collect();
    studio.run(Command::SetTempoMap {
        tempo_map: TempoMap::new(Tempo::from_milli_bpm(initial).unwrap(), &changes_ticks).unwrap(),
    });
    let mut store = AssetStore::new(studio.dir.path().join("no-media-here"), BUDGET);
    let mut available = BTreeSet::new();
    let assets: Vec<AssetId> = (0..1 + random.below(4))
        .map(|index| {
            let native = random.pick(&NATIVES);
            let channels = random.pick(&[1_u16, 1, 2, 2, 3]);
            let longest = if random.chance(1, 8) { 3_000 } else { 300 };
            let frames = random.between(1, longest);
            let hash = format!("{:064x}", (u128::from(seed) << 16) | u128::from(index));
            let id = studio.record(
                &format!("a{index}.wav"),
                hash.clone(),
                channels,
                native,
                frames,
            );
            if !random.chance(1, 7) {
                let kept = usize::from(channels.min(2));
                let length = resampled_frames(frames as u64, native, rate) as usize;
                let pcm: Vec<f32> = (0..length * kept)
                    .map(|_| (random.unit() * 2.0 - 1.0) as f32)
                    .collect();
                let pcm = Pcm::new(kept as u8, pcm.into_boxed_slice()).unwrap();
                store.insert_synthetic(&hash, rate, pcm);
                available.insert(id);
            }
            id
        })
        .collect();
    let tracks: Vec<TrackId> = (0..1 + random.below(4)).map(|_| studio.track()).collect();
    let dense = random.chance(1, 3);
    let heaviest = assets
        .iter()
        .copied()
        .filter(|id| available.contains(id))
        .max_by_key(|id| {
            let asset = &studio.project.assets()[id];
            resampled_frames(asset.frames as u64, asset.sample_rate, rate)
        });
    for (index, &track) in tracks.iter().enumerate() {
        studio.mix(
            track,
            random.pick(&[0.0, 0.5, 1.0, 2.0, 4.0]),
            random.pick(&[-1.0, -0.3, 0.0, 0.5, 1.0]),
            random.chance(1, 5),
            random.chance(1, 5),
        );
        let count = if dense && index == 0 {
            18 + random.below(24)
        } else {
            random.below(8)
        };
        for _ in 0..count {
            let stacked = dense && index == 0 && random.chance(3, 4);
            let asset = match heaviest {
                Some(heavy) if stacked => heavy,
                _ => random.pick(&assets),
            };
            let frames = studio.project.assets()[&asset].frames;
            let offset = if stacked {
                0
            } else {
                random.between(0, frames - 1)
            };
            let length = if stacked {
                frames
            } else if random.chance(1, 3) {
                1
            } else {
                random.between(1, frames - offset)
            };
            let start = if dense && index == 0 {
                random.between(0, 2)
            } else if random.chance(1, 50) {
                random.between(1_000_000_000, 1_000_000_000_000)
            } else {
                random.between(0, 2_000)
            };
            studio.try_run(Command::AddClip {
                track,
                asset,
                start: Tick(start),
                source_offset: offset,
                source_frames: length,
            });
        }
        for _ in 0..random.below(4) {
            let kind = random.pick(&["purloom.gain", "purloom.peq", "vendor.mystery"]);
            let version = if random.chance(1, 8) { 2 } else { 1 };
            let keys = ["gain_db", "freq", "q", "bogus"];
            let params: Vec<(&str, f64)> = (0..random.below(4))
                .map(|_| (random.pick(&keys), random.unit()))
                .collect();
            studio.device(track, kind, version, !random.chance(1, 6), &params);
        }
    }
    let mut follow = SplitMix(seed ^ 0xC0DE_5EA3);
    for &track in &tracks {
        for _ in 0..follow.below(4) {
            let existing: Vec<Clip> = studio.project.clips_on_track(track).copied().collect();
            if existing.is_empty() {
                break;
            }
            let previous = follow.pick(&existing);
            let offset = previous.source_offset + previous.source_frames;
            let frames = studio.project.assets()[&previous.asset].frames;
            let Some(start) = studio.project.clip_end(previous.id) else {
                continue;
            };
            if offset < frames {
                studio.try_run(Command::AddClip {
                    track,
                    asset: previous.asset,
                    start,
                    source_offset: offset,
                    source_frames: follow.between(1, (frames - offset).min(60)),
                });
            }
        }
    }
    Case {
        studio,
        store,
        rate,
        initial,
        changes,
        available,
    }
}

#[derive(Clone, Copy)]
struct Kept {
    start: i128,
    pcm_start: i128,
    frames: i128,
}

fn fits(kept: &[Kept], start: i128, end: i128) -> bool {
    let mut points = vec![start];
    for clip in kept {
        for point in [clip.start, clip.start + clip.frames] {
            if start <= point && point < end {
                points.push(point);
            }
        }
    }
    points.iter().all(|&frame| {
        kept.iter()
            .filter(|clip| clip.start <= frame && frame < clip.start + clip.frames)
            .count()
            < MAX_OVERLAP
    })
}

fn merge(project: &Project, clips: &[&Clip]) -> Vec<Clip> {
    let mut runs: Vec<Clip> = Vec::new();
    let mut ends: Vec<(i64, i64)> = Vec::new();
    for clip in clips {
        let wanted = (clip.source_offset, clip.start.0);
        let open = runs
            .iter()
            .zip(&ends)
            .position(|(run, end)| run.asset == clip.asset && *end == wanted);
        let end = (
            clip.source_offset + clip.source_frames,
            project.clip_end(clip.id).unwrap().0,
        );
        match open {
            Some(at) => {
                runs[at].source_frames += clip.source_frames;
                ends[at] = end;
            }
            None => {
                runs.push(**clip);
                ends.push(end);
            }
        }
    }
    runs
}

struct Expected {
    buses: Vec<(u64, Vec<Kept>)>,
    diagnostics: Vec<(Subject, DiagnosticKind)>,
    content_end: i128,
}

fn expect(case: &Case) -> Expected {
    let project = &case.studio.project;
    let mut diagnostics = Vec::new();
    let mut referenced = BTreeSet::new();
    let any_solo = project.tracks().iter().any(|track| track.mix.solo);
    let (mut buses, mut content_end) = (Vec::new(), 0_i128);
    for track in project.tracks() {
        let mut clips: Vec<_> = project
            .clips()
            .values()
            .filter(|clip| clip.track == track.id)
            .collect();
        clips.sort_by_key(|clip| (clip.start, clip.id));
        let mut kept: Vec<Kept> = Vec::new();
        for clip in merge(project, &clips) {
            referenced.insert(clip.asset);
            if !case.available.contains(&clip.asset) {
                continue;
            }
            let native = project.assets()[&clip.asset].sample_rate;
            let first = nearest(i128::from(clip.source_offset), case.rate, native);
            let last = nearest(
                i128::from(clip.source_offset + clip.source_frames),
                case.rate,
                native,
            );
            let start = reference_start(case.initial, &case.changes, clip.start.0, case.rate);
            let subject = Subject::Clip(clip.id);
            if last == first {
                diagnostics.push((subject, DiagnosticKind::ClipTooShort));
            } else if start + (last - first) > i128::from(MAX_PLAN_FRAMES) {
                diagnostics.push((subject, DiagnosticKind::ClipOutOfRange));
            } else if !fits(&kept, start, start + (last - first)) {
                diagnostics.push((subject, DiagnosticKind::OverlapDepthExceeded));
            } else {
                kept.push(Kept {
                    start,
                    pcm_start: first,
                    frames: last - first,
                });
            }
        }
        let heard = audible(any_solo, track.mix.solo, track.mix.mute);
        if heard {
            for clip in &kept {
                content_end = content_end.max(clip.start + clip.frames);
            }
        }
        for device in track.devices.iter().filter(|device| device.enabled) {
            let allowed: &[&str] = match (device.kind.as_str(), device.module_version) {
                ("purloom.gain", 1) => &["gain_db"],
                ("purloom.peq", 1) => &["freq", "q", "gain_db"],
                _ => {
                    diagnostics.push((Subject::Device(device.id), DiagnosticKind::UnknownModule));
                    continue;
                }
            };
            for key in device.params.keys() {
                if !allowed.contains(&key.as_str()) {
                    diagnostics.push((
                        Subject::Device(device.id),
                        DiagnosticKind::UnknownParam(key.as_str().to_owned()),
                    ));
                }
            }
        }
        buses.push((track.id.0, kept));
    }
    for id in referenced {
        let asset = &project.assets()[&id];
        if !case.available.contains(&id) {
            diagnostics.push((
                Subject::Asset(id),
                DiagnosticKind::AssetUnavailable(AssetFailure::Missing),
            ));
        } else if asset.channels > 2 {
            diagnostics.push((Subject::Asset(id), DiagnosticKind::ChannelsDropped));
        }
    }
    Expected {
        buses,
        diagnostics,
        content_end,
    }
}

fn severity_of(kind: &DiagnosticKind) -> Severity {
    match kind {
        DiagnosticKind::AssetUnavailable(_)
        | DiagnosticKind::SampleUnavailable { .. }
        | DiagnosticKind::ClipOutOfRange
        | DiagnosticKind::Stretch(_)
        | DiagnosticKind::OverlapDepthExceeded
        | DiagnosticKind::UnknownModule
        | DiagnosticKind::TooDeep => Severity::Error,
        DiagnosticKind::ChannelsDropped
        | DiagnosticKind::SampleChannelsDropped { .. }
        | DiagnosticKind::UnknownAssetSlot(_)
        | DiagnosticKind::ClipTooShort
        | DiagnosticKind::UnknownParam(_)
        | DiagnosticKind::DanglingTarget
        | DiagnosticKind::LaneConflict
        | DiagnosticKind::LaneNotLive => Severity::Warning,
        DiagnosticKind::Graph(
            GraphDiag::UnknownKey { .. } | GraphDiag::UnitMismatch { .. } | GraphDiag::FanIn { .. },
        ) => Severity::Warning,
        DiagnosticKind::Graph(_) => Severity::Error,
    }
}

fn listed(diagnostics: &[(Subject, DiagnosticKind)]) -> Vec<String> {
    let mut lines: Vec<String> = diagnostics
        .iter()
        .map(|(subject, kind)| format!("{subject:?} {kind:?}"))
        .collect();
    lines.sort();
    lines
}

fn first_sound(compiled: &Compiled) -> i64 {
    compiled
        .plan
        .buses()
        .iter()
        .flat_map(|bus| bus.clips.iter().map(|clip| clip.start))
        .min()
        .unwrap_or(0)
}

#[test]
fn two_thousand_random_projects_compile_to_what_an_independent_model_predicts() {
    let registry = ModuleRegistry::builtin();
    let (mut kept_total, mut dropped_for_overlap, mut with_diagnostics) = (0, 0, 0);
    for seed in 0..CASES {
        let mut case = generate(seed);
        prepare_assets(&case.studio.project, &mut case.store, case.rate).unwrap();
        let first = compile(&case.studio.project, &case.store, &registry, case.rate).unwrap();
        let second = compile(&case.studio.project, &case.store, &registry, case.rate).unwrap();
        let expected = expect(&case);

        assert_eq!(first.diagnostics, second.diagnostics, "seed {seed}");
        assert!(
            first.diagnostics.windows(2).all(|pair| {
                (pair[0].subject, &pair[0].kind) <= (pair[1].subject, &pair[1].kind)
            }),
            "seed {seed}: {:?}",
            first.diagnostics
        );
        for Diagnostic { severity, kind, .. } in &first.diagnostics {
            assert_eq!(*severity, severity_of(kind), "seed {seed}");
        }
        let got: Vec<(Subject, DiagnosticKind)> = first
            .diagnostics
            .iter()
            .map(|d| (d.subject, d.kind.clone()))
            .collect();
        assert_eq!(listed(&got), listed(&expected.diagnostics), "seed {seed}");
        with_diagnostics += usize::from(!got.is_empty());
        dropped_for_overlap += got
            .iter()
            .filter(|d| d.1 == DiagnosticKind::OverlapDepthExceeded)
            .count();

        let buses = first.plan.buses();
        assert_eq!(buses.len(), expected.buses.len(), "seed {seed}");
        for (bus, (id, kept)) in buses.iter().zip(&expected.buses) {
            assert_eq!(bus.id, *id, "seed {seed}");
            let placed: Vec<(i128, i128, i128)> = bus
                .clips
                .iter()
                .map(|clip| {
                    (
                        i128::from(clip.start),
                        i128::from(clip.pcm_start),
                        i128::from(clip.frames),
                    )
                })
                .collect();
            let wanted: Vec<(i128, i128, i128)> = kept
                .iter()
                .map(|clip| (clip.start, clip.pcm_start, clip.frames))
                .collect();
            assert_eq!(placed, wanted, "seed {seed} bus {id}");
            for clip in kept {
                for frame in [
                    clip.start - 1,
                    clip.start,
                    clip.start + clip.frames - 1,
                    clip.start + clip.frames,
                ] {
                    let sounding: Vec<u32> = kept
                        .iter()
                        .enumerate()
                        .filter(|(_, other)| {
                            other.start <= frame && frame < other.start + other.frames
                        })
                        .map(|(index, _)| index as u32)
                        .collect();
                    assert_eq!(
                        bus.map.active_at(frame as i64),
                        sounding.as_slice(),
                        "seed {seed} bus {id} frame {frame}"
                    );
                }
            }
            kept_total += placed.len();
        }
        assert_eq!(
            i128::from(first.content_end),
            expected.content_end,
            "seed {seed}"
        );
        assert!(
            first.tail_frames <= 10 * u64::from(case.rate),
            "seed {seed}"
        );

        let start = first_sound(&first);
        let one = samples(first, case.rate, start, 96, 96);
        let two = samples(second, case.rate, start, 96, 96);
        assert_eq!(bits(&one), bits(&two), "seed {seed}");
    }
    assert!(kept_total > 3_000, "{kept_total}");
    assert!(dropped_for_overlap > 100, "{dropped_for_overlap}");
    assert!(with_diagnostics > 800, "{with_diagnostics}");
}
