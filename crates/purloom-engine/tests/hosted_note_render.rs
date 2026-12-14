mod alloc_common;
mod compile_common;
mod instrument_common;

use compile_common::{Studio, BUDGET};
use instrument_common::{add_notes, decode_float, note_clip, registry};
use purloom_audio_io::OutputFormat;
use purloom_core::{Tick, TrackId};
use purloom_engine::{
    export_project_with_inserts, make_mock_descriptor, ExportError, ExportRange, ExportSettings,
    HostedPluginSlot, ParamModEvent, PluginError, PluginEvent, PluginEventKind, PluginFormat,
    PluginInstance, Tail,
};
use purloom_plugin_host::RawWindowHandle;

const RATE: u32 = 48_000;
#[derive(Default)]
struct Gate {
    note: Option<i32>,
    value: f32,
    attack: u32,
    age: u32,
}

impl PluginInstance for Gate {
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
            while let Some(event) = next.next_if(|e| e.sample_offset == frame as u32) {
                match event.kind {
                    PluginEventKind::NoteOn {
                        note_id,
                        key,
                        velocity,
                        ..
                    } => {
                        self.note = Some(note_id);
                        self.age = 0;
                        self.value = key as f32 / 128.0 * velocity as f32;
                    }
                    PluginEventKind::NoteOff { note_id, .. } if self.note == Some(note_id) => {
                        self.note = None;
                        self.value = 0.0;
                    }
                    PluginEventKind::AllNotesOff | PluginEventKind::AllSoundOff => {
                        self.note = None;
                        self.value = 0.0;
                    }
                    _ => {}
                }
            }
            self.age += 1;
            let ramp = self.age.min(self.attack.max(1)) as f32 / self.attack.max(1) as f32;
            output[0][frame] = self.value * ramp;
            output[1][frame] = -self.value * ramp;
        }
        if next.next().is_some() {
            return Err(PluginError::ProcessFailed(
                "event outside its audio block".into(),
            ));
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

fn instrument(track: TrackId, accepts_notes: bool, max_frames: u32) -> HostedPluginSlot {
    gate_with_attack(track, accepts_notes, max_frames, 0)
}
fn gate_with_attack(
    track: TrackId,
    accepts_notes: bool,
    max_frames: u32,
    attack: u32,
) -> HostedPluginSlot {
    let mut desc = make_mock_descriptor(71, "test.sample-gate", PluginFormat::Vst3, 0);
    desc.supports_note_input = accepts_notes;
    desc.audio_inputs = if accepts_notes { 0 } else { 2 };
    HostedPluginSlot::new(
        71,
        track.0,
        1,
        desc,
        RATE,
        max_frames,
        Box::new(Gate {
            attack,
            ..Default::default()
        }),
    )
}

fn song() -> (Studio, TrackId) {
    let mut studio = Studio::new();
    let track = studio.track();
    let clip = note_clip(&mut studio, track, 0, 200);
    add_notes(
        &mut studio,
        clip,
        &[(7, 57, 64, 127), (64, 31, 32, 127), (103, 67, 48, 63)],
    );
    (studio, track)
}

#[test]
fn a_hosted_instrument_receives_the_arrangement_without_a_builtin_voice() {
    let (studio, track) = song();
    let time = studio.project.tempo_map().at_rate(RATE).unwrap();
    let at = |tick| time.frame_at(Tick(tick)) as usize;
    for workers in [1, 3] {
        let mut bytes = Vec::new();
        let report = export_project_with_inserts(
            &studio.project,
            &mut studio.store(BUDGET),
            &registry(),
            RATE,
            &ExportSettings {
                format: OutputFormat::Float32,
                tail: Tail::Frames(149),
                ..Default::default()
            },
            workers,
            vec![instrument(
                track,
                true,
                if workers == 1 { 1024 } else { 97 },
            )],
            &mut bytes,
        )
        .unwrap();
        let pcm = decode_float(&bytes);
        assert_eq!(report.frames as usize, at(170) + 149);
        assert_eq!(pcm.len(), report.frames as usize * 2);
        for (frame, sample) in pcm.chunks_exact(2).enumerate() {
            let expected = if (at(7)..at(64)).contains(&frame) {
                0.5
            } else if (at(64)..at(95)).contains(&frame) {
                0.25
            } else if (at(103)..at(170)).contains(&frame) {
                0.375 * 63.0 / 127.0
            } else {
                0.0
            };
            assert!(
                (sample[0] - expected).abs() < 1e-6 && (sample[1] + expected).abs() < 1e-6,
                "frame {frame}, {sample:?}, expected ±{expected}"
            );
        }
    }
}

#[test]
fn an_audio_only_insert_does_not_turn_an_empty_bus_into_an_instrument() {
    let (studio, track) = song();
    let mut bytes = Vec::new();
    let r = export_project_with_inserts(
        &studio.project,
        &mut studio.store(BUDGET),
        &registry(),
        RATE,
        &ExportSettings::default(),
        1,
        vec![instrument(track, false, 1024)],
        &mut bytes,
    );
    assert!(matches!(r, Err(ExportError::NothingToExport)), "{r:?}");
    assert!(bytes.is_empty());
}

#[test]
fn exporting_the_middle_of_a_held_note_preserves_its_envelope_and_release() {
    let (studio, track) = song();
    let render = |range| {
        let mut bytes = Vec::new();
        export_project_with_inserts(
            &studio.project,
            &mut studio.store(BUDGET),
            &registry(),
            RATE,
            &ExportSettings {
                format: OutputFormat::Float32,
                range,
                tail: Tail::Frames(0),
                ..Default::default()
            },
            3,
            vec![gate_with_attack(track, true, 97, 600)],
            &mut bytes,
        )
        .unwrap();
        decode_float(&bytes)
    };
    let full = render(ExportRange::Arrangement);
    for (start, end) in [(20, 40), (20, 103), (64, 95), (95, 165)] {
        let crop = render(ExportRange::Ticks(Tick(start)..Tick(end)));
        let expected = &full[start as usize * 50..end as usize * 50];
        assert_eq!(crop.len(), expected.len());
        for (i, (&got, &want)) in crop.iter().zip(expected).enumerate() {
            assert_eq!(got, want, "range {start}..{end} sample {i}");
        }
    }
}

#[test]
fn a_bypassed_synth_stays_dry_but_consumes_its_release() {
    let (_, track) = song();
    let mut slot = instrument(track, true, 1024);
    let run = |slot: &mut HostedPluginSlot, expected: f32| {
        let mut left = [0.0_f32; 1024];
        let mut right = [0.0_f32; 1024];
        slot.process_stereo(&mut left, &mut right);
        for (i, (&l, &r)) in left.iter().zip(&right).enumerate().skip(768) {
            assert_eq!((l, r), (expected, -expected), "frame {i}");
        }
    };
    assert!(slot.push_event(PluginEvent {
        flags: 0,
        sample_offset: 0,
        kind: PluginEventKind::NoteOn {
            channel: 0,
            key: 64,
            note_id: 0,
            velocity: 1.0
        }
    }));
    run(&mut slot, 0.5);
    slot.set_bypass(true);
    run(&mut slot, 0.0);
    run(&mut slot, 0.0);
    assert!(slot.push_event(PluginEvent {
        flags: 0,
        sample_offset: 10,
        kind: PluginEventKind::NoteOff {
            channel: 0,
            key: 64,
            note_id: 0,
            velocity: 0.0
        }
    }));
    run(&mut slot, 0.0);
    slot.set_bypass(false);
    run(&mut slot, 0.0);
}

#[test]
fn unrepresentable_note_burst_fails_the_print_rather_than_losing_gates() {
    let mut studio = Studio::new();
    let track = studio.track();
    let clip = note_clip(&mut studio, track, 0, 200);
    let keys: Vec<_> = (24..100).map(|key| (3, 90, key, 83)).collect();
    add_notes(&mut studio, clip, &keys);
    let mut bytes = Vec::new();
    let result = export_project_with_inserts(
        &studio.project,
        &mut studio.store(BUDGET),
        &registry(),
        RATE,
        &ExportSettings::default(),
        1,
        vec![instrument(track, true, 1024)],
        &mut bytes,
    );
    let err = result.unwrap_err();
    assert!(
        matches!(err, ExportError::Io(_)) && err.to_string().contains("test.sample-gate"),
        "{err:?}"
    );
}

#[test]
fn seeking_the_edited_held_gate_swaps_and_retires_its_index_without_callback_heap_work() {
    use purloom_engine::{compile_events, compile_offline_mix, Engine, EngineConfig};
    let (studio, track) = song();
    let (compiled, guard) = compile_offline_mix(
        &studio.project,
        &studio.store(BUDGET),
        &registry(),
        RATE,
        vec![instrument(track, true, 97)],
    )
    .unwrap();
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), compiled.plan).unwrap();
    let mut edit = Studio::new();
    let track2 = edit.track();
    let clip = note_clip(&mut edit, track2, 0, 300);
    add_notes(&mut edit, clip, &[(160, 80, 72, 127)]);
    let view = edit.project.tempo_map().at_rate(RATE).unwrap();
    let events = compile_events(&edit.project, &view, track2);
    engine.swap_events(track.0, events).unwrap();
    engine.seek(view.frame_at(Tick(220))).unwrap();
    engine.play().unwrap();
    let mut pcm = [0.0; 2048];
    let heap = alloc_common::heap_events_during(|| processor.process(&mut pcm));
    assert_eq!(heap, 0);
    guard.validate().unwrap();
    for (i, pair) in pcm.chunks_exact(2).enumerate() {
        let expect = if i < 500 { 72.0 / 128.0 } else { 0.0 };
        assert_eq!(pair, [expect, -expect], "frame {i}");
    }
    assert_eq!(engine.collect_retired(), 1);
}
