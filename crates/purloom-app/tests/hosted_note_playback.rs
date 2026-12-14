#[allow(unused_imports)]
mod e2e_r2_support;

use e2e_r2_support::{HeadlessStudio, MS};
use purloom_app::{studio::Request, MidiRouting, PlaybackPort};
use purloom_core::{ClipId, Command, LoopRange, ModuleKind, NewNote, Tick, TrackId, SUITE_KIND};
use purloom_engine::{
    factory_def, make_mock_descriptor, HostedPluginSlot, ParamModEvent, PluginError, PluginEvent,
    PluginEventKind, PluginFormat, PluginInstance,
};
use purloom_plugin_host::RawWindowHandle;

const RATE: u32 = 48_000;

#[derive(Default)]
struct NoteGate(f32);

impl PluginInstance for NoteGate {
    fn latency_frames(&self) -> u32 {
        0
    }

    fn process(
        &mut self,
        _: &[&[f32]],
        output: &mut [&mut [f32]],
        events: &[PluginEvent],
        _: &[ParamModEvent],
    ) -> Result<(), PluginError> {
        let mut next = events.iter().peekable();
        for frame in 0..output[0].len() {
            let mut attack = false;
            while let Some(event) = next.next_if(|e| e.sample_offset == frame as u32) {
                match event.kind {
                    PluginEventKind::NoteOn { key, .. } => {
                        self.0 += key as f32 / 128.0;
                        attack = true;
                    }
                    PluginEventKind::NoteOff { .. }
                    | PluginEventKind::AllNotesOff
                    | PluginEventKind::AllSoundOff => self.0 = 0.0,
                    _ => {}
                }
            }
            let value = if attack { self.0 * 0.5 } else { self.0 };
            output[0][frame] = value;
            output[1][frame] = -value;
        }
        Ok(())
    }

    fn save_opaque_state(&mut self) -> Result<Vec<u8>, PluginError> {
        Ok(Vec::new())
    }

    fn load_opaque_state(&mut self, _: &[u8]) -> Result<(), PluginError> {
        Ok(())
    }

    fn open_editor(&mut self, _: RawWindowHandle, _: f32) -> Result<(), PluginError> {
        Err(PluginError::Unsupported("no editor".into()))
    }

    fn close_editor(&mut self) {}
}

fn add_part(song: &mut HeadlessStudio, key: u8) -> TrackId {
    let track = TrackId(
        song.commit(Command::AddTrack {
            name: format!("Part {key}"),
        })
        .changes
        .created[0],
    );
    let clip = ClipId(
        song.commit(Command::AddNoteClip {
            track,
            start: Tick(0),
            length: Tick(64),
        })
        .changes
        .created[0],
    );
    song.commit(Command::AddNotes {
        clip,
        notes: vec![NewNote {
            key,
            velocity: 127,
            start: Tick(13),
            length: Tick(35),
        }],
    });
    track
}

fn gate(track: TrackId, notes: bool) -> HostedPluginSlot {
    let mut desc = make_mock_descriptor(710, "test.live.note-gate", PluginFormat::Clap, 0);
    desc.supports_note_input = notes;
    desc.audio_inputs = if notes { 0 } else { 2 };
    HostedPluginSlot::new(
        710,
        track.0,
        1,
        desc,
        RATE,
        1024,
        Box::<NoteGate>::default(),
    )
}

fn settle(song: &mut HeadlessStudio) -> u64 {
    let port = song.port();
    port.advance(60 * MS);
    song.poll();
    song.settle_audio();
    let version = port.live.borrow().stats().plan_version;
    version
}

fn render(song: &mut HeadlessStudio, start: Tick, blocks: usize) -> Vec<f32> {
    let port = song.port();
    port.live.borrow_mut().stop();
    for _ in 0..2 {
        port.advance(10 * MS);
        port.render(512);
        song.poll();
    }
    port.live.borrow_mut().play_from(start);
    let mut out = Vec::new();
    for _ in 0..blocks {
        port.advance(10 * MS);
        out.extend(port.render(512));
        song.poll();
    }
    out
}

fn assert_output(pcm: &[f32], expected: impl Fn(usize) -> f32) {
    let ramp = RATE as usize / 100;
    assert!(!pcm.is_empty());
    for (frame, pair) in pcm.chunks_exact(2).enumerate() {
        let value = expected(frame) * (frame + 1).min(ramp) as f32 / ramp as f32;
        assert!(
            (pair[0] - value).abs() < 1e-6 && (pair[1] + value).abs() < 1e-6,
            "frame {frame}: {pair:?}, expected ±{value}"
        );
    }
}

fn assert_phrase(pcm: &[f32], start_frame: usize) {
    assert_output(pcm, |frame| {
        if !(325..1200).contains(&(start_frame + frame)) {
            0.0
        } else if frame == 0 || start_frame + frame == 325 {
            0.25
        } else {
            0.5
        }
    });
}

fn song_without_instrument(name: &str) -> (HeadlessStudio, TrackId, u64) {
    let mut song = HeadlessStudio::new(name, RATE);
    song.studio.request(Request::New {
        folder: song.temp.join("song"),
    });
    song.idle();
    let track = add_part(&mut song, 64);
    let _other = add_part(&mut song, 32);
    let dry = settle(&mut song);
    (song, track, dry)
}

fn song_with_instrument(name: &str) -> (HeadlessStudio, TrackId, u64) {
    let (mut song, track, dry) = song_without_instrument(name);
    song.studio
        .attach_external_plugin_slot(track, gate(track, true))
        .unwrap();
    let voiced = settle(&mut song);
    assert!(
        voiced > dry,
        "zero-latency synth did not rebuild the live plan"
    );

    (song, track, voiced)
}

#[test]
fn zero_latency_hosted_instrument_voices_only_its_track_and_resets_on_stop() {
    let (mut song, track, voiced) = song_with_instrument("hosted-note-playback");
    assert_phrase(&render(&mut song, Tick(0), 1), 0);
    assert_phrase(&render(&mut song, Tick(0), 3), 0);
    assert!(song.studio.remove_external_plugin(710));
    let detached = settle(&mut song);
    assert!(
        detached > voiced,
        "note routing survived the last detached synth"
    );
    assert!(render(&mut song, Tick(0), 3).iter().all(|s| *s == 0.0));
    song.studio
        .attach_external_plugin_slot(track, gate(track, false))
        .unwrap();
    assert_eq!(settle(&mut song), detached);
    assert!(render(&mut song, Tick(0), 3).iter().all(|s| *s == 0.0));
}

#[test]
fn hosted_instrument_chases_one_held_note_at_nonzero_start_until_original_end() {
    let (mut song, _, _) = song_with_instrument("hosted-note-chase");
    assert_phrase(&render(&mut song, Tick(13), 2), 325);
    assert_phrase(&render(&mut song, Tick(48), 2), 1200);
    assert_phrase(&render(&mut song, Tick(20), 2), 500);
}

#[test]
fn hosted_instrument_restarts_a_spanning_arrangement_note_once_per_wrap() {
    let (mut song, _, _) = song_with_instrument("hosted-note-wrap");
    song.port().live.borrow_mut().set_loop(Some(LoopRange {
        start: Tick(20),
        end: Tick(40),
    }));
    let pcm = render(&mut song, Tick(20), 4);
    assert_output(&pcm, |frame| if frame % 500 == 0 { 0.25 } else { 0.5 });
}

#[test]
fn hosted_instrument_allows_an_already_armed_track_to_route_until_detach() {
    let (mut song, track, _) = song_without_instrument("hosted-note-arm");
    assert!(song.studio.arm_midi(Some(track)).changed);
    assert_eq!(song.studio.midi_routing(), MidiRouting::NoInstrument);
    song.studio
        .attach_external_plugin_slot(track, gate(track, true))
        .unwrap();
    settle(&mut song);
    assert_eq!(song.studio.midi_routing(), MidiRouting::Routed);
    assert!(song.studio.remove_external_plugin(710));
    settle(&mut song);
    assert_eq!(song.studio.midi_routing(), MidiRouting::NoInstrument);
}

#[test]
fn hosted_instrument_chases_the_edited_gate_after_an_event_table_swap() {
    let (mut song, track, _) = song_without_instrument("hosted-note-table");
    let synth = factory_def("purloom.basic-synth", 1).unwrap().unwrap();
    song.commit(Command::AddSuiteDevice {
        track,
        position: 0,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: synth.suite_version,
        params: Default::default(),
        inner: synth.suite,
    });
    settle(&mut song);
    song.studio
        .attach_external_plugin_slot(track, gate(track, true))
        .unwrap();
    settle(&mut song);
    let port = song.port();
    let before = port.live.borrow().stats();
    let clip = song
        .studio
        .project()
        .track_note_clips(track)
        .next()
        .unwrap()
        .id;
    song.commit(Command::SetNotes {
        clip,
        notes: vec![NewNote {
            key: 72,
            velocity: 127,
            start: Tick(40),
            length: Tick(20),
        }],
    });
    settle(&mut song);
    let after = port.live.borrow().stats();
    assert_eq!(after.counters.event_swaps, before.counters.event_swaps + 1);
    assert_eq!(after.requests, before.requests);
    let pcm = render(&mut song, Tick(52), 1);
    assert_output(&pcm, |frame| match frame {
        0 => 72.0 / 256.0,
        1..200 => 72.0 / 128.0,
        _ => 0.0,
    });
}
