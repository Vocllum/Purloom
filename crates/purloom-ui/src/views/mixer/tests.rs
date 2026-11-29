use purloom_gfx::{Color, Command, Point, Rect};

use super::*;
use crate::theme::{
    Theme, ThemePreset, TRACK_DRUMS, TRACK_GREEN, TRACK_GUITAR, TRACK_INSTRUMENTS, TRACK_MASTER,
    TRACK_TEAL, TRACK_TEXTURE, TRACK_VOCAL,
};
use crate::ui::TelemetrySlotKind;
use crate::views::ControlPhase;
use crate::{Event, Modifiers, TextSystem, Ui};

const EPS: f32 = 1.0e-4;

fn pointer_move(at: Point) -> Event {
    Event::PointerMoved(at)
}

fn pointer_down(at: Point, modifiers: Modifiers) -> Event {
    Event::PointerPressed { at, modifiers }
}

fn pointer_up(at: Point, _modifiers: Modifiers) -> Event {
    Event::PointerReleased { at }
}

fn click_at(
    ui: &mut Ui,
    area: Rect,
    view: &MixerConsoleView,
    state: &mut MixerConsoleState,
    at: Point,
    modifiers: Modifiers,
    time: &mut f64,
) -> Vec<MixerConsoleAction> {
    let mut out = Vec::new();
    for event in [
        pointer_move(at),
        pointer_down(at, modifiers),
        pointer_up(at, modifiers),
    ] {
        *time += 0.016;
        ui.begin_frame(area.width as u32, area.height as u32, *time, &[event]);
        out.extend(ui.mixer_console_page(area, view, state));
        let _ = ui.end_frame();
    }
    out
}

fn sample_channel(id: u64, kind: StripKind, name: &str, color: Color) -> ChannelStripView {
    ChannelStripView::new(MixerTrackKey::new(id), kind, name, color)
}

fn rects_overlap(a: Rect, b: Rect) -> bool {
    a.width > 0.0
        && a.height > 0.0
        && b.width > 0.0
        && b.height > 0.0
        && a.x < b.right() - 0.5
        && b.x < a.right() - 0.5
        && a.y < b.bottom() - 0.5
        && b.y < a.bottom() - 0.5
}

#[test]
fn segmented_db_taper_hits_exact_commercial_breakpoints_and_roundtrips() {
    let expected = [
        (-60.0_f32, 0.00_f32),
        (-24.0, 0.25),
        (-6.0, 0.60),
        (0.0, 0.78),
        (6.0, 1.00),
    ];
    for (db, unit) in expected {
        let mapped = segmented_db_to_unit(db);
        assert!(
            (mapped - unit).abs() < EPS,
            "db {db} -> {mapped}, expected {unit}"
        );
        let back = segmented_unit_to_db(unit);
        assert!(
            (back - db).abs() < EPS,
            "unit {unit} -> {back} dB, expected {db} dB"
        );
    }

    // Dense interior roundtrip across all 4 segments
    for step in 0..=120 {
        let db = -60.0 + step as f32 * 0.55;
        let u = segmented_db_to_unit(db);
        let back = segmented_unit_to_db(u);
        assert!(
            (back - db).abs() < 1.0e-3,
            "roundtrip failed at {db} dB -> {u} -> {back} dB"
        );
    }
}

#[test]
fn segmented_gain_roundtrip_and_unity_exactness() {
    // 0 dB unity maps cleanly to FADER_UNITY_UNIT (0.78) and back to exact 1.0
    assert!((segmented_gain_to_unit(1.0) - FADER_UNITY_UNIT).abs() < EPS);
    assert_eq!(segmented_unit_to_gain(FADER_UNITY_UNIT), 1.0);

    // Bottom stop is true silence (0.0) and NaN/negatives sanitize safely
    assert_eq!(segmented_unit_to_gain(0.0), 0.0);
    assert_eq!(segmented_unit_to_gain(-0.5), 0.0);
    assert_eq!(segmented_unit_to_gain(f32::NAN), 0.0);
    assert_eq!(segmented_gain_to_unit(0.0), 0.0);
    assert_eq!(segmented_gain_to_unit(-2.0), 0.0);
    assert_eq!(segmented_gain_to_unit(f32::NAN), 0.0);
    assert_eq!(segmented_db_to_unit(f32::NEG_INFINITY), 0.0);
    assert_eq!(segmented_db_to_unit(f32::INFINITY), 1.0);

    for gain in [0.005_f32, 0.05, 0.25, 0.5, 0.707, 1.0, 1.414, 1.99] {
        let u = segmented_gain_to_unit(gain);
        let back = segmented_unit_to_gain(u);
        assert!(
            (back - gain).abs() < 1.0e-3,
            "gain {gain} -> unit {u} -> {back}"
        );
    }

    // Legacy cube-root taper remains 100% intact
    assert!((fader_gain(fader_unit(1.0)) - 1.0).abs() < EPS);
    assert!((fader_gain(fader_unit(2.5)) - 2.5).abs() < EPS);
}

#[test]
fn dual_strip_density_solves_15_channel_overflow_across_1440_and_2560() {
    assert_eq!(StripDensity::Normal.strip_width(), 100.0);
    assert_eq!(StripDensity::Normal.master_width(), 124.0);
    assert_eq!(StripDensity::Compact.strip_width(), 72.0);
    assert_eq!(StripDensity::Compact.master_width(), 96.0);

    // 15 channels + Master fits inside 2560px in Normal AND inside 1440px in Compact!
    let normal_15 = StripDensity::Normal.total_required_width(15, false, false);
    let compact_15 = StripDensity::Compact.total_required_width(15, false, false);
    assert!(normal_15 <= 2560.0, "Normal 15ch width {normal_15} > 2560");
    assert!(
        compact_15 <= 1440.0,
        "Compact 15ch width {compact_15} > 1440"
    );
    assert_eq!(
        StripDensity::auto_for_viewport(2560.0, 15, false, false),
        StripDensity::Normal
    );
    assert_eq!(
        StripDensity::auto_for_viewport(1440.0, 15, false, false),
        StripDensity::Compact
    );

    // Concrete console_layout check at 1440px in Compact with 15 strips: zero overflow!
    let strips: Vec<ChannelStripView> = (1..=15)
        .map(|i| sample_channel(i, StripKind::Audio, &format!("Track {i}"), TRACK_DRUMS))
        .collect();
    let master = MasterStripView::default();
    let view = MixerConsoleView::new(&strips, &master);

    let compact_layout = console_layout(
        Rect::new(0.0, 0.0, 1440.0, 720.0),
        &view,
        StripDensity::Compact,
        0.0,
    );
    assert_eq!(compact_layout.visible_strips.len(), 15);
    assert_eq!(compact_layout.visible_strips[0].rect.width, 72.0);
    assert_eq!(compact_layout.master_rect.width, 96.0);
    assert!(
        compact_layout.content_width <= compact_layout.strips_viewport.width,
        "Compact 15 strips ({}) must fit without scrolling in viewport ({})",
        compact_layout.content_width,
        compact_layout.strips_viewport.width
    );

    let normal_layout = console_layout(
        Rect::new(0.0, 0.0, 2560.0, 900.0),
        &view,
        StripDensity::Normal,
        0.0,
    );
    assert_eq!(normal_layout.visible_strips[0].rect.width, 100.0);
    assert_eq!(normal_layout.master_rect.width, 124.0);
    assert!(normal_layout.content_width <= normal_layout.strips_viewport.width);
}

#[test]
fn toolbar_density_and_section_toggles_emit_actions_and_update_state() {
    let strips = [sample_channel(1, StripKind::Audio, "Lead", TRACK_VOCAL)];
    let master = MasterStripView::default();
    let view = MixerConsoleView::new(&strips, &master);
    let area = Rect::new(0.0, 0.0, 1280.0, 720.0);
    let mut ui = Ui::new(TextSystem::bundled());
    let mut state = MixerConsoleState::default();
    let mut time = 0.0;

    // Seed hit regions on initial frame
    ui.begin_frame(1280, 720, time, &[]);
    let _ = ui.mixer_console_page(area, &view, &mut state);
    let _ = ui.end_frame();

    let layout = console_layout(area, &view, StripDensity::Normal, 0.0);
    let compact_btn = Point::new(
        layout.density_toggle.x + layout.density_toggle.width * 0.75,
        layout.density_toggle.center().y,
    );
    let actions = click_at(
        &mut ui,
        area,
        &view,
        &mut state,
        compact_btn,
        Modifiers::default(),
        &mut time,
    );
    assert!(
        actions.contains(&MixerConsoleAction::SetDensity(StripDensity::Compact)),
        "{actions:?}"
    );
    assert_eq!(state.density(), StripDensity::Compact);

    // Toggle Inserts section off
    let ins_btn = layout.section_toggles[0].1.center();
    let actions = click_at(
        &mut ui,
        area,
        &view,
        &mut state,
        ins_btn,
        Modifiers::default(),
        &mut time,
    );
    assert!(
        actions.contains(&MixerConsoleAction::ToggleSection(MixerSection::Inserts)),
        "{actions:?}"
    );
    assert!(!state.sections.inserts);
}

#[test]
fn group_folding_hides_direct_and_nested_children_and_emits_brackets_when_expanded() {
    let drums_key = MixerTrackKey::new(10);
    let sub_key = MixerTrackKey::new(11);
    let kick_key = MixerTrackKey::new(12);
    let snare_key = MixerTrackKey::new(13);
    let bass_key = MixerTrackKey::new(20);
    let rev_key = MixerTrackKey::new(30);

    let make_strips = |drums_folded: bool| {
        vec![
            sample_channel(drums_key.0, StripKind::Group, "Drums", TRACK_DRUMS)
                .folded(drums_folded, 3),
            sample_channel(sub_key.0, StripKind::Group, "Kit Bus", TRACK_TEAL).in_group(
                drums_key,
                1,
                TRACK_DRUMS,
            ),
            sample_channel(kick_key.0, StripKind::Audio, "Kick", TRACK_DRUMS).in_group(
                sub_key,
                2,
                TRACK_DRUMS,
            ),
            sample_channel(snare_key.0, StripKind::Audio, "Snare", TRACK_DRUMS).in_group(
                drums_key,
                1,
                TRACK_DRUMS,
            ),
            sample_channel(bass_key.0, StripKind::Instrument, "Bass", TRACK_INSTRUMENTS),
            sample_channel(rev_key.0, StripKind::Return, "Hall Verb", TRACK_TEXTURE),
        ]
    };

    let master = MasterStripView::default();
    let cue = CueStripView::default();
    let area = Rect::new(0.0, 0.0, 1280.0, 720.0);

    // Expanded: all 5 regular + 1 return visible, 2 group brackets emitted, returns separator present, Cue & Master pinned right
    let expanded_strips = make_strips(false);
    let view_exp = MixerConsoleView::new(&expanded_strips, &master).with_cue(&cue);
    let layout_exp = console_layout(area, &view_exp, StripDensity::Normal, 0.0);
    assert_eq!(layout_exp.visible_strips.len(), 6);
    assert!(layout_exp.returns_separator.is_some());
    assert!(layout_exp.visible_strips[5].is_return_section);
    assert_eq!(layout_exp.group_brackets.len(), 2);
    let drums_bracket = layout_exp
        .group_brackets
        .iter()
        .find(|b| b.group == drums_key)
        .expect("Drums bracket");
    assert_eq!(drums_bracket.rect.x, layout_exp.visible_strips[0].rect.x);
    assert_eq!(
        drums_bracket.rect.right(),
        layout_exp.visible_strips[3].rect.right()
    );

    // Master & Cue stay pinned right even when scrolled horizontally!
    let scrolled = console_layout(area, &view_exp, StripDensity::Normal, 220.0);
    assert_eq!(scrolled.master_rect, layout_exp.master_rect);
    assert_eq!(scrolled.cue_rect, layout_exp.cue_rect);
    assert!(
        scrolled.cue_rect.unwrap().right() <= scrolled.master_rect.x,
        "Cue strip must sit left of Master"
    );
    assert!(
        scrolled.master_rect.right() <= area.right(),
        "Master pinned inside right edge"
    );

    // Folded: Kit Bus, Kick (depth 2!), and Snare all disappear; only Drums, Bass, Hall Verb remain
    let folded_strips = make_strips(true);
    let view_fold = MixerConsoleView::new(&folded_strips, &master);
    let layout_fold = console_layout(area, &view_fold, StripDensity::Normal, 0.0);
    let visible_keys: Vec<MixerTrackKey> =
        layout_fold.visible_strips.iter().map(|s| s.key).collect();
    assert_eq!(visible_keys, vec![drums_key, bass_key, rev_key]);
    assert!(layout_fold.group_brackets.is_empty());

    // Clicking the group fold chevron emits ToggleGroupFold(drums_key)
    let mut ui = Ui::new(TextSystem::bundled());
    let mut state = MixerConsoleState::default();
    let mut time = 0.0;
    ui.begin_frame(1280, 720, time, &[]);
    let _ = ui.mixer_console_page(area, &view_exp, &mut state);
    let _ = ui.end_frame();

    let group_layout = channel_strip_layout(
        layout_exp.visible_strips[0].rect,
        &expanded_strips[0],
        StripDensity::Normal,
        SectionVisibility::all(),
    );
    let fold_pt = group_layout
        .fold_toggle
        .expect("group fold toggle")
        .center();
    let actions = click_at(
        &mut ui,
        area,
        &view_exp,
        &mut state,
        fold_pt,
        Modifiers::default(),
        &mut time,
    );
    assert!(
        actions.contains(&MixerConsoleAction::ToggleGroupFold(drums_key)),
        "{actions:?}"
    );
}

#[test]
fn cyclic_group_parents_cannot_infinite_loop() {
    let a = MixerTrackKey::new(1);
    let b = MixerTrackKey::new(2);
    let strips = [
        sample_channel(a.0, StripKind::Group, "A", TRACK_DRUMS).in_group(b, 1, TRACK_TEAL),
        sample_channel(b.0, StripKind::Group, "B", TRACK_TEAL).in_group(a, 1, TRACK_DRUMS),
    ];
    let (regular, returns) = visible_console_strips(&strips, &[]);
    assert_eq!(regular.len(), 2);
    assert!(returns.is_empty());
}

#[test]
fn inserts_bypass_strikethrough_and_hit_testing_work() {
    let track = MixerTrackKey::new(100);
    let eq_key = MixerDeviceKey::new(501);
    let comp_key = MixerDeviceKey::new(502);
    let strip = sample_channel(track.0, StripKind::Audio, "Vocal", TRACK_VOCAL).with_inserts(vec![
        InsertSlotView::new(eq_key, "Channel EQ")
            .with_latency(PdcLatency::from_samples(64, 48_000)),
        InsertSlotView::new(comp_key, "Opto Comp").bypassed(true),
    ]);
    let strips = [strip];
    let master = MasterStripView::default();
    let view = MixerConsoleView::new(&strips, &master);
    let area = Rect::new(0.0, 0.0, 1280.0, 760.0);

    let mut ui = Ui::new(TextSystem::bundled());
    let mut state = MixerConsoleState::default();
    let mut time = 0.0;

    ui.begin_frame(1280, 760, time, &[]);
    let _ = ui.mixer_console_page(area, &view, &mut state);
    let scene = ui.end_frame();

    let console = console_layout(area, &view, StripDensity::Normal, 0.0);
    let sl = channel_strip_layout(
        console.visible_strips[0].rect,
        &strips[0],
        StripDensity::Normal,
        SectionVisibility::all(),
    );
    assert_eq!(sl.insert_slots.len(), 2);

    // Verify bypassed slot 1 draws a horizontal strikethrough Command::Line inside its label rect
    let bypassed_label = sl.insert_slots[1].label;
    let has_strikethrough = scene.commands().iter().any(|cmd| match cmd {
        Command::Line { from, to, .. } => {
            (from.y - to.y).abs() < 0.5
                && from.y >= bypassed_label.y
                && from.y <= bypassed_label.bottom()
                && from.x >= bypassed_label.x
                && to.x <= bypassed_label.right()
                && (to.x - from.x) > 4.0
        }
        _ => false,
    });
    assert!(
        has_strikethrough,
        "Bypassed insert must render horizontal strikethrough line"
    );

    // Plain click on slot 0 label opens insert
    let open_actions = click_at(
        &mut ui,
        area,
        &view,
        &mut state,
        sl.insert_slots[0].label.center(),
        Modifiers::default(),
        &mut time,
    );
    assert!(
        open_actions.contains(&MixerConsoleAction::OpenInsert {
            track,
            device: eq_key,
        }),
        "{open_actions:?}"
    );

    // Click on slot 0 bypass dot toggles bypass
    let bypass_actions = click_at(
        &mut ui,
        area,
        &view,
        &mut state,
        sl.insert_slots[0].bypass.center(),
        Modifiers::default(),
        &mut time,
    );
    assert!(
        bypass_actions.contains(&MixerConsoleAction::ToggleInsertBypass {
            track,
            device: eq_key,
        }),
        "{bypass_actions:?}"
    );

    // Alt+Click on slot 1 label toggles bypass too
    let alt_mods = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    let alt_actions = click_at(
        &mut ui,
        area,
        &view,
        &mut state,
        sl.insert_slots[1].label.center(),
        alt_mods,
        &mut time,
    );
    assert!(
        alt_actions.contains(&MixerConsoleAction::ToggleInsertBypass {
            track,
            device: comp_key,
        }),
        "{alt_actions:?}"
    );

    // Clicking '+' add insert emits AddInsert
    let add_pt = sl.add_insert.expect("add insert button").center();
    let add_actions = click_at(
        &mut ui,
        area,
        &view,
        &mut state,
        add_pt,
        Modifiers::default(),
        &mut time,
    );
    assert!(
        add_actions.contains(&MixerConsoleAction::AddInsert { track }),
        "{add_actions:?}"
    );
}

#[test]
fn dynamic_n_sends_support_arbitrary_send_counts_and_hit_testing() {
    let track = MixerTrackKey::new(200);
    // Test 0, 1, 4, and 8 sends — explicitly verifying NOT hardcoded to 2!
    for send_count in [0usize, 1, 4, 8] {
        let sends: Vec<SendSlotView> = (0..send_count)
            .map(|i| {
                SendSlotView::new(
                    MixerTrackKey::new(300 + i as u64),
                    format!("Bus {}", i + 1),
                    TRACK_TEXTURE,
                )
                .with_gain(0.5)
                .with_tap(if i % 2 == 0 {
                    SendTap::PreFader
                } else {
                    SendTap::PostFader
                })
            })
            .collect();
        let strip =
            sample_channel(track.0, StripKind::Audio, "Guitar", TRACK_GUITAR).with_sends(sends);
        let sl = channel_strip_layout(
            Rect::new(0.0, 0.0, 100.0, 760.0),
            &strip,
            StripDensity::Normal,
            SectionVisibility::all(),
        );
        if send_count <= 4 {
            assert_eq!(
                sl.send_rows.len(),
                send_count,
                "send_count={send_count} must match data dynamically"
            );
        } else {
            assert!(
                sl.send_rows.len() >= 4,
                "8 sends must show more than hardcoded 2 (got {})",
                sl.send_rows.len()
            );
        }
        assert!(sl.add_send.is_some());
    }

    // Interactive hit-testing on 4 dynamic sends
    let target_3 = MixerTrackKey::new(302);
    let sends = vec![
        SendSlotView::new(MixerTrackKey::new(300), "Room", TRACK_TEAL).with_gain(0.5),
        SendSlotView::new(MixerTrackKey::new(301), "Plate", TRACK_TEXTURE).with_gain(0.75),
        SendSlotView::new(target_3, "Delay", TRACK_GREEN)
            .with_gain(0.5)
            .with_tap(SendTap::PostFader),
        SendSlotView::new(MixerTrackKey::new(303), "Parallel", TRACK_GUITAR).with_gain(1.0),
    ];
    let strips =
        [sample_channel(track.0, StripKind::Audio, "Synth", TRACK_INSTRUMENTS).with_sends(sends)];
    let master = MasterStripView::default();
    let view = MixerConsoleView::new(&strips, &master);
    let area = Rect::new(0.0, 0.0, 1280.0, 820.0);

    let mut ui = Ui::new(TextSystem::bundled());
    let mut state = MixerConsoleState::default();
    let mut time = 0.0;
    ui.begin_frame(1280, 820, time, &[]);
    let _ = ui.mixer_console_page(area, &view, &mut state);
    let _ = ui.end_frame();

    let console = console_layout(area, &view, StripDensity::Normal, 0.0);
    let sl = channel_strip_layout(
        console.visible_strips[0].rect,
        &strips[0],
        StripDensity::Normal,
        SectionVisibility::all(),
    );
    assert_eq!(sl.send_rows.len(), 4);

    // 1) Pre/Post tap toggle on send #3 (index 2)
    let tap_actions = click_at(
        &mut ui,
        area,
        &view,
        &mut state,
        sl.send_rows[2].tap.center(),
        Modifiers::default(),
        &mut time,
    );
    assert!(
        tap_actions.contains(&MixerConsoleAction::ToggleSendTap {
            track,
            target: target_3,
        }),
        "{tap_actions:?}"
    );

    // 2) Enable toggle on send #3
    let en_actions = click_at(
        &mut ui,
        area,
        &view,
        &mut state,
        sl.send_rows[2].enable.center(),
        Modifiers::default(),
        &mut time,
    );
    assert!(
        en_actions.contains(&MixerConsoleAction::ToggleSendEnabled {
            track,
            target: target_3,
        }),
        "{en_actions:?}"
    );

    // 3) Drag send #3 level right -> emits Begin, Update, End with raised gain
    let start = sl.send_rows[2].level.center();
    let end = Point::new(start.x + 24.0, start.y);
    let mut drag_actions = Vec::new();
    for event in [
        pointer_move(start),
        pointer_down(start, Modifiers::default()),
        pointer_move(end),
        pointer_up(end, Modifiers::default()),
    ] {
        time += 0.016;
        ui.begin_frame(1280, 820, time, &[event]);
        drag_actions.extend(ui.mixer_console_page(area, &view, &mut state));
        let _ = ui.end_frame();
    }
    assert!(
        drag_actions.iter().any(|a| matches!(
            a,
            MixerConsoleAction::SetSendGain {
                track: t,
                target: tgt,
                phase: ControlPhase::Begin,
                ..
            } if *t == track && *tgt == target_3
        )),
        "{drag_actions:?}"
    );
    assert!(
        drag_actions.iter().any(|a| matches!(
            a,
            MixerConsoleAction::SetSendGain {
                track: t,
                target: tgt,
                gain,
                phase: ControlPhase::End,
            } if *t == track && *tgt == target_3 && *gain > 0.5
        )),
        "{drag_actions:?}"
    );

    // 4) Add Send '+' button
    let add_actions = click_at(
        &mut ui,
        area,
        &view,
        &mut state,
        sl.add_send.expect("add send").center(),
        Modifiers::default(),
        &mut time,
    );
    assert!(
        add_actions.contains(&MixerConsoleAction::AddSend { track }),
        "{add_actions:?}"
    );
}

#[test]
fn fader_double_click_resets_to_zero_db_and_master_fader_and_cue_respond() {
    let track = MixerTrackKey::new(77);
    let strips = [
        sample_channel(track.0, StripKind::Instrument, "Keys", TRACK_INSTRUMENTS)
            .with_mix(0.25, -0.4)
            .with_arm(true, false, Some("MIDI ready".to_owned())),
    ];
    let master = MasterStripView::default()
        .with_gain(0.5)
        .with_cue(0.5, false)
        .with_meter(
            MeterTelemetry::stereo([-8.0, -9.5], [-14.0, -15.0])
                .with_lufs(Some(-14.2), Some(-14.0)),
        );
    let view = MixerConsoleView::new(&strips, &master);
    let area = Rect::new(0.0, 0.0, 1280.0, 760.0);

    let mut ui = Ui::new(TextSystem::bundled());
    let mut state = MixerConsoleState::default();
    let mut time = 0.0;
    ui.begin_frame(1280, 760, time, &[]);
    let _ = ui.mixer_console_page(area, &view, &mut state);
    let _ = ui.end_frame();

    let console = console_layout(area, &view, StripDensity::Normal, 0.0);
    let sl = channel_strip_layout(
        console.visible_strips[0].rect,
        &strips[0],
        StripDensity::Normal,
        SectionVisibility::all(),
    );
    let ml = master_strip_layout(
        console.master_rect,
        &master,
        StripDensity::Normal,
        SectionVisibility::all(),
    );

    // Double-click channel fader -> resets to 0.0 dB (gain == 1.0)
    let fader_pt = sl.fader.center();
    let mut dbl_actions = Vec::new();
    for event in [
        pointer_move(fader_pt),
        pointer_down(fader_pt, Modifiers::default()),
        pointer_up(fader_pt, Modifiers::default()),
        pointer_down(fader_pt, Modifiers::default()),
        pointer_up(fader_pt, Modifiers::default()),
    ] {
        time += 0.05;
        ui.begin_frame(1280, 760, time, &[event]);
        dbl_actions.extend(ui.mixer_console_page(area, &view, &mut state));
        let _ = ui.end_frame();
    }
    assert!(
        dbl_actions.iter().any(|a| matches!(
            a,
            MixerConsoleAction::SetGain {
                track: t,
                gain,
                phase: ControlPhase::Instant,
            } if *t == track && (*gain - 1.0).abs() < EPS
        )),
        "Double-click fader must reset to 0 dB (1.0): {dbl_actions:?}"
    );

    // Drag Master fader up -> emits SetMasterGain with raised gain
    let mf_start = ml.fader.center();
    let mf_end = Point::new(mf_start.x, mf_start.y - 30.0);
    let mut master_actions = Vec::new();
    for event in [
        pointer_move(mf_start),
        pointer_down(mf_start, Modifiers::default()),
        pointer_move(mf_end),
        pointer_up(mf_end, Modifiers::default()),
    ] {
        time += 0.016;
        ui.begin_frame(1280, 760, time, &[event]);
        master_actions.extend(ui.mixer_console_page(area, &view, &mut state));
        let _ = ui.end_frame();
    }
    assert!(
        master_actions.iter().any(|a| matches!(
            a,
            MixerConsoleAction::SetMasterGain {
                gain,
                phase: ControlPhase::End,
            } if *gain > 0.5
        )),
        "Master strip must emit SetMasterGain: {master_actions:?}"
    );

    // Master Cue mute, Dim, Mono, Mute buttons
    let cue_mute = click_at(
        &mut ui,
        area,
        &view,
        &mut state,
        ml.cue_mute.center(),
        Modifiers::default(),
        &mut time,
    );
    assert!(
        cue_mute.contains(&MixerConsoleAction::ToggleCueMute),
        "{cue_mute:?}"
    );

    let dim_act = click_at(
        &mut ui,
        area,
        &view,
        &mut state,
        ml.dim.center(),
        Modifiers::default(),
        &mut time,
    );
    assert!(
        dim_act.contains(&MixerConsoleAction::ToggleMasterDim),
        "{dim_act:?}"
    );

    let mono_act = click_at(
        &mut ui,
        area,
        &view,
        &mut state,
        ml.mono.center(),
        Modifiers::default(),
        &mut time,
    );
    assert!(
        mono_act.contains(&MixerConsoleAction::ToggleMasterMono),
        "{mono_act:?}"
    );

    let mute_act = click_at(
        &mut ui,
        area,
        &view,
        &mut state,
        ml.mute.center(),
        Modifiers::default(),
        &mut time,
    );
    assert!(
        mute_act.contains(&MixerConsoleAction::ToggleMasterMute),
        "{mute_act:?}"
    );

    // Channel Monitor & Cue Listen footer controls
    let mon_act = click_at(
        &mut ui,
        area,
        &view,
        &mut state,
        sl.monitor.center(),
        Modifiers::default(),
        &mut time,
    );
    assert!(
        mon_act.contains(&MixerConsoleAction::CycleMonitor(track)),
        "{mon_act:?}"
    );

    let cue_l = click_at(
        &mut ui,
        area,
        &view,
        &mut state,
        sl.cue_listen.center(),
        Modifiers::default(),
        &mut time,
    );
    assert!(
        cue_l.contains(&MixerConsoleAction::ToggleCueListen(track)),
        "{cue_l:?}"
    );
}

#[test]
fn meters_never_fake_levels_when_telemetry_absent_and_register_overlay_slots() {
    let t_none = MixerTrackKey::new(1);
    let t_live = MixerTrackKey::new(2);
    let strips = [
        sample_channel(t_none.0, StripKind::Audio, "Idle", TRACK_DRUMS),
        sample_channel(t_live.0, StripKind::Audio, "Live", TRACK_GREEN).with_meter(
            MeterTelemetry::stereo([-6.0, -12.0], [-14.0, -20.0]).with_clipped([true, false]),
        ),
    ];
    let master = MasterStripView::default();
    let view = MixerConsoleView::new(&strips, &master);
    let area = Rect::new(0.0, 0.0, 1280.0, 720.0);

    // Run two consecutive frames with identical input and verify bit-identical commands (ZERO randomness!)
    let run_frame = |now: f64| {
        let mut ui = Ui::new(TextSystem::bundled());
        let mut state = MixerConsoleState::default();
        ui.begin_frame(1280, 720, now, &[]);
        let _ = ui.mixer_console_page(area, &view, &mut state);
        let slots = ui.telemetry_slots().to_vec();
        let cmds = ui.end_frame().commands().to_vec();
        (cmds, slots)
    };

    let (cmds_a, slots_a) = run_frame(1.0);
    let (cmds_b, _) = run_frame(2.5);
    assert_eq!(
        cmds_a, cmds_b,
        "Meter rendering must be 100% deterministic (no fake jitter)"
    );

    // Telemetry slots registered for Idle strip, Live strip, AND Master strip
    assert!(
        slots_a
            .iter()
            .any(|s| s.id.0 == t_none.0 && s.kind == TelemetrySlotKind::MeterVertical),
        "Idle strip meter slot missing"
    );
    assert!(
        slots_a
            .iter()
            .any(|s| s.id.0 == t_live.0 && s.kind == TelemetrySlotKind::MeterVertical),
        "Live strip meter slot missing"
    );
    assert!(
        slots_a.iter().any(
            |s| s.id.0 == MixerTrackKey::MASTER.0 && s.kind == TelemetrySlotKind::MeterVertical
        ),
        "Master meter slot missing"
    );

    // Idle strip meter rect contains ONLY Outline commands (zero filled Rects!)
    let console = console_layout(area, &view, StripDensity::Normal, 0.0);
    let idle_meter = channel_strip_layout(
        console.visible_strips[0].rect,
        &strips[0],
        StripDensity::Normal,
        SectionVisibility::all(),
    )
    .meter;
    let filled_inside_idle = cmds_a.iter().any(|cmd| match cmd {
        Command::Rect { rect, .. } => {
            rect.x >= idle_meter.x - 0.5
                && rect.right() <= idle_meter.right() + 0.5
                && rect.y >= idle_meter.y - 0.5
                && rect.bottom() <= idle_meter.bottom() + 0.5
        }
        _ => false,
    });
    assert!(
        !filled_inside_idle,
        "Strip with meter: None must NEVER fill meter bars"
    );
}

#[test]
fn pdc_badge_and_detail_formatting_cover_zero_samples_ms_and_constrained() {
    let zero = PdcLatency::default();
    assert!(zero.is_zero());
    assert_eq!(format_pdc_badge(&zero, false), None);
    assert_eq!(format_pdc_badge(&zero, true), None);

    // Tiny sample count (< 0.1 ms at 48 kHz: 3 samples = 0.0625 ms) -> samples unit
    let tiny = PdcLatency::from_samples(3, 48_000);
    assert_eq!(format_pdc_badge(&tiny, false).as_deref(), Some("3 smp"));
    assert_eq!(format_pdc_badge(&tiny, true).as_deref(), Some("3s"));

    // Mid latency (256 samples @ 48 kHz = 5.333 ms) -> 1 decimal ms
    let mid = PdcLatency::from_samples(192, 48_000)
        .with_pdc_align(64)
        .with_feedback_cut(0)
        .with_constrained(true)
        .with_worst_contributor("LinearPhaseEQ");
    assert_eq!(mid.total_samples(), 256);
    assert_eq!(format_pdc_badge(&mid, false).as_deref(), Some("5.3 ms"));
    assert_eq!(format_pdc_badge(&mid, true).as_deref(), Some("5.3m"));

    let detail = format_pdc_detail(&mid);
    assert!(detail.contains("5.3 ms"), "{detail}");
    assert!(detail.contains("256 smp"), "{detail}");
    assert!(detail.contains("Intrinsic 192 smp"), "{detail}");
    assert!(detail.contains("PDC Align 64 smp"), "{detail}");
    assert!(detail.contains("LinearPhaseEQ"), "{detail}");
    assert!(detail.contains("constrained"), "{detail}");

    // Large latency (>= 10 ms) -> rounded whole ms
    let large = PdcLatency::from_samples(1024, 48_000);
    assert_eq!(format_pdc_badge(&large, false).as_deref(), Some("21 ms"));
    assert_eq!(format_pdc_badge(&large, true).as_deref(), Some("21m"));
}

#[test]
fn strip_sections_never_overlap_across_densities_and_short_viewports() {
    let strip = sample_channel(1, StripKind::Group, "Drums", TRACK_DRUMS)
        .with_inserts(vec![
            InsertSlotView::new(MixerDeviceKey::new(1), "EQ"),
            InsertSlotView::new(MixerDeviceKey::new(2), "Comp"),
        ])
        .with_sends(vec![
            SendSlotView::new(MixerTrackKey::new(10), "Verb", TRACK_TEXTURE),
            SendSlotView::new(MixerTrackKey::new(11), "Delay", TRACK_TEAL),
            SendSlotView::new(MixerTrackKey::new(12), "Crush", TRACK_GUITAR),
        ])
        .with_latency(PdcLatency::from_samples(256, 48_000));

    for density in [StripDensity::Normal, StripDensity::Compact] {
        for height in [240.0_f32, 360.0, 560.0, 820.0] {
            let rect = Rect::new(0.0, 0.0, density.strip_width(), height);
            let sl = channel_strip_layout(rect, &strip, density, SectionVisibility::all());
            let major = [
                sl.color_bar,
                sl.header,
                sl.inserts_section,
                sl.sends_section,
                sl.pan_section,
                sl.fader_section,
                sl.footer,
            ];
            for i in 0..major.len() {
                for j in (i + 1)..major.len() {
                    assert!(
                        !rects_overlap(major[i], major[j]),
                        "{density:?} h={height}: section {i} ({:?}) overlaps {j} ({:?})",
                        major[i],
                        major[j]
                    );
                }
            }
            assert!(!rects_overlap(sl.fader, sl.meter));
            assert!(!rects_overlap(sl.mute, sl.solo));
            assert!(!rects_overlap(sl.arm, sl.monitor));
            assert!(!rects_overlap(sl.monitor, sl.cue_listen));
        }
    }
}

#[test]
fn all_mixer_labels_and_readouts_render_with_zero_missing_glyphs_across_themes() {
    let mut text = TextSystem::bundled();
    let samples = [
        format_gain_db_tabular(0.0),
        format_gain_db_tabular(1.0),
        format_gain_db_tabular(1.5),
        format_gain_db_short(0.25),
        format_db_readout(-12.4),
        format_lufs_readout(Some(-14.2)),
        format_lufs_readout(None),
        format_stereo_width(0.0),
        format_stereo_width(1.0),
        format_stereo_width(1.75),
        format_pdc_badge(&PdcLatency::from_samples(256, 48_000), false).unwrap(),
        format_pdc_badge(&PdcLatency::from_samples(3, 48_000), false).unwrap(),
        format_pdc_detail(&PdcLatency::from_samples(192, 48_000).with_pdc_align(64)),
    ];
    for s in &samples {
        let layout = text.layout(s, TEXT_11.mono().tabular(), None);
        assert_eq!(layout.missing_glyphs(), 0, "missing glyph in '{s}'");
    }

    let strips = [sample_channel(1, StripKind::Audio, "Lead", TRACK_VOCAL)];
    let master = MasterStripView::default().with_latency(PdcLatency::from_samples(128, 48_000));
    let view = MixerConsoleView::new(&strips, &master);
    let area = Rect::new(0.0, 0.0, 1280.0, 720.0);
    for preset in ThemePreset::ALL {
        let mut ui = Ui::new(TextSystem::bundled());
        ui.set_theme(Theme::from_preset(preset));
        ui.begin_frame(1280, 720, 0.0, &[]);
        let _ = ui.mixer_console_page(area, &view, &mut MixerConsoleState::default());
        let scene = ui.end_frame();
        assert!(!scene.commands().is_empty(), "empty scene for {preset:?}");
    }
}

#[test]
fn legacy_mix_strip_converts_cleanly_to_commercial_channel_strip() {
    let legacy = MixStrip {
        name: "Pad".to_owned(),
        color: TRACK_TEXTURE,
        selected: true,
        gain: 0.8,
        pan: 0.25,
        mute: false,
        solo: true,
        armed: true,
        can_arm: true,
        arm_note: Some("MIDI routed".to_owned()),
        devices: vec!["Synth".to_owned(), "Chorus".to_owned()],
        level_db: Some([-10.0, -11.5]),
    };
    let converted = legacy.to_channel_strip(MixerTrackKey::new(42));
    assert_eq!(converted.key, MixerTrackKey::new(42));
    assert_eq!(converted.kind, StripKind::Instrument);
    assert_eq!(converted.inserts.len(), 2);
    assert_eq!(converted.inserts[0].name, "Synth");
    assert_eq!(converted.meter.unwrap().peak_db, [-10.0, -11.5]);
    assert!(converted.selected && converted.solo && converted.armed);
}

#[test]
fn standalone_cue_strip_peak_hold_decay_and_clip_clear_work() {
    let track = MixerTrackKey::new(88);
    let strips = [
        sample_channel(track.0, StripKind::Audio, "Drum Bus", TRACK_DRUMS)
            .with_meter(MeterTelemetry::peak([1.2, -3.0])),
    ];
    let cue = CueStripView::default()
        .with_gain(0.5)
        .with_meter(MeterTelemetry::peak([-10.0, -11.0]));
    let master = MasterStripView::default();
    assert_eq!(master.color, TRACK_MASTER);
    let view = MixerConsoleView::new(&strips, &master).with_cue(&cue);
    let area = Rect::new(0.0, 0.0, 1280.0, 760.0);

    let mut ui = Ui::new(TextSystem::bundled());
    let mut state = MixerConsoleState::default();
    let mut time = 0.0;
    ui.begin_frame(1280, 760, time, &[]);
    let _ = ui.mixer_console_page(area, &view, &mut state);
    let _ = ui.end_frame();

    // Deterministic peak-hold decays smoothly after PEAK_HOLD_SECONDS (never random)
    let quieter = MeterTelemetry::peak([-24.0, -24.0]);
    let held_during = state.resolve_peak_hold(track, &quieter, 0.5);
    assert!(
        (held_during[0] - 1.2).abs() < 1.0e-3,
        "Peak must hold during hold window: {held_during:?}"
    );
    let held_after = state.resolve_peak_hold(track, &quieter, 2.5);
    assert!(
        held_after[0] < 1.2 && held_after[0] >= -24.0,
        "Peak must decay deterministically after hold window: {held_after:?}"
    );

    // Clicking strip clip LED emits ClearClip
    let console = console_layout(area, &view, StripDensity::Normal, 0.0);
    let sl = channel_strip_layout(
        console.visible_strips[0].rect,
        &strips[0],
        StripDensity::Normal,
        SectionVisibility::all(),
    );
    let clip_actions = click_at(
        &mut ui,
        area,
        &view,
        &mut state,
        sl.clip_led.center(),
        Modifiers::default(),
        &mut time,
    );
    assert!(
        clip_actions.contains(&MixerConsoleAction::ClearClip(track)),
        "{clip_actions:?}"
    );

    // Clicking standalone Cue strip mute emits ToggleCueMute
    let cl = cue_strip_layout(
        console.cue_rect.expect("cue strip rect"),
        StripDensity::Normal,
    );
    let cue_actions = click_at(
        &mut ui,
        area,
        &view,
        &mut state,
        cl.mute.center(),
        Modifiers::default(),
        &mut time,
    );
    assert!(
        cue_actions.contains(&MixerConsoleAction::ToggleCueMute),
        "{cue_actions:?}"
    );
}
