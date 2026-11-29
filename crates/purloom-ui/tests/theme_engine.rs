use purloom_gfx::{Color, Point, Rect};
use purloom_ui::theme::{
    composite_over, contrast_ratio, from_oklch, relative_luminance, to_oklch, ClipAlphas,
    ClipColor, ClipPaletteBank, ComponentTokens, ControlStyle, LchAdjust, MaterialPolicy, Theme,
    ThemeOverrides, ThemePreset, UserClipPalette, ACCENT_PLAYHEAD, ACCENT_PRIMARY, ACCENT_RECORD,
    ACCENT_RUN, ACCENT_SELECTION, BORDER_STRONG, BORDER_SUBTLE, BROWSER_WIDTH, HIGHLIGHT,
    INSPECTOR_WIDTH, LIBRARY_WIDTH, RADIUS_CONTROL, RADIUS_PANEL, RADIUS_PILL, RAISED_BOTTOM,
    RAISED_TOP, SHADOW, SHELL_BASE, SHELL_INSET, SURFACE_ACTIVE, SURFACE_CANVAS, SURFACE_HOVER,
    SURFACE_PANEL, SURFACE_RAISED, TEXT_DISABLED, TEXT_MUTED, TEXT_ON_PRIMARY, TEXT_PRIMARY,
    TEXT_SECONDARY,
};
use purloom_ui::{Event, Key, Modifiers, SlotId, TelemetrySlotKind, TextSystem, Ui, WidgetId};

#[test]
fn day_preset_matches_legacy_compile_time_constants_bitwise() {
    let day = Theme::day();
    assert_eq!(day.preset, ThemePreset::Day);
    assert_eq!(day.control_style, ControlStyle::Paper);
    assert!(!day.is_dark());
    assert_eq!(day.palette.shell_base, SHELL_BASE);
    assert_eq!(day.palette.shell_inset, SHELL_INSET);
    assert_eq!(day.palette.surface_panel, SURFACE_PANEL);
    assert_eq!(day.palette.surface_canvas, SURFACE_CANVAS);
    assert_eq!(day.palette.surface_raised, SURFACE_RAISED);
    assert_eq!(day.palette.surface_floating, SURFACE_RAISED);
    assert_eq!(day.palette.surface_hover, SURFACE_HOVER);
    assert_eq!(day.palette.surface_active, SURFACE_ACTIVE);
    assert_eq!(day.palette.raised_top, RAISED_TOP);
    assert_eq!(day.palette.raised_bottom, RAISED_BOTTOM);
    assert_eq!(day.palette.border_subtle, BORDER_SUBTLE);
    assert_eq!(day.palette.border_strong, BORDER_STRONG);
    assert_eq!(day.palette.text_primary, TEXT_PRIMARY);
    assert_eq!(day.palette.text_secondary, TEXT_SECONDARY);
    assert_eq!(day.palette.text_muted, TEXT_MUTED);
    assert_eq!(day.palette.text_disabled, TEXT_DISABLED);
    assert_eq!(day.palette.text_on_primary, TEXT_ON_PRIMARY);
    assert_eq!(day.palette.accent_selection, ACCENT_SELECTION);
    assert_eq!(day.palette.accent_primary, ACCENT_PRIMARY);
    assert_eq!(day.palette.accent_run, ACCENT_RUN);
    assert_eq!(day.palette.accent_playhead, ACCENT_PLAYHEAD);
    assert_eq!(day.palette.accent_record, ACCENT_RECORD);
    assert_eq!(day.palette.highlight, HIGHLIGHT);
    assert_eq!(day.palette.shadow, SHADOW);
    assert_eq!(day.components.meter_low, ACCENT_RUN);
    assert_eq!(day.components.meter_mid, ACCENT_PLAYHEAD);
    assert_eq!(day.components.meter_high, ACCENT_RECORD);
    assert_eq!(day.components.meter_clip, ACCENT_RECORD);
    assert_eq!(ComponentTokens::TOKEN_COUNT, 13);
    assert_eq!(BROWSER_WIDTH, 272.0);
    assert_eq!(day.layout.browser_width, LIBRARY_WIDTH);
    assert_eq!(day.layout.browser_width, 300.0);
    assert_eq!(day.layout.inspector_width, INSPECTOR_WIDTH);
    assert_eq!(day.group_indent(3), 36.0);
}

#[test]
fn all_four_presets_are_distinct_and_pass_wcag_aa_contrast() {
    let themes = ThemePreset::ALL.map(Theme::from_preset);
    for (i, theme) in themes.iter().enumerate() {
        assert_eq!(
            theme.is_dark(),
            theme.preset.is_dark(),
            "{:?}",
            theme.preset
        );
        assert_eq!(
            theme.control_style,
            theme.preset.default_control_style(),
            "{:?}",
            theme.preset
        );
        let report = theme.contrast_report();
        for check in &report.checks {
            assert!(
                check.passed(),
                "preset {:?} failed contrast check '{}': {:.2}:1 < {:.2}:1",
                theme.preset,
                check.name,
                check.ratio,
                check.min_required
            );
        }
        assert!(report.passes_aa, "{:?}: {:?}", theme.preset, report);
        assert!(
            report.min_ratio >= 4.5,
            "{:?}: {}",
            theme.preset,
            report.min_ratio
        );

        for (j, other) in themes.iter().enumerate() {
            if i != j {
                assert_ne!(
                    theme.palette.surface_panel, other.palette.surface_panel,
                    "{:?} vs {:?}",
                    theme.preset, other.preset
                );
            }
        }
    }

    // Night is cool blue-grey (blue channel > red channel on panel surface)
    let night = Theme::night();
    assert!(night.palette.surface_panel.b > night.palette.surface_panel.r);
    // Tide has teal/cyan tilt (blue & green > red on panel surface)
    let tide = Theme::tide();
    assert!(tide.palette.surface_panel.b > tide.palette.surface_panel.r);
    assert!(tide.palette.surface_panel.g > tide.palette.surface_panel.r);
    // Meadow has botanical green tilt
    let meadow = Theme::meadow();
    assert!(meadow.palette.shell_base.g > meadow.palette.shell_base.r);
}

#[test]
fn lch_adjust_clamps_bounds_wraps_hue_is_deterministic_and_stays_in_srgb_gamut() {
    let clamped = LchAdjust::new(10.0, -5.0, 540.0).clamped();
    assert_eq!(clamped.lightness_delta, LchAdjust::LIGHTNESS_MAX);
    assert_eq!(clamped.chroma_scale, LchAdjust::CHROMA_MIN);
    assert!((clamped.hue_shift_deg.abs() - 180.0).abs() < 1.0e-5);

    let clamped_low = LchAdjust::new(-10.0, 99.0, -270.0).clamped();
    assert_eq!(clamped_low.lightness_delta, LchAdjust::LIGHTNESS_MIN);
    assert_eq!(clamped_low.chroma_scale, LchAdjust::CHROMA_MAX);
    assert!((clamped_low.hue_shift_deg - 90.0).abs() < 1.0e-5);

    let hostile = LchAdjust::new(f32::NAN, f32::NAN, f32::INFINITY).clamped();
    assert!(hostile.is_identity());

    // Identity is bitwise-exact
    let sample = Color::rgb(0x44, 0x8B, 0xCB).with_alpha(0.75);
    assert_eq!(LchAdjust::IDENTITY.apply(sample), sample);

    // Determinism + alpha preservation + sRGB gamut bounds
    let adj = LchAdjust::new(0.18, 1.45, 73.0);
    let a = adj.apply(sample);
    let b = adj.apply(sample);
    assert_eq!(a, b);
    assert_eq!(a.a, 0.75);
    assert!((0.0..=1.0).contains(&a.r) && a.r.is_finite());
    assert!((0.0..=1.0).contains(&a.g) && a.g.is_finite());
    assert!((0.0..=1.0).contains(&a.b) && a.b.is_finite());
    assert_ne!(a, sample);

    // Roundtrip OKLCH conversion accuracy
    let (l, c, h) = to_oklch(ACCENT_SELECTION);
    let back = from_oklch(l, c, h);
    assert!((back.r - ACCENT_SELECTION.r).abs() < 1.0e-3);
    assert!((back.g - ACCENT_SELECTION.g).abs() < 1.0e-3);
    assert!((back.b - ACCENT_SELECTION.b).abs() < 1.0e-3);
}

#[test]
fn material_policy_is_opaque_by_default_and_disables_blur_behind_preferences() {
    let default_policy = MaterialPolicy::default();
    assert!(!default_policy.allow_glass_blur);
    assert_eq!(default_policy.blur_radius, 0.0);
    assert_eq!(default_policy.effective_blur_radius(), 0.0);
    assert_eq!(default_policy.radius_scale, 1.0);
    assert_eq!(default_policy.scaled_radius(RADIUS_CONTROL), RADIUS_CONTROL);
    assert_eq!(default_policy.scaled_radius(RADIUS_PANEL), RADIUS_PANEL);
    assert_eq!(default_policy.scaled_radius(RADIUS_PILL), RADIUS_PILL);

    for preset in ThemePreset::ALL {
        let t = Theme::from_preset(preset);
        assert!(
            !t.material.allow_glass_blur,
            "{preset:?} must default opaque"
        );
        assert_eq!(t.material.effective_blur_radius(), 0.0);
    }

    let glassy = MaterialPolicy {
        allow_glass_blur: true,
        blur_radius: 16.0,
        paper_grain: 0.25,
        radius_scale: 1.5,
    };
    assert_eq!(glassy.effective_blur_radius(), 16.0);
    assert_eq!(glassy.scaled_radius(RADIUS_CONTROL), RADIUS_CONTROL * 1.5);
    assert_eq!(glassy.scaled_radius(RADIUS_PILL), RADIUS_PILL);

    let behind_prefs = glassy.behind_preferences_overlay();
    assert!(!behind_prefs.allow_glass_blur);
    assert_eq!(behind_prefs.effective_blur_radius(), 0.0);
    assert_eq!(behind_prefs.radius_scale, 1.5);

    let nan_policy = MaterialPolicy {
        allow_glass_blur: true,
        blur_radius: f32::NAN,
        paper_grain: f32::INFINITY,
        radius_scale: f32::NAN,
    }
    .clamped();
    assert_eq!(nan_policy.blur_radius, 0.0);
    assert_eq!(nan_policy.paper_grain, 1.0);
    assert_eq!(nan_policy.radius_scale, 1.0);
}

#[test]
fn user_clip_palette_has_primary8_soft8_labels_contrast_and_theme_isolation() {
    let palette = UserClipPalette::standard();
    assert_eq!(palette.alphas, ClipAlphas::STANDARD);
    assert!((palette.alphas.body - 0.18).abs() < 1.0e-6);
    assert!((palette.alphas.border - 0.55).abs() < 1.0e-6);
    assert!((palette.alphas.header - 0.85).abs() < 1.0e-6);
    assert!((palette.alphas.waveform - 0.70).abs() < 1.0e-6);
    assert!((palette.alphas.notes - 0.85).abs() < 1.0e-6);

    for swatch in palette.all_swatches() {
        assert!(!swatch.name.is_empty(), "mandatory clip swatch name");
        assert!(!swatch.short_label.is_empty(), "mandatory short label");
    }

    // ClipColor index mapping across 0..16
    assert_eq!(ClipColor::new(0).bank(), ClipPaletteBank::Primary8);
    assert_eq!(ClipColor::new(7).slot(), 7);
    assert_eq!(ClipColor::new(8).bank(), ClipPaletteBank::Soft8);
    assert_eq!(ClipColor::new(8).slot(), 0);
    assert_eq!(palette.get(ClipColor::new(8)), palette.soft8[0]);

    // Header text contrast must pass WCAG AA (>= 4.5:1) for all 16 swatches on every theme canvas
    for preset in ThemePreset::ALL {
        let theme = Theme::from_preset(preset);
        for bank in ClipPaletteBank::ALL {
            for idx in 0..8 {
                let resolved = theme
                    .clip_palette
                    .resolve(bank, idx, theme.palette.surface_canvas);
                let header_bg = composite_over(resolved.header, theme.palette.surface_canvas);
                let ratio = contrast_ratio(resolved.header_text, header_bg);
                assert!(
                    ratio >= 4.5,
                    "clip header contrast failed on {:?} {:?}[{}]: {:.2}:1",
                    preset,
                    bank,
                    idx,
                    ratio
                );
                assert!(!resolved.swatch_label.is_empty());
            }
        }
    }

    // Strict isolation: switching presets or applying LCH NEVER modifies UserClipPalette swatches
    let shifted = Theme::night().with_lch(LchAdjust::new(0.2, 1.4, 120.0));
    assert_eq!(shifted.clip_palette, UserClipPalette::standard());
    assert_eq!(Theme::day().clip_palette, Theme::tide().clip_palette);
}

#[test]
fn theme_overrides_and_manifest_roundtrip_preserve_data_only_customization() {
    let custom_clip = Color::rgb(0xFF, 0x22, 0x55);
    let overrides = ThemeOverrides {
        meter_clip: Some(custom_clip),
        ..ThemeOverrides::default()
    };
    let theme = Theme::night().with_overrides(&overrides);
    assert_eq!(theme.components.meter_clip, custom_clip);
    assert_eq!(
        theme.components.meter_low,
        Theme::night().components.meter_low
    );

    let manifest = Theme::meadow()
        .with_lch(LchAdjust::new(-0.05, 1.1, 15.0))
        .with_clip_bank(ClipPaletteBank::Soft8)
        .manifest("meadow.custom", "Meadow Dusk", "Studio", "1.0.0");
    let rebuilt = manifest.to_theme();
    assert_eq!(rebuilt.preset, ThemePreset::Meadow);
    assert_eq!(rebuilt.clip_bank, ClipPaletteBank::Soft8);
    assert_eq!(rebuilt.lch, LchAdjust::new(-0.05, 1.1, 15.0).clamped());
    assert!(relative_luminance(rebuilt.palette.surface_panel) > 0.5);
}

#[test]
fn ui_theme_accessors_epoch_hint_focusable_keyed_ids_and_telemetry_slots() {
    let mut ui = Ui::new(TextSystem::bundled());
    assert_eq!(ui.theme(), &Theme::day());
    let epoch0 = ui.theme_epoch();

    // Setting same theme does not bump epoch
    ui.set_theme(Theme::day());
    assert_eq!(ui.theme_epoch(), epoch0);

    // Switching to Night bumps epoch and updates Scene background
    ui.set_theme(Theme::night());
    assert_eq!(ui.theme().preset, ThemePreset::Night);
    assert_ne!(ui.theme_epoch(), epoch0);

    let base = WidgetId::new("track");
    assert_ne!(base.keyed(1), base.keyed(2));
    assert_eq!(base.keyed(42), base.keyed(42));
    assert_ne!(base.keyed_pair(1, 0), base.keyed_pair(1, 1));

    let a = base.keyed(10);
    let b = base.keyed(20);
    ui.begin_frame(400, 300, 0.0, &[]);
    ui.focusable(a);
    ui.focusable(b);
    ui.hint("Cutoff: 2.4 kHz");
    ui.register_telemetry_slot(
        SlotId::new(7),
        Rect::new(10.0, 20.0, 14.0, 100.0),
        TelemetrySlotKind::MeterVertical,
    );
    assert_eq!(ui.current_hint(), Some("Cutoff: 2.4 kHz"));
    assert_eq!(ui.telemetry_slots().len(), 1);
    assert_eq!(ui.telemetry_slots()[0].id, SlotId::new(7));
    let scene = ui.end_frame();
    assert_eq!(scene.background(), Theme::night().palette.shell_base);

    // Tab cycles through registered focusable controls and enables focus_visible
    let tab = Event::Key {
        key: Key::Tab,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
    };
    ui.begin_frame(400, 300, 0.1, &[tab.clone()]);
    assert_eq!(ui.current_hint(), None);
    assert!(ui.telemetry_slots().is_empty());
    assert_eq!(ui.handle_tab_navigation(), Some(a));
    assert!(ui.focus_visible(a));
    ui.focusable(a);
    ui.focusable(b);
    ui.end_frame();

    ui.begin_frame(400, 300, 0.2, &[tab]);
    assert_eq!(ui.handle_tab_navigation(), Some(b));
    assert!(ui.focus_visible(b));
    ui.focusable(a);
    ui.focusable(b);
    ui.end_frame();

    // Pointer press clears keyboard focus_visible ring
    ui.begin_frame(
        400,
        300,
        0.3,
        &[Event::PointerPressed {
            at: Point::new(5.0, 5.0),
            modifiers: Modifiers::default(),
        }],
    );
    assert!(!ui.focus_visible(b));
    ui.end_frame();
}
