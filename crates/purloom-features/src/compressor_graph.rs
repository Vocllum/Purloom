use super::{device_viewport_rect, has_real_range, DeviceKindVm, DeviceVm};
use purloom_gfx::{
    Color, Command, HighFreqOverlay, LineCapStyle, LineJoinStyle, PathData, Point, Rect,
    StrokeStyle,
};
use purloom_ui_core::{radius, type_scale, Palette, TextAlign};
use purloom_widgets::{draw_well_crafted, PaintCtx};
use std::sync::Arc;

/// Shared well, transfer-curve plot, and vertical GR meter rectangles for `DeviceKindVm::Compressor`.
fn compressor_well_rects(card_r: Rect) -> Option<(Rect, Rect, Rect)> {
    let well_r = device_viewport_rect(card_r, &DeviceKindVm::Compressor)?;
    if well_r.width < 32.0 || well_r.height < 12.0 {
        return None;
    }
    let gr_w = (well_r.width * 0.14).clamp(6.0, 11.0);
    let gap = 5.0;
    let plot_w = (well_r.width - 8.0 - gr_w - gap).max(8.0);
    let plot_r = Rect::new(well_r.x + 4.0, well_r.y + 3.0, plot_w, well_r.height - 6.0);
    let gr_r = Rect::new(
        plot_r.right() + gap,
        well_r.y + 3.0,
        gr_w,
        well_r.height - 6.0,
    );
    Some((well_r, plot_r, gr_r))
}

fn compressor_transfer_out_db(in_db: f32, threshold_db: f32, ratio: f32, knee_db: f32) -> f32 {
    let slope = 1.0 - (1.0 / ratio.max(1.0));
    let half_knee = (knee_db.max(0.0)) * 0.5;
    let delta = in_db - threshold_db;
    if ratio <= 1. || delta <= -half_knee {
        in_db
    } else if delta >= half_knee {
        threshold_db + delta / ratio.max(1.0)
    } else {
        let t = delta + half_knee;
        in_db - slope * (t * t) / (2.0 * knee_db)
    }
}

#[derive(Debug, Clone, Copy)]
struct CompressorCurve {
    threshold: f32,
    ratio: f32,
    knee: f32,
    makeup: f32,
    mix: f32,
}

impl CompressorCurve {
    fn for_device(dev: &DeviceVm) -> Self {
        let param = |key: &str, lo: f32, hi: f32, default: f32| {
            let Some(p) = dev
                .params
                .iter()
                .find(|p| p.key.rsplit('.').next() == Some(key) && p.value.is_finite())
            else {
                return default;
            };
            let (low, high) = if has_real_range(p) && p.min >= lo && p.max <= hi {
                (p.min, p.max)
            } else {
                (lo, hi)
            };
            let t = p.value.clamp(0., 1.);
            if key == "ratio" {
                low * (high / low).powf(t)
            } else {
                low + (high - low) * t
            }
        };
        Self {
            threshold: param("threshold_db", -60., 0., -18.),
            ratio: param("ratio", 1., 20., 4.),
            knee: param("knee_db", 0., 24., 6.),
            makeup: param("makeup_db", -12., 24., 0.),
            mix: param("mix", 0., 1., 1.),
        }
    }

    fn output(self, db: f32) -> f32 {
        let wet =
            compressor_transfer_out_db(db, self.threshold, self.ratio, self.knee) + self.makeup;
        if self.mix <= 0. {
            return db;
        }
        if self.mix >= 1. {
            return wet;
        }
        db + 20. * (1. - self.mix + self.mix * 10f32.powf((wet - db) / 20.)).log10()
    }

    fn point(self, r: Rect, db: f32) -> Point {
        Point::new(
            r.x + (db + 60.) / 60. * r.width,
            Self::y(r, self.output(db)),
        )
    }

    fn y(r: Rect, db: f32) -> f32 {
        r.y + r.height * ((24. - db) / 100.).clamp(0., 1.)
    }
}

fn gr_bar(r: Rect, gr_db: f32) -> Option<Rect> {
    if !gr_db.is_finite() || gr_db >= -0.05 {
        return None;
    }
    let h = r.height - 2.;
    Some(Rect::new(
        r.x + 1.,
        r.y + 1.,
        r.width - 2.,
        (-gr_db * h / 24.).clamp(1., h),
    ))
}

pub(super) fn emit_compressor_signal(
    r: Rect,
    gr: f32,
    pal: &Palette,
    overlay: &mut HighFreqOverlay,
) {
    let Some((_, _, trough)) = compressor_well_rects(r) else {
        return;
    };
    let Some(bar) = gr_bar(trough, gr) else {
        return;
    };
    overlay.push_meter_bar(bar, pal.playhead);
}

fn response_paths(plot: Rect, curve: CompressorCurve) -> (PathData, PathData) {
    let mut stroke = PathData::new();
    let mut fill = PathData::new();
    let first = curve.point(plot, -60.);
    stroke.move_to(first);
    fill.move_to(Point::new(plot.x, plot.bottom()));
    fill.line_to(first);
    let mut add = |db| {
        let pt = curve.point(plot, db);
        stroke.line_to(pt);
        fill.line_to(pt);
    };
    let t = curve.threshold;
    let half = curve.knee * 0.5;
    let mut breaks = [t - half, t, t + half]
        .into_iter()
        .filter(|db| *db > -60. && *db < 0.)
        .peekable();
    for i in -59..=0 {
        let x = i as f32;
        while let Some(&db) = breaks.peek().filter(|&&b| b <= x) {
            if db < x {
                add(db);
            }
            breaks.next();
        }
        add(x);
    }
    fill.line_to(Point::new(plot.right(), plot.bottom()));
    fill.close();
    (stroke, fill)
}

pub(super) fn paint_compressor_body(
    ctx: &mut PaintCtx<'_>,
    r: Rect,
    dev: &DeviceVm,
    accent: Color,
    reading: Option<f32>,
    overlay: Option<&mut HighFreqOverlay>,
) {
    let Some((well, plot, trough)) = compressor_well_rects(r) else {
        return;
    };
    let pal = ctx.palette;
    draw_well_crafted(well, radius::CONTROL, None, pal, ctx.craft, ctx.cmds);
    let curve = CompressorCurve::for_device(dev);
    ctx.cmds.push(Command::PushRoundedClip {
        rect: well,
        radius: radius::CONTROL,
    });
    let zero = CompressorCurve::y(plot, 0.);
    let mut line = |from, to, color| {
        ctx.cmds.push(Command::Line {
            from,
            to,
            width: 0.8,
            color,
        });
    };
    line(
        Point::new(plot.x, CompressorCurve::y(plot, -60.)),
        Point::new(plot.right(), zero),
        pal.sub.with_alpha(0.32),
    );
    if plot.width >= 90. {
        line(
            Point::new(plot.x, zero),
            Point::new(plot.right(), zero),
            pal.line.with_alpha(0.6),
        );
        for db in [-45., -30., -15.] {
            let x = curve.point(plot, db).x;
            line(
                Point::new(x, zero),
                Point::new(x, plot.bottom()),
                pal.line.with_alpha(0.4),
            );
        }
    }
    if curve.ratio > 1. && curve.mix > 0. && dev.enabled {
        let t = curve.point(plot, curve.threshold);
        line(
            Point::new(t.x, zero),
            Point::new(t.x, plot.bottom()),
            accent.with_alpha(0.52),
        );
    }
    let (stroke, fill) = response_paths(plot, curve);
    ctx.cmds.push(Command::Path {
        path: Arc::new(fill),
        fill: Some(accent.with_alpha(0.15)),
        stroke: None,
    });
    let mut st = StrokeStyle::new(1.5, accent);
    st.cap = LineCapStyle::Round;
    st.join = LineJoinStyle::Round;
    ctx.cmds.push(Command::Path {
        path: Arc::new(stroke),
        fill: None,
        stroke: Some(st),
    });
    ctx.cmds.push(Command::RoundedRect {
        rect: trough,
        radii: [2.; 4],
        fill: pal.sheet_2,
        border_width: 0.75,
        border_color: pal.line,
    });
    let gr = reading.filter(|v| dev.enabled && v.is_finite() && *v <= 0.);
    if overlay.is_none() {
        if let Some(rect) = gr.and_then(|db| gr_bar(trough, db)) {
            ctx.cmds.push(Command::Rect {
                rect,
                radius: 1.,
                color: pal.playhead,
            });
        }
    }
    if plot.width >= 54. && plot.height >= 28. {
        let label = if !dev.enabled {
            "已旁通".to_owned()
        } else if let Some(db) = gr {
            let value = if db > -0.05 { 0. } else { db };
            if plot.width >= 88. {
                format!("GR {value:.1} dB")
            } else {
                format!("GR {value:.1}")
            }
        } else {
            "GR —".to_owned()
        };
        let target = overlay.map_or(&mut *ctx.cmds, |ov| &mut ov.telemetry);
        ctx.text.draw_label(
            &label,
            &type_scale::MONO_10_5,
            Rect::new(plot.x + 1., plot.y - 1., plot.width - 2., 12.),
            TextAlign::Start,
            if gr.is_some_and(|v| v < -0.05) {
                pal.playhead
            } else {
                pal.sub
            },
            target,
        );
    }
    ctx.cmds.push(Command::PopClip);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device_dock::layout_dock;
    use crate::snapshot::{DeviceParamVm, StudioViewModel};
    use purloom_ui_core::{InputState, TextEngine, ThemeCraft, ThemeId, Workspace};

    fn compressor_fixture() -> DeviceVm {
        let mut dev = crate::snapshot::test_fixture_vm().devices.remove(0);
        dev.id = 402;
        dev.enabled = true;
        dev.kind = DeviceKindVm::Compressor;
        dev.name = "Compressor".into();
        dev.subtitle = "GR -5.4 dB".into();
        dev.surface = None;
        dev.container = None;
        dev.show_all_params = false;
        dev.params = [
            ("threshold_db", -60., 0., 0.7),
            ("ratio", 1., 20., 4.0_f32.ln() / 20.0_f32.ln()),
            ("knee_db", 0., 24., 0.25),
            ("makeup_db", -12., 24., 1. / 3.),
            ("mix", 0., 1., 1.),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (key, min, max, value))| DeviceParamVm {
            id: 410 + i as u64,
            key: key.into(),
            label: key.into(),
            unit: "".into(),
            min,
            max,
            default: value,
            value,
            bipolar: false,
            mod_range: None,
            readout: "".into(),
        })
        .collect();
        dev
    }

    fn compressor_overlay(dev: &DeviceVm, gr: Option<f32>) -> (Rect, Rect, HighFreqOverlay) {
        let mut vm = StudioViewModel::empty(Some("Dynamics"));
        vm.devices = vec![dev.clone()];
        vm.device_telemetry = vec![crate::snapshot::DeviceTelemetryVm {
            device_id: dev.id,
            gr_db: gr,
            ..Default::default()
        }];
        let ws = Workspace::default();
        let dock = Rect::new(0., 0., 680., 260.);
        let layout = layout_dock(dock, &vm, &ws);
        let (_, plot, gr_rect) = compressor_well_rects(layout.cards[0].rect).unwrap();
        let mut text = TextEngine::bundled_only();
        let craft = ThemeCraft::for_theme(ThemeId::Day);
        let mut overlay = HighFreqOverlay::new();
        let mut cmds = vec![];
        let mut ctx = PaintCtx::new(ThemeId::Day, &craft, &mut text, &mut cmds);
        crate::device_dock::paint_dock_with_overlay(
            &mut ctx,
            dock,
            &layout,
            &vm,
            &ws,
            &InputState::new(),
            Some(&mut overlay),
        );
        (plot, gr_rect, overlay)
    }

    #[test]
    fn compressor_shows_one_live_meter_not_a_second_rounded_subtitle_or_stale_value() {
        let mut dev = compressor_fixture();
        let (_, r, ov) = compressor_overlay(&dev, Some(-12.0));
        assert_eq!(ov.meter_bars.len(), 1);
        assert!((ov.meter_bars[0].0.height - (r.height - 2.) * 0.5).abs() < 0.01);
        for bad in [None, Some(f32::NAN), Some(0.), Some(22.)] {
            let (_, _, ov) = compressor_overlay(&dev, bad);
            assert!(ov.meter_bars.is_empty(), "stale reading {bad:?}");
        }
        dev.enabled = false;
        let (_, _, ov) = compressor_overlay(&dev, Some(-8.));
        assert!(ov.meter_bars.is_empty());
    }

    #[test]
    fn reordered_or_partial_telemetry_keeps_each_reduction_on_its_own_card() {
        use crate::snapshot::DeviceTelemetryVm;
        let mut vm = StudioViewModel::empty(Some("Two compressors"));
        let first = compressor_fixture();
        let mut second = first.clone();
        second.id += 1;
        for p in &mut second.params {
            p.id += 1000;
        }
        vm.devices = vec![first, second];
        let ws = Workspace::default();
        let dock = Rect::new(0., 0., 680., 260.);
        let layout = layout_dock(dock, &vm, &ws);
        let [a, b] = [0, 1].map(|i| compressor_well_rects(layout.cards[i].rect).unwrap().2);
        let mut text = TextEngine::bundled_only();
        for theme in ThemeId::ALL {
            let craft = ThemeCraft::for_theme(theme);
            vm.device_telemetry = vec![
                DeviceTelemetryVm {
                    device_id: vm.devices[1].id,
                    gr_db: Some(-6.),
                    ..Default::default()
                },
                DeviceTelemetryVm {
                    device_id: vm.devices[0].id,
                    gr_db: Some(-12.),
                    ..Default::default()
                },
            ];
            for n in [2, 1, 0] {
                vm.device_telemetry.truncate(n);
                let mut cmds = vec![];
                let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
                let mut ov = HighFreqOverlay::new();
                crate::device_dock::paint_dock_with_overlay(
                    &mut ctx,
                    dock,
                    &layout,
                    &vm,
                    &ws,
                    &InputState::new(),
                    Some(&mut ov),
                );
                assert_eq!(ov.meter_bars.len(), n, "stale GR in {theme:?}");
                if n == 2 {
                    assert_eq!(ov.meter_bars[0].0, gr_bar(a, -12.).unwrap());
                }
                if n > 0 {
                    assert_eq!(ov.meter_bars[n - 1].0, gr_bar(b, -6.).unwrap());
                }
                let covered = ov.occluded(&[layout.cards[1].rect], 1.5);
                assert_eq!(covered.meter_bars.len(), n.saturating_sub(1));
                assert_eq!(
                    covered
                        .telemetry
                        .iter()
                        .filter(|c| matches!(c, Command::Circle { .. }))
                        .count(),
                    0,
                );
            }
        }
    }

    #[test]
    fn a_peak_held_gr_value_is_not_a_measured_detector_input() {
        let dev = compressor_fixture();
        for db in [-0.5625, -9., -22., -48.] {
            let (_, _, ov) = compressor_overlay(&dev, Some(db));
            assert_eq!(ov.meter_bars.len(), 1);
            assert!(!ov
                .telemetry
                .iter()
                .chain(&ov.drag_ghosts)
                .any(|cmd| matches!(cmd, Command::Circle { .. })));
        }
    }

    #[test]
    fn compressor_sub_centibel_knee_is_not_silently_switched_to_hard() {
        let out = compressor_transfer_out_db(-18., -18., 4., 0.012);
        assert!((out - (-18. - 0.75 * 0.012 / 8.)).abs() < 1e-5, "got {out}");
    }

    #[test]
    fn compressor_curve_reproduces_the_native_steady_output_across_the_full_control_ranges() {
        let mut dev = compressor_fixture();
        // Reference: 96,000 identical stereo frames per row, 48 kHz, DSP set + snap_smoothers.
        for (db, t, r, k, m, wet, out) in [
            (-18., -18., 4., 6., 0., 1., -18.5625),
            (-6., -18., 4., 6., 0., 1., -15.0),
            (-6., -18., 4., 6., 6., 0.5, -7.371_118_5),
            (-12., -60., 20., 24., -6., 1., -63.6),
            (-60., -60., 20., 24., -12., 1., -74.85),
            (-24., -24., 4., 0.012, 0., 1., -24.001_125),
            (-24., -60., 20., 0., 24., 0., -24.),
            (-12., -18., 1., 24., 12., 0.25, -7.162_758),
            (0., 0., 20., 0., 24., 1., 24.),
            (-32., -24., 20_f32.sqrt(), 18., -4.5, 0.7, -34.902_596),
            (-5., -24., 20_f32.sqrt(), 18., -4.5, 0.7, -13.489_315),
        ] {
            dev.params[0].value = (t + 60.) / 60.;
            dev.params[1].value = r.ln() / 20_f32.ln();
            dev.params[2].value = k / 24.;
            dev.params[3].value = (m + 12.) / 36.;
            dev.params[4].value = wet;
            let curve = CompressorCurve::for_device(&dev);
            assert!(
                (curve.output(db) - out).abs() < 0.0001,
                "{curve:?} at {db}: {} vs {out}",
                curve.output(db)
            );
            let r = Rect::new(22., 9., 154., 50.);
            let point = curve.point(r, db);
            assert!((r.y..=r.bottom()).contains(&point.y));
            assert!((point.y - (r.y + r.height * (24. - out) / 100.)).abs() < 0.001);
        }
    }
}
