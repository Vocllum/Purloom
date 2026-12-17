mod alloc_common;
mod compile_common;

use std::f64::consts::TAU;
use std::sync::Arc;

use alloc_common::heap_events_during;
use compile_common::{build, Studio, BUDGET};
use purloom_core::{Command, ModuleKind, ParamKey, SUITE_KIND};
use purloom_engine::{
    factory_def, host_with_midi, DeviceFormat, EngineConfig, HostControl, HostState, ManualClock,
    MidiSender, Pump, PumpConfig,
};

const RATE: u32 = 48_000;
const FRAMES: usize = 256;
const BLOCK_NS: u64 = FRAMES as u64 * 1_000_000_000 / RATE as u64;
const ORIGIN: u64 = 1_000_000_000;
const CH: u8 = 1;
const OTHER_CH: u8 = 6;
const A4: u8 = 69;
const B4: u8 = 71;
const C4: u8 = 60;
const D4: u8 = 62;
const CENTER: u16 = 8192;
const HIGH: u16 = 16_383;
const LOW: u16 = 0;

type Block = [f32; FRAMES * 2];

struct Rig {
    control: HostControl,
    pump: Pump,
    sender: MidiSender,
    second: MidiSender,
    clock: Arc<ManualClock>,
    now_ns: u64,
    bus: u64,
    other_bus: Option<u64>,
}

impl Rig {
    fn new() -> Self {
        Self::with_second_track(false)
    }

    fn with_second_track(second_track: bool) -> Self {
        let mut studio = Studio::new();
        let track = studio.track();
        let other = second_track.then(|| studio.track());
        let mut preset = factory_def("purloom.basic-synth", 1).unwrap().unwrap();
        let osc = preset
            .suite
            .0
            .nodes
            .iter_mut()
            .find(|node| node.kind.as_str() == "purloom.osc")
            .unwrap();
        osc.params.insert(ParamKey::new("wave").unwrap(), 0.0);
        for track in Some(track).into_iter().chain(other) {
            studio.run(Command::AddSuiteDevice {
                track,
                position: 0,
                kind: ModuleKind::new(SUITE_KIND).unwrap(),
                module_version: preset.suite_version,
                params: Default::default(),
                inner: preset.suite.clone(),
            });
            studio.mix(track, 0.25, 0.0, false, false);
        }
        let plan = build(&studio.project, &mut studio.store(BUDGET), RATE).plan;
        let clock = Arc::new(ManualClock::new(ORIGIN));
        let (mut control, pump, mut ports) = host_with_midi(
            EngineConfig::new(RATE).with_dag_workers(1),
            PumpConfig {
                stage_frames: FRAMES,
                declick: false,
                ..PumpConfig::new(DeviceFormat::F32, 2)
            },
            plan,
            clock.clone(),
        )
        .unwrap();
        control.arm(Some(track.0)).unwrap();
        control.play().unwrap();
        let mut rig = Self {
            control,
            pump: pump.without_midi_fallback(),
            sender: ports.take_sender(0).unwrap(),
            second: ports.take_sender(3).unwrap(),
            clock,
            now_ns: ORIGIN,
            bus: track.0,
            other_bus: other.map(|track| track.0),
        };
        assert!(peak(&rig.block()) < 1e-6, "empty graph is not silent");
        rig
    }

    fn block(&mut self) -> Block {
        self.now_ns += BLOCK_NS;
        self.clock.set(self.now_ns);
        let mut out = [f32::NAN; FRAMES * 2];
        assert_eq!(
            heap_events_during(|| self.pump.render(&mut out)),
            0,
            "armed MIDI audio callback allocated or freed on the Rust heap"
        );
        let telemetry = self.control.telemetry();
        assert_eq!(telemetry.state(), HostState::Running);
        assert_eq!(telemetry.panic_count(), 0);
        assert_eq!(telemetry.midi_dropped(), 0);
        assert!(out.iter().all(|sample| sample.is_finite()));
        out
    }

    fn push(&mut self, bytes: [u8; 3]) {
        let count = self.control.telemetry().midi_accepted();
        assert_eq!(
            heap_events_during(|| self.sender.push_raw(&bytes)),
            0,
            "MIDI ingress allocated or freed on the Rust heap"
        );
        assert_eq!(self.control.telemetry().midi_accepted(), count + 1);
    }

    fn note_on(&mut self, channel: u8, key: u8) {
        self.push([0x90 | channel, key, 110]);
    }

    fn bend(&mut self, channel: u8, raw: u16) {
        self.push([0xE0 | channel, (raw & 0x7F) as u8, (raw >> 7) as u8]);
    }

    fn arm(&mut self, armed: bool) {
        self.control.arm(armed.then_some(self.bus)).unwrap();
    }

    fn settled_mono(&mut self) -> Vec<f32> {
        for _ in 0..40 {
            self.block();
        }
        let mut mono = Vec::with_capacity(32 * FRAMES);
        for _ in 0..32 {
            mono.extend(self.block().chunks_exact(2).map(|pair| pair[0]));
        }
        assert!(
            peak(&mono) > 0.005,
            "the routed factory instrument is silent"
        );
        mono
    }
}

fn peak(pcm: &[f32]) -> f32 {
    pcm.iter().map(|s| s.abs()).fold(0.0, f32::max)
}

fn max_delta(a: &Block, b: &Block) -> f32 {
    a.iter()
        .zip(b)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max)
}

fn pitch_hz(midi_key: u8) -> f64 {
    440.0 * ((f64::from(midi_key) - 69.0) / 12.0).exp2()
}

fn crossing_hz(samples: &[f32]) -> f64 {
    let mut first = None;
    let mut last = 0.0;
    let mut count = 0;
    for (i, pair) in samples.windows(2).enumerate() {
        let [a, b] = [f64::from(pair[0]), f64::from(pair[1])];
        if a < 0.0 && b >= 0.0 {
            last = i as f64 - a / (b - a);
            first.get_or_insert(last);
            count += 1;
        }
    }
    assert!(count > 8, "no sustained periodic output: {count} crossings");
    f64::from(RATE) * f64::from(count - 1) / (last - first.unwrap())
}

fn assert_pitch(actual: f64, expected: f64, label: &str) {
    assert!(
        (actual - expected).abs() < 2.0,
        "{label}: {actual:.2} Hz, expected {expected:.2} Hz"
    );
}

fn first_attack(note: u8, bend: Option<u16>) -> Block {
    let mut rig = Rig::new();
    if let Some(raw) = bend {
        rig.bend(CH, raw);
    }
    assert!(
        peak(&rig.block()) < 1e-6,
        "pre-attack pitch bend started a voice"
    );
    rig.note_on(CH, note);
    rig.block()
}

#[test]
fn a_bend_received_before_note_on_changes_the_first_attack() {
    let neutral = first_attack(A4, None);
    let transposed = first_attack(B4, None);
    let bent = first_attack(A4, Some(HIGH));
    let separation = max_delta(&neutral, &transposed);
    assert!(
        separation > 0.005,
        "first-block pitch reference is not observable"
    );
    let error = max_delta(&bent, &transposed);
    assert!(
        error < 0.15 * separation,
        "armed pre-bend did not reach the attack: transposed error {error}, unbent separation {separation}"
    );
}

#[test]
fn bend_moves_a_held_note_in_both_directions_and_center_restores_pitch() {
    let mut rig = Rig::new();
    rig.note_on(CH, A4);
    assert_pitch(crossing_hz(&rig.settled_mono()), pitch_hz(A4), "neutral A4");

    rig.bend(CH, HIGH);
    assert_pitch(
        crossing_hz(&rig.settled_mono()),
        pitch_hz(B4),
        "positive bend on a held A4",
    );
    rig.bend(CH, LOW);
    assert_pitch(
        crossing_hz(&rig.settled_mono()),
        pitch_hz(67),
        "negative bend on the same held A4",
    );
    rig.bend(CH, CENTER);
    assert_pitch(
        crossing_hz(&rig.settled_mono()),
        pitch_hz(A4),
        "center bend on the same held A4",
    );
}

#[test]
fn rearming_the_same_bus_does_not_reuse_the_previous_bend() {
    let mut rig = Rig::new();
    rig.bend(CH, HIGH);
    rig.block();
    rig.note_on(CH, A4);
    let before = crossing_hz(&rig.settled_mono());
    rig.arm(false);
    for _ in 0..128 {
        rig.block();
    }
    assert!(
        peak(&rig.block()) < 1e-5,
        "disarm left the armed note sounding"
    );

    rig.bend(CH, LOW);
    assert!(
        peak(&rig.block()) < 1e-5,
        "disarmed expression produced audio"
    );
    rig.arm(true);
    rig.block();
    rig.note_on(CH, A4);
    assert_pitch(
        crossing_hz(&rig.settled_mono()),
        pitch_hz(A4),
        "fresh attack after same-bus rearm",
    );
    assert_pitch(before, pitch_hz(B4), "the prior arm was genuinely bent");
}

fn tone(samples: &[f32], hz: f64) -> f64 {
    let mut re = 0.0;
    let mut im = 0.0;
    let mut weight_sum = 0.0;
    for (i, &sample) in samples.iter().enumerate() {
        let t = i as f64;
        let weight = 0.5 - 0.5 * (TAU * t / (samples.len() - 1) as f64).cos();
        let (sin, cos) = (TAU * hz * t / f64::from(RATE)).sin_cos();
        re += f64::from(sample) * weight * cos;
        im += f64::from(sample) * weight * sin;
        weight_sum += weight;
    }
    2.0 * re.hypot(im) / weight_sum
}

#[test]
fn a_bend_leaves_the_other_simultaneously_held_midi_channel_unbent() {
    let mut rig = Rig::new();
    rig.note_on(CH, A4);
    rig.note_on(OTHER_CH, C4);
    let before = rig.settled_mono();
    for key in [A4, C4] {
        assert!(
            tone(&before, pitch_hz(key)) > 0.003,
            "the frequency test never received both voices, missing key {key}"
        );
    }

    rig.bend(CH, HIGH);
    let after = rig.settled_mono();
    let target = tone(&after, pitch_hz(B4));
    let target_unbent = tone(&after, pitch_hz(A4));
    let other = tone(&after, pitch_hz(C4));
    let other_bent = tone(&after, pitch_hz(D4));
    assert!(
        target > 0.003 && target > 5.0 * target_unbent,
        "requested channel did not bend: B4={target}, A4={target_unbent}"
    );
    assert!(
        other > 0.003 && other > 5.0 * other_bent,
        "bend leaked to the other held channel: C4={other}, D4={other_bent}"
    );
}

#[test]
fn queued_controls_before_a_route_change_cannot_detune_the_next_attack() {
    let mut rig = Rig::new();
    rig.bend(CH, HIGH);
    rig.arm(false);
    rig.bend(CH, LOW);
    rig.arm(true);
    rig.note_on(CH, A4);
    assert_pitch(
        crossing_hz(&rig.settled_mono()),
        pitch_hz(A4),
        "old bend crossed the arm boundary",
    );
}

#[test]
fn a_same_frame_bend_after_rearm_survives_redundant_arm_commands() {
    let mut rig = Rig::new();
    rig.bend(CH, HIGH);
    rig.arm(false);
    rig.arm(true);
    rig.bend(CH, CENTER + 2730);
    rig.arm(true);
    rig.note_on(CH, A4);
    let hz = pitch_hz(A4) * (2.0_f64 * 2730.0 / 8191.0 / 12.0).exp2();
    assert_pitch(
        crossing_hz(&rig.settled_mono()),
        hz,
        "fresh fractional bend",
    );
}

#[test]
fn sustained_voice_follows_a_bend_after_the_key_is_lifted() {
    let mut rig = Rig::new();
    rig.note_on(CH, A4);
    rig.push([0xb0 | CH, 64, 127]);
    rig.block();
    rig.push([0x80 | CH, A4, 0]);
    assert_pitch(
        crossing_hz(&rig.settled_mono()),
        pitch_hz(A4),
        "sustained A4",
    );
    rig.bend(CH, HIGH);
    assert_pitch(
        crossing_hz(&rig.settled_mono()),
        pitch_hz(B4),
        "bent sustained A4",
    );
}

#[test]
fn deferred_controls_check_their_own_queue_even_when_every_timestamp_is_the_same() {
    let mut rig = Rig::new();
    for _ in 0..600 {
        rig.push([0xb0 | CH, 1, 1]);
    }
    rig.arm(false);
    rig.bend(CH, LOW);
    rig.arm(true);
    rig.note_on(CH, A4);
    let old = rig.settled_mono();
    assert_pitch(
        crossing_hz(&old),
        pitch_hz(A4),
        "two callbacks of stale controls",
    );
    assert_eq!(
        heap_events_during(|| rig.second.push_raw(&[0xe0 | CH, 127, 127])),
        0
    );
    assert_pitch(
        crossing_hz(&rig.settled_mono()),
        pitch_hz(B4),
        "fresh control on a lightly used port",
    );
}

#[test]
fn rejected_disarm_does_not_discard_an_inflight_bend() {
    let mut rig = Rig::new();
    rig.bend(CH, HIGH);
    for _ in 0..EngineConfig::new(RATE).commands {
        rig.arm(true);
    }
    assert!(matches!(
        rig.control.arm(None),
        Err(purloom_engine::EngineError::QueueFull)
    ));
    rig.note_on(CH, A4);
    assert_pitch(
        crossing_hz(&rig.settled_mono()),
        pitch_hz(B4),
        "rejected routing command",
    );
}

#[test]
fn a_crowded_arrangement_delays_but_cannot_swallow_the_only_pitch_reset() {
    use purloom_devices::EventKind;
    use purloom_engine::{EventTable, PlanNoteEvent, EVENT_CAP_GLOBAL};
    let mut rig = Rig::new();
    rig.note_on(CH, A4);
    rig.bend(CH, HIGH);
    assert_pitch(crossing_hz(&rig.settled_mono()), pitch_hz(B4), "bent entry");
    let frame = rig.control.telemetry().position();
    let events: Vec<_> = (1..=EVENT_CAP_GLOBAL as u64)
        .map(|note| PlanNoteEvent {
            frame,
            kind: EventKind::NoteOff,
            note,
            key: 60,
            velocity: 0.,
        })
        .collect();
    let offs = events.iter().map(|e| (e.note, e.frame)).collect();
    rig.control
        .swap_events(
            rig.bus,
            EventTable {
                events: events.into(),
                offs,
            },
        )
        .unwrap();
    rig.bend(CH, CENTER);
    rig.block();
    assert_eq!(rig.control.telemetry().position(), frame + FRAMES as i64);
    assert_pitch(
        crossing_hz(&rig.settled_mono()),
        pitch_hz(A4),
        "pitch reset after a full arrangement span",
    );
}

#[test]
fn a_physical_all_notes_off_preserves_pitch_while_input_disconnect_resets_it() {
    for disconnect in [false, true] {
        let mut rig = Rig::new();
        rig.bend(CH, HIGH);
        rig.block();
        if disconnect {
            assert!(rig.sender.all_notes_off());
        } else {
            rig.push([0xb0 | CH, 123, 0]);
        }
        rig.note_on(CH, A4);
        assert_pitch(
            crossing_hz(&rig.settled_mono()),
            pitch_hz(if disconnect { A4 } else { B4 }),
            "channel mode and synthetic disconnect",
        );
    }
}

#[test]
fn same_frame_panic_kills_earlier_but_not_later_attacks() {
    for cc in [120, 123] {
        let mut rig = Rig::new();
        rig.note_on(CH, A4);
        rig.push([0xb0 | CH, cc, 0]);
        for _ in 0..48 {
            rig.block();
        }
        assert!(
            peak(&rig.block()) < 1e-6,
            "stuck voice after CC{cc} at the attack timestamp"
        );
        rig.push([0xb0 | CH, cc, 0]);
        rig.note_on(CH, A4);
        assert_pitch(
            crossing_hz(&rig.settled_mono()),
            pitch_hz(A4),
            "new note after panic",
        );
    }
}

#[test]
fn a_bent_minimum_gate_keeps_its_pitch_during_the_one_frame_attack() {
    let tap = |key, bent| {
        let mut rig = Rig::new();
        if bent {
            rig.bend(CH, HIGH);
        }
        rig.note_on(CH, key);
        rig.push([0x80 | CH, key, 0]);
        rig.block()
    };
    let neutral = tap(A4, false);
    let target = tap(B4, false);
    let bent = tap(A4, true);
    let separation = max_delta(&neutral, &target);
    let error = max_delta(&bent, &target);
    assert!(
        separation > 1e-7,
        "inaudible one-frame control: {separation}"
    );
    assert!(
        error < 0.15 * separation,
        "one-frame attack played without its bend: error {error} vs {separation}"
    );
}

#[test]
fn old_wheel_and_current_wheel_on_two_real_instrument_tracks_do_not_mix() {
    let mut rig = Rig::with_second_track(true);
    rig.bend(CH, LOW);
    rig.control.arm(rig.other_bus).unwrap();
    rig.note_on(CH, A4);
    assert_pitch(
        crossing_hz(&rig.settled_mono()),
        pitch_hz(A4),
        "track B ignores track A's wheel",
    );
    rig.bend(CH, HIGH);
    assert_pitch(
        crossing_hz(&rig.settled_mono()),
        pitch_hz(B4),
        "current armed track B",
    );
}

#[test]
fn queued_gate_from_a_former_track_does_not_play_the_new_instrument() {
    let mut rig = Rig::with_second_track(true);
    rig.note_on(CH, C4);
    rig.control.arm(rig.other_bus).unwrap();
    for _ in 0..10 {
        assert!(
            peak(&rig.block()) < 1e-6,
            "old track's attack sounded on the new instrument"
        );
    }
    rig.note_on(CH, A4);
    assert_pitch(
        crossing_hz(&rig.settled_mono()),
        pitch_hz(A4),
        "new track's attack",
    );
}

#[test]
fn late_old_port_panic_and_disconnect_cannot_kill_the_new_tracks_bent_attack() {
    for disconnect in [false, true] {
        let mut rig = Rig::with_second_track(true);
        // Both ports share the same timestamp. The current note from port 0 drains before port 3.
        if disconnect {
            assert!(rig.second.all_notes_off());
        } else {
            rig.second.push_raw(&[0xb0 | CH, 123, 0]);
        }
        rig.control.arm(rig.other_bus).unwrap();
        rig.note_on(CH, A4);
        rig.bend(CH, HIGH);
        assert_pitch(
            crossing_hz(&rig.settled_mono()),
            pitch_hz(B4),
            "current track survived retired port",
        );
    }
}
