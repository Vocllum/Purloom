mod compile_common;

use compile_common::{Studio, BUDGET};
use purloom_core::{Command, LanePoint, Shape, Target, Tick, TrackId};
use purloom_engine::{
    compile_offline_mix, make_mock_descriptor, prepare_assets, Engine, EngineConfig,
    HostedPluginSlot, ModuleRegistry, ParamModEvent, PluginError, PluginEvent, PluginFormat,
    PluginInstance,
};
use purloom_plugin_host::RawWindowHandle;

const RATE: u32 = 48_000;
const START: Tick = Tick(96);
const END: Tick = Tick(120);

struct Delay {
    ring: Vec<[f32; 2]>,
    cursor: usize,
}

impl PluginInstance for Delay {
    fn latency_frames(&self) -> u32 {
        (self.ring.len() - 1) as u32
    }

    fn process(
        &mut self,
        input: &[&[f32]],
        out: &mut [&mut [f32]],
        _: &[PluginEvent],
        _: &[ParamModEvent],
    ) -> Result<(), PluginError> {
        for i in 0..out[0].len() {
            self.ring[self.cursor] = [input[0][i], input[1][i]];
            self.cursor = (self.cursor + 1) % self.ring.len();
            [out[0][i], out[1][i]] = self.ring[self.cursor];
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

fn play(song: &Studio, track: TrackId, delay: usize, offset: i64, warmup: usize) -> Vec<f32> {
    let view = song.project.tempo_map().at_rate(RATE).unwrap();
    let range = view.frame_at(START)..view.frame_at(END);
    let frames = (range.end - range.start) as usize;
    assert_eq!(frames, 600);
    let mut descriptor = make_mock_descriptor(701, "test.delay", PluginFormat::Clap, delay as u32);
    descriptor.supports_note_input = false;
    let slot = HostedPluginSlot::new(
        701,
        track.0,
        1,
        descriptor,
        RATE,
        128,
        Box::new(Delay {
            ring: vec![[0.0; 2]; delay + 1],
            cursor: 0,
        }),
    );
    let mut store = song.store(BUDGET);
    prepare_assets(&song.project, &mut store, RATE).unwrap();
    let (compiled, guard) = compile_offline_mix(
        &song.project,
        &store,
        &ModuleRegistry::builtin(),
        RATE,
        vec![slot],
    )
    .unwrap();
    assert_eq!(guard.priming_frames(), delay as u64);
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), compiled.plan).unwrap();
    let seek = range.start + offset;
    engine
        .seek(if warmup == 0 { seek } else { range.start })
        .unwrap();
    engine.set_loop(Some(range)).unwrap();
    engine.play().unwrap();
    if warmup > 0 {
        for _ in 0..warmup {
            processor.process(&mut [0.0; 97 * 2]);
        }
        engine.seek(seek).unwrap();
    }
    let mut pcm = vec![0.0; (frames * 4 + delay) * 2];
    for chunk in pcm.chunks_mut(97 * 2) {
        processor.process(chunk);
    }
    guard.validate().unwrap();
    if warmup == 0 {
        assert!(pcm[..delay * 2].iter().all(|&s| s == 0.0));
    }
    pcm.split_off(delay * 2)
}

fn check_loop(delay: usize, offset: i64, warmup: usize) {
    let mut song = Studio::new();
    let track = song.track();
    let asset = song.float("constant.wav", &[0.25; 9_600], 2, RATE);
    song.clip(track, asset, 0, 0, 4_800);
    let point = |tick, value| LanePoint {
        tick,
        value,
        shape: Shape::Linear,
    };
    song.run(Command::AddLane {
        target: Target::Pan(track),
        points: vec![point(Tick(0), 0.85), point(START, -0.85), point(END, 0.85)],
    });
    let reference = play(&song, track, 0, offset, warmup);
    let actual = play(&song, track, delay, offset, warmup);
    let first_cycle = (-offset).rem_euclid(600) as usize;
    for cycle in reference[first_cycle * 2..].chunks_exact(600 * 2) {
        assert!(cycle[0] > 2.0 * cycle[1]);
        assert!(cycle[1199] > 2.0 * cycle[1198]);
    }
    assert_eq!(reference.len(), actual.len());
    for (i, (&expected, &got)) in reference.iter().zip(&actual).enumerate() {
        assert!(
            (expected - got).abs() < 1e-6,
            "delay={delay} source frame={} channel={} expected={expected} got={got}",
            i / 2,
            i % 2
        );
    }
}

#[test]
fn hosted_loop_pdc_pan_finishes_the_outgoing_cycle_after_wrap() {
    check_loop(137, 0, 0);
}

#[test]
fn hosted_loop_pdc_pan_keeps_moving_when_delay_exceeds_the_loop() {
    check_loop(1024, 0, 0);
}

#[test]
fn hosted_loop_pdc_keeps_audio_before_the_loop_linear_during_priming() {
    check_loop(1257, -313, 0);
}

#[test]
fn hosted_loop_pdc_seek_mid_cycle_after_wraps_starts_a_new_source_clock() {
    check_loop(600, 211, 17);
    check_loop(1024, 211, 17);
}
