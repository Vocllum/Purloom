use super::captured_notes;
use purloom_core::{
    ExprBreakpoint, NoteExpression, RateMap, SegmentCurve, Tempo, TempoMap, Tick,
    MAX_EXPR_BREAKPOINTS, PPQ,
};
use purloom_engine::{parse_midi, CapturedMidiEvent};

fn ev(sample_pos: u64, bytes: &[u8]) -> CapturedMidiEvent {
    CapturedMidiEvent {
        sample_pos,
        tick_hint: -987_654,
        msg: parse_midi(bytes),
    }
}

fn at(map: &RateMap, clip: Tick, base: u64, t: i64, bytes: &[u8]) -> CapturedMidiEvent {
    ev(
        base + u64::try_from(map.frame_at(Tick(clip.0 + t)) - map.frame_at(clip)).unwrap(),
        bytes,
    )
}

fn constant() -> RateMap {
    TempoMap::default().at_rate(48_000).unwrap()
}

fn hold(tick: i64, value: f32) -> ExprBreakpoint {
    ExprBreakpoint {
        offset_ticks: Tick(tick),
        value,
        curve: SegmentCurve::Hold,
    }
}

#[test]
fn actual_44100_clock_at_playhead_crosses_tempo_and_ignores_orphan_offs() {
    let map = TempoMap::new(Tempo::DEFAULT, &[(Tick(960), Tempo::from_bpm(60).unwrap())])
        .unwrap()
        .at_rate(44_100)
        .unwrap();
    let start = Tick(720);
    let e = |t, bytes: &[u8]| at(&map, start, 11_000, t, bytes);
    let rows = captured_notes(
        &[
            e(600, &[0x80, 69, 55]),
            ev(2000, &[0x80, 82, 1]),
            e(0, &[0x90, 69, 101]),
            e(360, &[0x91, 67, 88]),
            e(720, &[0x81, 67, 0]),
            ev(u64::MAX, &[0x82, 55, 1]),
        ],
        &map,
        start,
    )
    .unwrap();
    let gates: Vec<_> = rows
        .iter()
        .map(|(n, _)| (n.start.0, n.length.0, n.key, n.velocity))
        .collect();
    assert_eq!(gates, vec![(0, 600, 69, 101), (360, 360, 67, 88)]);
    assert_eq!(rows[0].1.as_ref().unwrap().release_velocity, 55);
    assert!(rows[1].1.is_none());
}

#[test]
fn late_bend_is_a_step_and_expression_stays_on_its_channel_and_key() {
    let map = constant();
    let e = |t, bytes: &[u8]| at(&map, Tick::ZERO, 10_000, t, bytes);
    let rows = captured_notes(
        &[
            e(0, &[0x90, 69, 100]),
            e(0, &[0x91, 69, 85]),
            e(0, &[0x90, 72, 96]),
            e(500, &[0xE0, 127, 127]),
            e(525, &[0xA0, 69, 100]),
            e(550, &[0xB0, 74, 88]),
            e(575, &[0xD1, 63]),
            e(600, &[0xE0, 0, 0]),
            e(800, &[0x80, 69, 64]),
            e(800, &[0x91, 69, 0]),
            e(800, &[0x80, 72, 0]),
        ],
        &map,
        Tick::ZERO,
    )
    .unwrap();
    assert_eq!(rows.len(), 3);
    let a = rows[0].1.as_ref().expect("channel 0 note expression");
    assert_eq!((rows[0].0.velocity, a.release_velocity), (100, 64));
    assert_eq!(
        a.pitch_envelope,
        vec![hold(0, 0.0), hold(500, 200.0), hold(600, -200.0)]
    );
    assert_eq!(
        a.pressure_envelope,
        vec![hold(0, 0.0), hold(525, 100.0 / 127.0)]
    );
    assert_eq!(
        a.timbre_envelope,
        vec![hold(0, 0.0), hold(550, 88.0 / 127.0)]
    );
    let b = rows[1].1.as_ref().unwrap();
    assert_eq!(b.release_velocity, 0);
    assert_eq!(
        b.pressure_envelope,
        vec![hold(0, 0.0), hold(575, 63.0 / 127.0)]
    );
    assert!(b.pitch_envelope.is_empty() && b.timbre_envelope.is_empty());
    let chord = rows[2].1.as_ref().unwrap();
    assert!(chord.pressure_envelope.is_empty());
    assert_eq!(chord.pitch_envelope, a.pitch_envelope);
    assert_eq!(chord.timbre_envelope, a.timbre_envelope);
}

#[test]
fn retrigger_short_gate_and_held_fallback_preserve_note_identity() {
    let map = constant();
    let e = |t, bytes: &[u8]| at(&map, Tick::ZERO, 10_000, t, bytes);
    let rows = captured_notes(
        &[
            ev(9_000, &[0xE2, 127, 127]),
            ev(9_999, &[0xA2, 58, 100]),
            e(0, &[0x92, 58, 91]),
            e(2, &[0x92, 58, 109]),
            e(2, &[0x82, 58, 64]),
            e(12, &[0x90, 59, 80]),
        ],
        &map,
        Tick::ZERO,
    )
    .unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(
        (rows[0].0.start.0, rows[0].0.length.0, rows[0].0.velocity),
        (0, 2, 91)
    );
    assert_eq!(
        (rows[1].0.start.0, rows[1].0.length.0, rows[1].0.velocity),
        (2, 1, 109)
    );
    assert_eq!(rows[0].1.as_ref().unwrap().pitch_bend_cents, 200.0);
    assert_eq!(rows[0].1.as_ref().unwrap().pressure, 0.0);
    assert_eq!(rows[1].1.as_ref().unwrap().release_velocity, 64);
    assert_eq!(rows[2].0.length.0, PPQ / 2);
    assert!(rows[2].1.is_none());
}

#[test]
fn explicit_default_release_is_not_no_expression() {
    let map = constant();
    assert_eq!(
        captured_notes(
            &[ev(0, &[0x90, 60, 64]), ev(2500, &[0x80, 60, 64]),],
            &map,
            Tick::ZERO
        )
        .unwrap()[0]
            .1,
        Some(NoteExpression::default())
    );
}

#[test]
fn rejects_unrepresentable_lane_without_truncating_the_last_step() {
    let map = constant();
    let fixture = |steps: usize| {
        let mut events = vec![ev(0, &[0x90, 69, 99])];
        for t in 1..=steps {
            events.push(ev(
                t as u64 * 25,
                &[0xB0, 74, if t % 2 == 1 { 127 } else { 0 }],
            ));
        }
        events.push(ev((steps + 1) as u64 * 25, &[0x80, 69, 0]));
        events
    };
    assert!(
        captured_notes(&fixture(MAX_EXPR_BREAKPOINTS), &map, Tick::ZERO).is_err(),
        "257 final points must reject the whole capture, not truncate"
    );
    let rows = captured_notes(&fixture(MAX_EXPR_BREAKPOINTS - 1), &map, Tick::ZERO).unwrap();
    let expr = rows[0].1.as_ref().unwrap();
    assert_eq!(expr.timbre_envelope.len(), MAX_EXPR_BREAKPOINTS);
    assert_eq!(
        expr.timbre_envelope[MAX_EXPR_BREAKPOINTS - 1],
        hold(255, 1.0)
    );
    expr.validate().unwrap();
}

#[test]
fn sub_tick_last_wins_can_cancel_redundant_points() {
    let map = constant();
    let mut events = vec![ev(0, &[0x90, 69, 100])];
    for t in 1..=340 {
        events.push(ev(t * 25 - 4, &[0xB0, 74, 127]));
        events.push(ev(t * 25 + 3, &[0xB0, 74, 0]));
    }
    events.push(ev(400 * 25, &[0xB0, 74, 127]));
    events.push(ev(600 * 25, &[0x80, 69, 0]));
    let rows = captured_notes(&events, &map, Tick::ZERO).unwrap();
    assert_eq!(
        rows[0].1.as_ref().unwrap().timbre_envelope,
        vec![hold(0, 0.0), hold(400, 1.0)]
    );
}

#[test]
fn held_fallback_reaches_real_late_controller_and_keeps_one_tick_to_hear_it() {
    let map = constant();
    let rows = captured_notes(
        &[
            ev(0, &[0x90, 69, 100]),
            ev(25 * 600, &[0xE0, 127, 127]),
            ev(u64::MAX, &[0x81, 30, 0]),
        ],
        &map,
        Tick::ZERO,
    )
    .unwrap();
    assert_eq!(rows[0].0.length, Tick(601));
    assert_eq!(
        rows[0].1.as_ref().unwrap().pitch_envelope,
        vec![hold(0, 0.0), hold(600, 200.0)]
    );
}

#[test]
fn enforces_timeline_and_input_buffer_limits_without_saturating() {
    use purloom_core::MAX_TIME;
    use purloom_engine::DEFAULT_MIDI_CAPTURE_CAPACITY;
    let map = constant();
    let on = ev(0, &[0x90, 69, 100]);
    let start = Tick(MAX_TIME - 1);
    let rows = captured_notes(&[on, ev(1, &[0x80, 69, 0])], &map, start).unwrap();
    assert_eq!(rows[0].0.length, Tick(1));
    assert!(captured_notes(&[on, ev(26, &[0x80, 69, 0])], &map, start).is_err());
    assert!(captured_notes(&[on, ev(u64::MAX, &[0x90, 40, 100])], &map, Tick::ZERO).is_err());
    assert!(captured_notes(
        &vec![on; DEFAULT_MIDI_CAPTURE_CAPACITY + 1],
        &map,
        Tick::ZERO
    )
    .is_err());
    assert!(captured_notes(
        &[ev(0, &[0x82, 33, 1]), ev(u64::MAX, &[0xE0, 0, 0])],
        &map,
        Tick::ZERO
    )
    .unwrap()
    .is_empty());
}

mod pedal {
    use purloom_core::{ExprBreakpoint, RateMap, SegmentCurve, TempoMap, Tick};
    use purloom_engine::{
        parse_midi, CapturedMidiEvent, Engine, EngineConfig, Instrument, LiveConfig, LiveEvent,
        MidiEvent, RenderPlan,
    };

    use super::captured_notes;

    fn clock() -> RateMap {
        TempoMap::default().at_rate(48_000).unwrap()
    }

    fn ev(t: u64, bytes: &[u8]) -> CapturedMidiEvent {
        CapturedMidiEvent {
            sample_pos: t * 25,
            tick_hint: -333,
            msg: parse_midi(bytes),
        }
    }

    fn step(t: i64, value: f32) -> ExprBreakpoint {
        ExprBreakpoint {
            offset_ticks: Tick(t),
            value,
            curve: SegmentCurve::Hold,
        }
    }

    #[test]
    fn sustain_holds_a_released_key_keeps_release_and_bends_while_audible() {
        let rows = captured_notes(
            &[
                ev(0, &[0xB2, 64, 64]),
                ev(1, &[0x92, 69, 100]),
                ev(81, &[0x82, 69, 45]),
                ev(201, &[0xE2, 127, 127]),
                ev(221, &[0xA2, 69, 90]),
                ev(241, &[0xB2, 74, 99]),
                ev(301, &[0xB2, 64, 63]),
            ],
            &clock(),
            Tick(710),
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0.length, Tick(300));
        let expr = rows[0].1.as_ref().unwrap();
        assert_eq!(expr.release_velocity, 45);
        assert_eq!(expr.pitch_envelope, vec![step(0, 0.0), step(200, 200.0)]);
        assert_eq!(
            expr.pressure_envelope,
            vec![step(0, 0.0), step(220, 90.0 / 127.0)]
        );
        assert_eq!(
            expr.timbre_envelope,
            vec![step(0, 0.0), step(240, 99.0 / 127.0)]
        );
    }

    #[test]
    fn sustained_same_key_retriggers_without_cross_channel_release_or_expression() {
        let rows = captured_notes(
            &[
                ev(0, &[0xB0, 64, 127]),
                ev(0, &[0x90, 69, 90]),
                ev(0, &[0x91, 69, 70]),
                ev(40, &[0x80, 69, 71]),
                ev(45, &[0x80, 69, 119]),
                ev(50, &[0x81, 69, 19]),
                ev(100, &[0x90, 69, 100]),
                ev(160, &[0x80, 69, 79]),
                ev(170, &[0xB1, 64, 0]),
                ev(200, &[0xD0, 101]),
                ev(250, &[0xB0, 64, 0]),
            ],
            &clock(),
            Tick::ZERO,
        )
        .unwrap();
        let spans: Vec<_> = rows
            .iter()
            .map(|(note, expr)| {
                (
                    note.start.0,
                    note.length.0,
                    note.velocity,
                    expr.as_ref().unwrap().release_velocity,
                )
            })
            .collect();
        assert_eq!(
            spans,
            vec![(0, 100, 90, 71), (0, 50, 70, 19), (100, 150, 100, 79)]
        );
        for (_, expr) in &rows[..2] {
            assert!(expr.as_ref().unwrap().pressure_envelope.is_empty());
        }
        assert_eq!(
            rows[2].1.as_ref().unwrap().pressure_envelope,
            vec![step(0, 0.0), step(100, 101.0 / 127.0)]
        );
    }

    #[test]
    fn all_notes_off_clears_its_channel_and_panic_ends_remaining_gates() {
        let rows = captured_notes(
            &[
                ev(0, &[0xB0, 64, 127]),
                ev(0, &[0xB1, 64, 127]),
                ev(0, &[0x90, 60, 100]),
                ev(0, &[0x91, 69, 90]),
                ev(20, &[0x90, 65, 90]),
                ev(40, &[0x80, 60, 37]),
                ev(90, &[0xB0, 123, 0]),
                ev(100, &[0x80, 65, 99]),
                ev(120, &[0x90, 63, 100]),
                ev(150, &[0x81, 69, 58]),
                ev(170, &[0x80, 63, 5]),
                ev(250, &[0xB3, 120, 0]),
                ev(260, &[0x91, 70, 100]),
                ev(270, &[0x81, 70, 7]),
            ],
            &clock(),
            Tick::ZERO,
        )
        .unwrap();
        let spans: Vec<_> = rows
            .iter()
            .map(|(n, e)| {
                (
                    n.key,
                    n.start.0,
                    n.length.0,
                    e.as_ref().map_or(0, |e| e.release_velocity),
                )
            })
            .collect();
        assert_eq!(
            spans,
            vec![
                (60, 0, 90, 37),
                (69, 0, 250, 58),
                (65, 20, 70, 0),
                (63, 120, 50, 5),
                (70, 260, 10, 7),
            ]
        );
    }

    fn live_voices(events: &[(usize, LiveEvent)], frames: usize) -> Vec<f32> {
        let config = EngineConfig {
            voices: 8,
            live: LiveConfig {
                instrument: Instrument::Pad,
                ..LiveConfig::default()
            },
            ..EngineConfig::new(48_000)
        };
        let (_engine, mut processor) = Engine::new(config, RenderPlan::empty()).unwrap();
        let mut samples = vec![0.0_f32; frames * 2];
        processor.process_with(&mut samples, events);
        samples
    }

    fn as_live(events: &[CapturedMidiEvent]) -> Vec<(usize, LiveEvent)> {
        events
            .iter()
            .filter_map(|e| {
                let (status, data) = e.msg.raw_bytes()?;
                Some((
                    e.sample_pos as usize,
                    (MidiEvent {
                        time_ns: 0,
                        status,
                        data,
                    })
                    .live()?,
                ))
            })
            .collect()
    }

    #[test]
    fn projected_pedal_gates_match_live_fallback_pcm() {
        let raw = [
            ev(0, &[0xB0, 64, 127]),
            ev(0, &[0x90, 69, 110]),
            ev(100, &[0x80, 69, 75]),
            ev(200, &[0x90, 69, 85]),
            ev(300, &[0x80, 69, 91]),
            ev(400, &[0xB0, 64, 0]),
        ];
        let rows = captured_notes(&raw, &clock(), Tick::ZERO).unwrap();
        let mut gates = Vec::new();
        for (n, _) in rows {
            gates.push((
                n.start.0 as usize * 25,
                LiveEvent::NoteOn {
                    channel: 0,
                    pitch: n.key,
                    velocity: n.velocity,
                },
            ));
            gates.push((
                (n.start.0 + n.length.0) as usize * 25,
                LiveEvent::NoteOff {
                    channel: 0,
                    pitch: n.key,
                },
            ));
        }
        gates.sort_by_key(|(frame, _)| *frame);
        let played = live_voices(&as_live(&raw), 12_000);
        assert!(played[10000..].iter().any(|s| s.abs() > 0.05));
        let rows_pcm = live_voices(&gates, 12_000);
        let different = played
            .iter()
            .zip(rows_pcm)
            .position(|(a, b)| a.to_bits() != b.to_bits());
        assert_eq!(different.map(|i| i / 2), None, "first unequal stereo frame");
    }

    #[test]
    fn panic_pcm_is_not_representable_by_note_gates_alone() {
        let on = ev(0, &[0x90, 69, 110]);
        let real = live_voices(&as_live(&[on, ev(400, &[0xB3, 120, 0])]), 12_000);
        let gate_only = live_voices(&as_live(&[on, ev(400, &[0x80, 69, 0])]), 12_000);
        assert!(real[19000..20000].iter().any(|s| s.abs() > 0.05));
        assert!(real[20000..].iter().all(|&s| s == 0.0));
        assert!(gate_only[20000..].iter().any(|s| s.abs() > 0.05));
    }
}
