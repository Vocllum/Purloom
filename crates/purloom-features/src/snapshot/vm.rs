use purloom_core::{
    PortDir, PortDomain, Project, Target, Tick, TrackInputSource, TrackKind, TrackOutputDest,
};
use purloom_gfx::Color;
use purloom_ui_core::{ClipHue, ThemeId, PPQ};
use purloom_widgets::MiniMidiNote;

use super::project::{
    format_key_signature, format_track_input_label, format_track_output_label, gain_to_db,
    project_clip_warps, project_comp_takes_for_track, project_device_graphs_for_track,
    project_devices_for_track, project_launcher_panel, project_notes_for_lane,
    project_sends_for_track, short_kind_name,
};
use super::types::{
    AudioEngineSummaryVm, AutoPointVm, BrowserCategory, ClipKindVm, ClipVm, CompToolMode,
    CompZoomTab, CrossfadeCurve, DeviceVm, EditTool, ExprLaneKind, MultiSelectSummaryVm,
    StudioViewModel, TrackKindVm, TrackVm, ViewMode,
};

impl Default for StudioViewModel {
    fn default() -> Self {
        Self::empty(None)
    }
}

impl StudioViewModel {
    pub fn empty(title: Option<&str>) -> Self {
        Self {
            project_title: title
                .filter(|s| !s.is_empty())
                .unwrap_or("未命名工程")
                .to_owned(),
            audio_edge_scope: (0, 0),
            save_status: String::new(),
            is_dirty: false,
            playing: false,
            recording: false,
            loop_enabled: false,
            metronome: false,
            automation_arm: false,
            auto_write_mode: crate::topbar::TopBarAutoMode::Read,
            follow_playhead: false,
            groove_pct: 0,
            bpm: 120.0,
            timeline: Default::default(),
            meter_num: 4,
            meter_den: 4,
            key_signature: String::new(),
            playhead_tick: 0.0,
            loop_start_tick: 0.0,
            loop_end_tick: 0.0,
            visible_bars: 24,
            arranger_origin_tick: 0.0,
            arranger_overscroll_tick: 0.0,
            arranger_scroll_y: 0.0,
            arr_snap_enabled: true,
            snap_label: "1/16".to_owned(),
            grid_label: "自适应".to_owned(),
            edit_tool: EditTool::Pointer,
            view_mode: ViewMode::Arrange,
            selected_track_id: 0,
            selected_clip_id: 0,
            selected_device_id: 0,
            selected_track_ids: Vec::new(),
            selected_clip_ids: Vec::new(),
            selected_note_ids: Vec::new(),
            multi_select: MultiSelectSummaryVm::default(),
            launcher: crate::launcher::LauncherPanelVm::default(),
            sections: Vec::new(),
            tracks: Vec::new(),
            clips: Vec::new(),
            devices: Vec::new(),
            sends: Vec::new(),
            midi_notes: Vec::new(),
            chords: Vec::new(),
            expr_lane: ExprLaneKind::Velocity,
            comp_takes: Vec::new(),
            comp_crossfade_ms: 12.0,
            comp_curve: CrossfadeCurve::EqualPower,
            comp_zero_cross: true,
            comp_auto_xfade: true,
            comp_hide_unused: false,
            comp_mode: CompToolMode::Comp,
            comp_follow: true,
            comp_audition: false,
            comp_zoom_tab: CompZoomTab::ZeroCrossing,
            comp_clip_gain_db: 0.0,
            comp_fade_in_ms: 0.0,
            comp_fade_out_ms: 0.0,
            browser_query: String::new(),
            browser_category: BrowserCategory::Devices,
            browser_items: Vec::new(),
            browser_scroll_y: 0.0,
            assistant_prompt: String::new(),
            assistant_response: String::new(),
            cpu_pct: 0.0,
            buffer_frames: None,
            latency_ms: 0.0,
            audio_summary: AudioEngineSummaryVm {
                driver: "Null".to_owned(),
                device_name: "Default Output".to_owned(),
                sample_rate: 48_000,
                buffer_size: 256,
                latency_ms: 0.0,
                cpu_pct: 0.0,
                available_rates: vec![44_100, 48_000, 88_200, 96_000],
                available_buffers: vec![64, 128, 256, 512, 1024],
                active: false,
            },
            master_lufs: -60.0,
            momentary_lufs: -60.0,
            short_lufs: -60.0,
            lufs_target: -14.0,
            true_peak_db: -60.0,
            master_clip_l: false,
            master_clip_r: false,
            master_peak_hold_l: 0.0,
            master_peak_hold_r: 0.0,
            master_peaks: Vec::new(),
            master_rms_db: [-60.0; 2],
            master_spectrum_bins: Vec::new(),
            device_telemetry: Vec::new(),
            device_units: Default::default(),
            device_graphs: Vec::new(),
            open_device_graph_id: None,
            clip_warps: Vec::new(),
            mixer_scroll_x: 0.0,
            dock_scroll_x: 0.0,
            mixer_show_inserts: true,
            mixer_show_sends: true,
            mixer_show_io: true,
            pr_scale_lock: false,
            pr_fold: false,
            pr_ghost_notes: false,
            pr_expr_visible: true,
            pr_follow: true,
            pr_audition: false,
            piano_roll_auto: Vec::new(),
            pr_auto_drag_index: None,
            arranger_auto_preview: None,
            color_picker_open: false,
            color_apply_to_track: true,
            settings: crate::dialogs_settings::SettingsDialogVm::default(),
            crash_recovery: crate::dialogs_settings::CrashRecoveryPromptVm::default(),
            clap_crash_banner: crate::dialogs_settings::ClapCrashBannerVm::default(),
        }
    }

    pub fn reproject_selection(&mut self, project: &Project) {
        self.device_units.clear();
        self.devices = project_devices_for_track(project, self.selected_track_id);
        self.device_graphs = project_device_graphs_for_track(project, self.selected_track_id);
        if let Some(open_id) = self.open_device_graph_id {
            if !self
                .device_graphs
                .iter()
                .any(|g| g.owner_device_id == open_id)
            {
                self.open_device_graph_id = None;
            }
        }
        if !self.devices.iter().any(|d| d.id == self.selected_device_id) {
            self.selected_device_id = self.devices.first().map_or(0, |d| d.id);
        }
        self.clip_warps = project_clip_warps(project);
        self.sends = project_sends_for_track(project, self.selected_track_id);
        self.comp_takes = project_comp_takes_for_track(project, self.selected_track_id);
        if self.view_mode == ViewMode::Comp {
            self.select_comp_clip();
        }
        self.midi_notes = project_notes_for_lane(project, self.selected_clip_id, self.expr_lane);
        self.selected_track_ids
            .retain(|id| self.tracks.iter().any(|t| t.id == *id));
        if self.selected_track_ids.is_empty() && self.selected_track_id != 0 {
            self.selected_track_ids.push(self.selected_track_id);
        }
        self.selected_clip_ids
            .retain(|id| self.clips.iter().any(|c| c.id == *id));
        if self.selected_clip_ids.is_empty() && self.selected_clip_id != 0 {
            self.selected_clip_ids.push(self.selected_clip_id);
        }
        self.selected_note_ids
            .retain(|id| self.midi_notes.iter().any(|n| n.id == *id));
        self.refresh_multi_select_summary();
    }

    pub fn from_project(project: &Project, title: Option<&str>) -> Self {
        let mut vm = Self::empty(title);
        vm.bpm = project.tempo_map().tempo_at(Tick(0)).bpm();
        vm.timeline = super::TimelineMap::from_project(project);
        let meter = project.meter_map().meter_at(Tick(0));
        vm.meter_num = meter.numerator();
        vm.meter_den = meter.denominator();
        let flags = project.studio_flags();
        vm.metronome = flags.metronome_enabled;
        vm.automation_arm = flags.automation_write_enabled;
        vm.auto_write_mode = if flags.automation_write_enabled {
            crate::topbar::TopBarAutoMode::Touch
        } else {
            crate::topbar::TopBarAutoMode::Read
        };
        vm.groove_pct = flags.groove_pct;
        vm.key_signature = flags
            .key_signature
            .map(format_key_signature)
            .unwrap_or_default();
        if let Some(snap) = &flags.snap_division {
            vm.snap_label = snap.clone();
        }
        if let Some(grid) = &flags.grid_division {
            vm.grid_label = grid.clone();
        }
        vm.comp_crossfade_ms = flags.comp_settings.crossfade_ms;
        vm.comp_curve = if flags.comp_settings.curve <= -0.25 {
            CrossfadeCurve::Linear
        } else {
            CrossfadeCurve::EqualPower
        };
        vm.comp_zero_cross = flags.comp_settings.zero_cross;
        vm.comp_auto_xfade = flags.comp_settings.auto_xfade;
        vm.comp_hide_unused = flags.comp_settings.hide_unused;
        vm.audio_summary.sample_rate = project.preferred_sample_rate();

        vm.sync_transport_loop(project, true);
        if project.tracks().is_empty() {
            return vm;
        }
        let hues = ClipHue::ALL;
        let mut tracks = Vec::with_capacity(project.tracks().len());
        for (idx, tr) in project.tracks().iter().enumerate() {
            let has_midi_input = project.note_clips().values().any(|c| c.track == tr.id)
                || tr.devices.iter().any(|d| {
                    d.inner.as_deref().is_some_and(|s| {
                        s.ports
                            .iter()
                            .any(|p| p.dir == PortDir::In && p.domain == PortDomain::Event)
                    })
                });
            let has_audio_clip = project.clips().values().any(|c| c.track == tr.id);
            let kind = match tr.kind {
                TrackKind::Group => TrackKindVm::Group,
                TrackKind::Return => TrackKindVm::Return,
                TrackKind::Master => TrackKindVm::Master,
                TrackKind::AudioOrInstrument => {
                    if has_audio_clip && has_midi_input {
                        TrackKindVm::AudioOrInstrument
                    } else if has_midi_input {
                        TrackKindVm::Midi
                    } else {
                        TrackKindVm::Audio
                    }
                }
            };
            let ui_meta = project.track_ui_meta(tr.id);
            let hue = ui_meta
                .and_then(|m| m.hue_index)
                .map_or(hues[idx % hues.len()], |hi| {
                    hues[usize::from(hi) % hues.len()]
                });
            let custom_color = ui_meta
                .and_then(|m| m.custom_color)
                .map(|[r, g, b, a]| Color::rgba(r, g, b, a));
            let io_route = project.track_io_route(tr.id);
            let routing_label = match io_route {
                Some(io) => format_track_output_label(io.output, tr.parent_group, project, kind),
                None => format_track_output_label(
                    TrackOutputDest::ParentOrMaster,
                    tr.parent_group,
                    project,
                    kind,
                ),
            };
            let input_label = match io_route {
                Some(io) => format_track_input_label(io.input, project, kind),
                None => format_track_input_label(TrackInputSource::None, project, kind),
            };
            let sidechain_label = io_route
                .and_then(|io| io.sidechain_source)
                .and_then(|tid| project.track(tid))
                .map_or_else(String::new, |t| t.name.clone());

            let db = gain_to_db(tr.mix.gain);
            let fx_send = tr.sends.first().map_or(0.0, |s| s.gain.clamp(0.0, 1.0));
            let room_send = tr.sends.get(1).map_or(0.0, |s| s.gain.clamp(0.0, 1.0));
            let active_target = ui_meta.and_then(|m| m.active_automation_target.as_ref());
            let track_lane = match active_target {
                Some(Target::Param(addr)) => project.resolve(addr).and_then(|leaf| {
                    let target = Target::Param(leaf);
                    project
                        .lanes()
                        .values()
                        .find(|lane| project.lane_leaf(lane.id).as_ref() == Some(&target))
                }),
                Some(target) => project.lanes().values().find(|l| &l.target == target),
                None => project.lanes().values().find(|lane| match &lane.target {
                    Target::Gain(tid) | Target::Pan(tid) => *tid == tr.id,
                    Target::Param(addr) => tr.devices.iter().any(|d| d.id == addr.device),
                }),
            };
            let auto_target = active_target
                .or_else(|| track_lane.map(|lane| &lane.target))
                .cloned();
            let auto_label = match auto_target.as_ref() {
                Some(Target::Gain(_)) => "Volume".to_owned(),
                Some(Target::Pan(_)) => "Pan".to_owned(),
                Some(Target::Param(addr)) => addr.key.as_str().to_owned(),
                None => String::new(),
            };
            let auto_source = if track_lane.is_some() {
                "Automation".to_owned()
            } else {
                String::new()
            };
            let auto_points: Vec<AutoPointVm> = track_lane
                .into_iter()
                .flat_map(|lane| lane.points())
                .map(|pt| AutoPointVm {
                    tick: pt.tick.0 as f64,
                    value: pt.value as f32,
                    hold: pt.shape == purloom_core::Shape::Hold,
                })
                .collect();
            let mut auto_targets = vec!["Volume".to_owned(), "Pan".to_owned()];
            for dev in &tr.devices {
                if let Some(suite) = dev.inner.as_deref() {
                    for exp in suite.exposed.iter().take(4) {
                        let lbl = if exp.name.is_empty() {
                            exp.key.as_str().to_owned()
                        } else {
                            exp.name.clone()
                        };
                        if !auto_targets.contains(&lbl) {
                            auto_targets.push(lbl);
                        }
                    }
                }
            }
            let insert_states: Vec<(u64, String, bool)> = tr
                .devices
                .iter()
                .map(|d| {
                    let name = d
                        .inner
                        .as_deref()
                        .filter(|s| !s.name.is_empty())
                        .map(|s| s.name.clone())
                        .unwrap_or_else(|| short_kind_name(d.kind.as_str()));
                    (d.id.0, name, d.enabled)
                })
                .collect();
            let inserts = insert_states.iter().map(|(_, n, _)| n.clone()).collect();
            tracks.push(TrackVm {
                id: tr.id.0,
                name: tr.name.clone(),
                kind,
                parent_group: tr.parent_group.map(|g| g.0),
                routing_label,
                input_label,
                sidechain_label,
                hue,
                custom_color,
                gain_db: db,
                pan: tr.mix.pan,
                fx_send,
                room_send,
                mute: tr.mix.mute,
                solo: tr.mix.solo,
                arm: false,
                folded: ui_meta.is_some_and(|m| m.folded),
                auto_open: ui_meta.is_some_and(|m| m.automation_open)
                    || (active_target.is_none() && !auto_points.is_empty()),
                auto_label,
                auto_target,
                auto_source,
                auto_readout: String::new(),
                auto_targets,
                auto_points,
                meter_l: 0.0,
                meter_r: 0.0,
                peak_hold_l: 0.0,
                peak_hold_r: 0.0,
                clip_l: false,
                clip_r: false,
                peak_db: -60.0,
                inserts,
                insert_states,
                child_count: project.child_tracks(tr.id).count(),
            });
        }
        let mut clips = Vec::new();
        let mut trim_clocks = std::collections::BTreeMap::new();
        for clip in project.clips().values() {
            let tr_vm = tracks.iter().find(|t| t.id == clip.track.0);
            let hue = tr_vm.map_or(ClipHue::Blue, |t| t.hue);
            let pin_end = project.complete_warp_clip_end(clip.id, vm.tempo_clock());
            let len = pin_end
                .or_else(|| project.clip_end(clip.id))
                .map(|end| (end.0 - clip.start.0).max(1) as f64)
                .unwrap_or_else(|| {
                    clip.stretch_length
                        .map_or(PPQ * 4.0, |t| (t.0 as f64).max(1.0))
                });
            let title = project
                .assets()
                .get(&clip.asset)
                .and_then(|a| {
                    std::path::Path::new(&a.rel_path)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .map(str::to_owned)
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Audio {}", clip.id.0));
            let mix = project.clip_mix_props(clip.id);
            let clip_custom = project
                .clip_color(clip.id)
                .map(|[r, g, b, a]| Color::rgba(r, g, b, a))
                .or_else(|| tr_vm.and_then(|t| t.custom_color));
            let (transpose, fine_pitch_cents) =
                ClipVm::pitch_parts(mix.map_or(0., |m| m.pitch_semitones));
            let stretch_mode = project
                .clip_warp_spec(clip.id)
                .map_or_else(|| "Elastic · Mono".to_owned(), |w| format!("{:?}", w.mode));
            clips.push(ClipVm {
                id: clip.id.0,
                track_id: clip.track.0,
                title,
                kind: ClipKindVm::Audio,
                start_tick: clip.start.0 as f64,
                length_ticks: len,
                hue,
                custom_color: clip_custom,
                muted: mix.is_some_and(|m| m.muted),
                fade_in_ticks: mix.map_or(0.0, |m| m.fade_in_ticks.0 as f64),
                fade_out_ticks: mix.map_or(0.0, |m| m.fade_out_ticks.0 as f64),
                loop_length_ticks: mix.and_then(|m| m.loop_length_ticks).map(|t| t.0),
                loop_bars: mix
                    .and_then(|m| m.loop_length_ticks)
                    .map_or((len / vm.bar_ticks()) as f32, |lt| {
                        (lt.0 as f64 / vm.bar_ticks()) as f32
                    }),
                gain_db: mix.map_or(0.0, |m| m.gain_db),
                transpose,
                fine_pitch_cents,
                audio_trim: Some(super::AudioTrimVm::from_project(
                    project,
                    *clip,
                    pin_end,
                    &mut trim_clocks,
                )),
                source_offset_ticks: clip.source_offset,
                source_rate_hz: project
                    .assets()
                    .get(&clip.asset)
                    .map_or(0, |asset| asset.sample_rate),
                loop_enabled: mix.is_some_and(|m| m.loop_enabled),
                stretch_mode,
                peaks: Vec::new(),
                mini_notes: Vec::new(),
            });
        }
        for nc in project.note_clips().values() {
            let track_vm = tracks.iter().find(|t| t.id == nc.track.0);
            let hue = track_vm.map_or(ClipHue::Ochre, |t| t.hue);
            let title = track_vm
                .map(|t| t.name.clone())
                .unwrap_or_else(|| format!("MIDI {}", nc.id.0));
            let len = (nc.length.0 as f64).max(1.0);
            let mix = project.clip_mix_props(nc.id);
            let clip_custom = project
                .clip_color(nc.id)
                .map(|[r, g, b, a]| Color::rgba(r, g, b, a))
                .or_else(|| track_vm.and_then(|t| t.custom_color));
            let mini_notes = nc
                .notes()
                .iter()
                .map(|n| MiniMidiNote {
                    start_norm: (n.start.0 as f64 / len) as f32,
                    len_norm: (n.length.0 as f64 / len) as f32,
                    pitch_norm: ((n.key as f32 - 36.0) / 48.0).clamp(0.0, 1.0),
                })
                .collect();
            clips.push(ClipVm {
                id: nc.id.0,
                track_id: nc.track.0,
                title,
                kind: ClipKindVm::Midi,
                start_tick: nc.start.0 as f64,
                length_ticks: len,
                hue,
                custom_color: clip_custom,
                muted: false,
                fade_in_ticks: mix.map_or(0.0, |m| m.fade_in_ticks.0 as f64),
                fade_out_ticks: mix.map_or(0.0, |m| m.fade_out_ticks.0 as f64),
                loop_length_ticks: mix.and_then(|m| m.loop_length_ticks).map(|t| t.0),
                loop_bars: mix
                    .and_then(|m| m.loop_length_ticks)
                    .map_or((len / vm.bar_ticks()) as f32, |lt| {
                        (lt.0 as f64 / vm.bar_ticks()) as f32
                    }),
                gain_db: mix.map_or(0.0, |m| m.gain_db),
                transpose: mix.map_or(0, |m| m.pitch_semitones.round() as i32),
                fine_pitch_cents: 0,
                audio_trim: None,
                source_offset_ticks: 0,
                source_rate_hz: 0,
                loop_enabled: mix.is_some_and(|m| m.loop_enabled),
                stretch_mode: String::new(),
                peaks: Vec::new(),
                mini_notes,
            });
        }
        vm.selected_track_id = tracks
            .iter()
            .find(|t| t.kind != TrackKindVm::Master)
            .or_else(|| tracks.first())
            .map_or(0, |t| t.id);
        vm.selected_clip_id = clips
            .iter()
            .find(|c| c.track_id == vm.selected_track_id)
            .or_else(|| clips.first())
            .map_or(0, |c| c.id);
        vm.tracks = tracks;
        vm.clips = clips;
        vm.launcher = project_launcher_panel(project, &vm);
        vm.reproject_selection(project);
        vm
    }

    pub fn selected_track(&self) -> Option<&TrackVm> {
        self.tracks.iter().find(|t| t.id == self.selected_track_id)
    }

    pub fn piano_roll_track(&self) -> Option<&TrackVm> {
        let clip = self.selected_clip()?;
        self.tracks.iter().find(|t| t.id == clip.track_id)
    }

    pub fn sync_transport_loop(&mut self, project: &Project, enabled: bool) {
        let range = project.loop_range();
        self.loop_enabled = enabled && range.is_some();
        self.loop_start_tick = range.map_or(0., |r| r.start.0 as f64);
        self.loop_end_tick = range.map_or(0., |r| r.end.0 as f64);
    }

    pub(crate) fn clip_path<'a>(&'a self, clip: &'a ClipVm) -> (&'a str, &'a str) {
        let kind = if clip.kind == ClipKindVm::Audio {
            "音频片段"
        } else {
            "MIDI 片段"
        };
        let name = clip.title.trim();
        let track = self
            .tracks
            .iter()
            .find(|t| t.id == clip.track_id)
            .map(|t| t.name.trim())
            .filter(|s| !s.is_empty() && *s != name);
        (
            track.unwrap_or(kind),
            if name.is_empty() { "未命名" } else { name },
        )
    }

    pub fn selected_clip(&self) -> Option<&ClipVm> {
        self.clips.iter().find(|c| c.id == self.selected_clip_id)
    }

    pub(crate) fn comp_reference_clip(&self) -> Option<&ClipVm> {
        let on_track =
            |c: &&ClipVm| c.track_id == self.selected_track_id && c.kind == ClipKindVm::Audio;
        self.selected_clip()
            .filter(on_track)
            .or_else(|| {
                self.comp_takes
                    .iter()
                    .filter_map(|t| t.source_clip_id)
                    .find_map(|id| self.clips.iter().find(|c| c.id == id).filter(on_track))
            })
            .or_else(|| self.clips.iter().find(on_track))
    }

    pub(crate) fn select_comp_clip(&mut self) {
        let ms_per_tick = 60_000.0 / (self.bpm.max(20.0) * PPQ);
        let (id, gain, fade_in, fade_out) =
            self.comp_reference_clip()
                .map_or((0, 0.0, 0.0, 0.0), |clip| {
                    (
                        clip.id,
                        clip.gain_db,
                        clip.fade_in_ticks,
                        clip.fade_out_ticks,
                    )
                });
        self.comp_clip_gain_db = gain;
        self.comp_fade_in_ms = (fade_in * ms_per_tick) as f32;
        self.comp_fade_out_ms = (fade_out * ms_per_tick) as f32;
        if self.selected_clip_id != id {
            self.selected_note_ids.clear();
        }
        self.selected_clip_id = id;
        self.selected_clip_ids.clear();
        if id != 0 {
            self.selected_clip_ids.push(id);
        }
        self.selected_track_ids.clear();
        if self.selected_track_id != 0 {
            self.selected_track_ids.push(self.selected_track_id);
        }
    }

    pub(crate) fn clip_edit_target(&self) -> Option<&ClipVm> {
        if self.view_mode == ViewMode::Comp {
            self.comp_reference_clip()
        } else {
            self.selected_clip()
        }
    }

    pub fn selected_device(&self) -> Option<&DeviceVm> {
        self.devices
            .iter()
            .find(|d| d.id == self.selected_device_id)
    }

    pub fn track_color(&self, track_id: u64, theme: ThemeId) -> Color {
        self.tracks
            .iter()
            .find(|t| t.id == track_id)
            .map_or(ClipHue::Ochre.color(theme), |t| {
                t.custom_color.unwrap_or_else(|| t.hue.color(theme))
            })
    }

    pub fn beat_ticks(&self) -> f64 {
        PPQ * 4.0 / f64::from(self.meter_den.max(1))
    }

    pub fn bar_ticks(&self) -> f64 {
        self.beat_ticks() * f64::from(self.meter_num.max(1))
    }

    pub fn format_playhead_bar_beat(&self) -> String {
        let (bar, beat, sub) = self
            .measure_at(self.playhead_tick)
            .position(self.playhead_tick);
        format!("{bar}.{beat}.{sub}")
    }
}
