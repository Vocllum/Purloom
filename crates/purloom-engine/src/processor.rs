use std::f32::consts::FRAC_PI_4;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rtrb::{Consumer, Producer, PushError};

use crate::arm::{all_notes_off, Arm};
use crate::bus;
use crate::cue::{CuePlan, MonitorBuffers};
use crate::dsp_probe::{
    DspProbeConsumer, DspProbePacket, DspProbeProducer, DspProbeRing, DSP_PROBE_SPECTRUM_BANDS,
};
use crate::graph::{GraphPlan, GraphStats, LaneTable, RestartKind, RunAt};
use crate::launcher::{LaunchTiming, LauncherAction};
use crate::live::{LiveEvent, LiveState};
use crate::midi::MonitorEvent;
use crate::monitor_click::MonitorClick;
use crate::plan::{
    BusMixRoute, CompiledSend, LaneSlot, MixDest, MixPlan, MixSendTap, PlanBus, MAX_PLAN_FRAMES,
    MIX_BLOCK_FRAMES,
};
use crate::plugin_node::HostedPluginSlot;
use crate::scheduler::ParallelMixWorkspace;
use crate::transport::Transport;
use crate::voice::{NoteOn, Voice};
use crate::warp_player::{WarpSource, WarpedAudioPlayer};
use crate::{BusMix, EngineConfig, RenderPlan};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LoopRange {
    pub(crate) start: i64,
    pub(crate) end: i64,
}

pub(crate) enum Retired {
    Plan(Box<RenderPlan>),
    Bus(Box<PlanBus>),
    Events(Box<crate::hosted_notes::EventSwap>),
    Lanes(Option<Box<LaneTable>>),
    Plugins(Vec<HostedPluginSlot>),
}

pub(crate) enum Command {
    Play,
    Stop,
    Seek(i64),
    Loop(Option<LoopRange>),
    Arm(Option<u64>, u64),
    Launcher(LauncherAction, LaunchTiming),
    Swap(Box<RenderPlan>),
    Bus(Box<PlanBus>),
    BusTarget {
        id: u64,
        target: [f32; 2],
    },
    BusMix {
        id: u64,
        mix: BusMix,
    },
    Events {
        bus: u64,
        table: Box<crate::hosted_notes::EventSwap>,
    },
    Lanes {
        bus: u64,
        slot: LaneSlot,
        table: Box<LaneTable>,
    },
    BusPlugins {
        bus: u64,
        slots: Vec<HostedPluginSlot>,
    },
}

/// Integer counters kept on the audio thread, for tests and export reports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProcessStats {
    pub sanitized: u64,
    pub lookups: u64,
    pub max_active: u32,
    pub feed_steps: u64,
    pub feed_dropped: u64,
    pub stale_bus_swaps: u64,
    pub staged_lost: u64,
    pub release_steps: u64,
}

pub struct Processor {
    plan: Box<RenderPlan>,
    commands: Consumer<Command>,
    retired: Producer<Retired>,
    retired_audio: Producer<bus::clip_switch::RetiredAudio>,
    audio_tails: bool,
    fading_audio: Arc<AtomicBool>,
    voices: Vec<Voice>,
    live: LiveState,
    midi_fallback: bool,
    monitor_click: MonitorClick,
    click_priming: u32,
    click_gain: f32,
    metronome_enabled: bool,
    arm: Arm,
    arm_route: u64,
    scratch_left: Vec<f32>,
    scratch_right: Vec<f32>,
    fade_frames: u32,
    stats: ProcessStats,
    notes_started: u64,
    position: i64,
    grid: i64,
    launcher_frame: i64,
    launcher_start: Option<LauncherAction>,
    rendered: i64,
    restart: RestartKind,
    playing: bool,
    looping: Option<LoopRange>,
    parallel: Option<ParallelMixWorkspace>,
    sample_rate: u32,
    dsp_probe: Option<DspProbeProducer>,
    spectrum_probe: MasterSpectrumProbe,
}

impl Processor {
    pub(crate) fn new(
        config: EngineConfig,
        plan: Box<RenderPlan>,
        commands: Consumer<Command>,
        retired: Producer<Retired>,
        retired_audio: Producer<bus::clip_switch::RetiredAudio>,
        fading_audio: Arc<AtomicBool>,
    ) -> Self {
        let parallel = (config.dag_workers > 1).then(|| {
            ParallelMixWorkspace::new(config.dag_workers, plan.buses.len(), config.scratch_frames)
        });
        Self {
            plan,
            commands,
            retired,
            retired_audio,
            audio_tails: false,
            fading_audio,
            voices: (0..config.voices)
                .map(|_| Voice::new(config.sample_rate))
                .collect(),
            live: LiveState::new(config.live),
            midi_fallback: true,
            monitor_click: MonitorClick::new(config.sample_rate),
            click_priming: 0,
            click_gain: 0.0,
            metronome_enabled: false,
            arm: Arm::new(),
            arm_route: 0,
            scratch_left: vec![0.0; config.scratch_frames],
            scratch_right: vec![0.0; config.scratch_frames],
            fade_frames: config.sample_rate.saturating_add(50) / 100,
            stats: ProcessStats::default(),
            notes_started: 0,
            position: 0,
            grid: 0,
            launcher_frame: 0,
            launcher_start: None,
            rendered: 0,
            restart: RestartKind::None,
            playing: false,
            looping: None,
            parallel,
            sample_rate: config.sample_rate,
            dsp_probe: None,
            spectrum_probe: MasterSpectrumProbe::new(config.sample_rate),
        }
    }

    /// Attaches a bounded lock-free RT-to-UI DSP probe producer; call before real-time rendering.
    pub fn with_dsp_probe(mut self, probe: DspProbeProducer) -> Self {
        self.dsp_probe = Some(probe);
        self
    }

    /// Replaces or detaches the RT-to-UI DSP probe producer.
    pub fn set_dsp_probe(&mut self, probe: Option<DspProbeProducer>) {
        self.dsp_probe = probe;
    }

    /// Allocates and attaches a bounded [`DspProbeRing`] of `capacity` packets, returning the UI consumer.
    pub fn attach_dsp_probe_ring(&mut self, capacity: usize) -> DspProbeConsumer {
        let (producer, consumer) = DspProbeRing::new(capacity);
        self.dsp_probe = Some(producer);
        consumer
    }

    /// Detaches and returns the current DSP probe producer, if any.
    pub fn take_dsp_probe(&mut self) -> Option<DspProbeProducer> {
        self.dsp_probe.take()
    }

    pub fn has_dsp_probe(&self) -> bool {
        self.dsp_probe.is_some()
    }

    pub fn dsp_probe_mut(&mut self) -> Option<&mut DspProbeProducer> {
        self.dsp_probe.as_mut()
    }

    /// Pushes a single DSP telemetry packet onto the attached ring without allocating or blocking.
    pub fn push_dsp_probe(&mut self, packet: DspProbePacket) -> bool {
        self.dsp_probe
            .as_mut()
            .is_some_and(|probe| probe.push_drop_oldest(packet))
    }

    /// Configures the DAG worker thread count (`1` runs inline; `> 1` pre-spawns a fixed pool).
    ///
    /// Call before real-time processing; changing worker count reallocates the worker pool.
    pub fn set_worker_threads(&mut self, workers: usize) {
        if workers <= 1 {
            self.parallel = None;
        } else {
            self.parallel = Some(ParallelMixWorkspace::new(
                workers,
                self.plan.buses.len(),
                self.scratch_left.len(),
            ));
        }
    }

    pub fn with_worker_threads(mut self, workers: usize) -> Self {
        self.set_worker_threads(workers);
        self
    }

    pub fn worker_threads(&self) -> usize {
        self.parallel
            .as_ref()
            .map_or(1, ParallelMixWorkspace::worker_count)
    }

    pub fn position(&self) -> i64 {
        self.position
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn active_voices(&self) -> usize {
        self.voices.iter().filter(|voice| voice.is_active()).count()
    }

    pub fn notes_started(&self) -> u64 {
        self.notes_started
    }

    pub fn stats(&self) -> ProcessStats {
        ProcessStats {
            sanitized: self.stats.sanitized.saturating_add(healed(&self.plan)),
            ..self.stats
        }
    }

    pub fn graph_stats(&self, bus: u64) -> Option<GraphStats> {
        let found = self.plan.buses.get(find_bus(&self.plan, bus)?)?;
        found.graph.as_deref().map(GraphPlan::stats)
    }

    pub(crate) fn disable_midi_fallback(&mut self) {
        self.midi_fallback = false;
    }

    pub(crate) fn monitor_latency_frames(&self) -> u32 {
        self.plan.delay_plan.total_latency_frames
    }

    fn reset_click(&mut self) {
        self.monitor_click.reset();
        // RT: mask old samples until overwritten, without clearing a multi-MiB ring.
        self.click_priming = self.monitor_latency_frames();
    }

    pub(crate) fn set_metronome(&mut self, enabled: bool, gain: f32) {
        let enabled = enabled && self.plan.monitor_click_available();
        self.click_gain = gain;
        self.monitor_click
            .set_gain(if self.plan.click_delay.is_some() {
                1.0
            } else {
                gain
            });
        if self.metronome_enabled != enabled {
            self.reset_click();
            self.metronome_enabled = enabled;
        }
    }

    fn render_click(&mut self, stereo: &mut [f32]) {
        let Some(grid) = &self.plan.launcher_grid else {
            return;
        };
        self.monitor_click.mix(grid, self.position, stereo);
        if let Some(delay) = self.plan.click_delay.as_mut() {
            for frame in stereo.chunks_exact_mut(2) {
                let [left, right] = delay.process_sample(frame[0], frame[1]);
                if self.click_priming > 0 {
                    self.click_priming -= 1;
                    frame.fill(0.0);
                } else {
                    frame[0] = left * self.click_gain;
                    frame[1] = right * self.click_gain;
                }
            }
        }
    }

    pub(crate) fn needs_cue_render(&self) -> bool {
        (self.metronome_enabled && self.plan.launcher_grid.is_some())
            || self.cue_plan().is_some_and(CuePlan::has_cued_tracks)
    }

    pub(crate) fn cue_plan(&self) -> Option<&CuePlan> {
        self.plan.cue_plan.as_ref()
    }

    /// Overwrites `out` with interleaved stereo frames after applying the commands visible at entry.
    pub fn process(&mut self, out: &mut [f32]) {
        self.process_with(out, &[]);
    }

    /// Like `process`, applying each live event at its frame offset in `out`, in list order; offsets past the end apply after the last frame.
    pub fn process_with(&mut self, out: &mut [f32], events: &[(usize, LiveEvent)]) {
        self.apply_commands();
        self.render::<false>(out, events);
    }

    /// Processes the engine plan and mixes active real-time [`WarpedAudioPlayer`] streams into `out`.
    pub fn process_with_warped<S: WarpSource>(
        &mut self,
        out: &mut [f32],
        warped: &mut [&mut WarpedAudioPlayer<S>],
    ) {
        self.process(out);
        if self.playing {
            for player in warped.iter_mut() {
                player.render_add_interleaved(out);
            }
            sanitise(out, &mut self.stats);
        }
    }

    pub(crate) fn clear_bus_peaks(&mut self) {
        for state in &mut self.plan.bus_runtime.state {
            state.peaks = [0.0; 2];
        }
    }

    pub(crate) fn publish_bus_peaks(&mut self) {
        let runtime = &mut self.plan.bus_runtime;
        if let Some(writer) = runtime.peaks.as_mut() {
            writer.publish(runtime.state.iter().map(|state| state.peaks));
        }
    }

    pub(crate) fn render<const METER: bool>(
        &mut self,
        out: &mut [f32],
        events: &[(usize, LiveEvent)],
    ) {
        self.render_with_cue::<METER>(out, None, events);
    }

    pub(crate) fn render_with_cue<const METER: bool>(
        &mut self,
        out: &mut [f32],
        mut monitors: Option<MonitorBuffers<'_>>,
        events: &[(usize, impl Copy + Into<MonitorEvent>)],
    ) {
        // Real-time: no allocation, locks or frees. Each span consumes frames and each event is applied once.
        let _denormal = purloom_dsp::DenormalGuard::enter();
        if let Some(action) = self.launcher_start.take() {
            self.schedule_launcher(action, LaunchTiming::Immediate);
        }
        out.fill(0.0);
        if let Some(monitor) = monitors.as_mut() {
            monitor.cue.fill(0.0);
            monitor.click.fill(0.0);
        }
        let frames = out.len() / 2;
        let mut done = 0;
        let mut pending = events;
        while done < frames {
            while let Some((&(offset, event), rest)) = pending.split_first() {
                if offset > done {
                    break;
                }
                self.apply_input(event.into());
                pending = rest;
            }
            let mut limit = (frames - done).min(self.scratch_left.len());
            if self.plan.mix_plan.is_some() {
                limit = limit.min(MIX_BLOCK_FRAMES);
            }
            if let Some(&(offset, _)) = pending.first() {
                limit = limit.min(offset - done);
            }
            if self.arm.take_wait() {
                limit = 1;
            }
            self.apply_launcher_boundaries();
            let span = if self.playing {
                self.trigger_due_notes();
                self.frames_until_next_event(limit)
            } else {
                limit
            };
            if self.arm.keys.pending() {
                self.stage_live_expression(span);
            }
            let block = &mut out[done * 2..(done + span) * 2];
            for voice in self.voices.iter_mut().filter(|voice| voice.is_active()) {
                voice.render(block);
            }
            let monitor = monitors
                .as_mut()
                .map(|output| output.slice(done..done + span));
            if let Some(monitor) = monitor {
                self.mix_buses_with_cue::<METER>(block, Some(monitor.cue));
                if self.playing && self.metronome_enabled {
                    self.render_click(monitor.click);
                }
            } else {
                self.mix_buses_with_cue::<METER>(block, None);
            }
            sanitise(block, &mut self.stats);
            done += span;
            self.grid = self.grid.saturating_add(span as i64);
            self.rendered = self.rendered.saturating_add(span as i64);
            if self.playing {
                self.launcher_frame = self.launcher_frame.saturating_add(span as i64);
                self.advance(span);
            }
        }
        for &(_, event) in pending {
            self.apply_input(event.into());
        }
        if frames > 0 {
            if let Some(probe) = self.dsp_probe.as_mut() {
                let stereo = &out[..frames * 2];
                probe.push_master_pcm(stereo, self.sample_rate);
                self.spectrum_probe.process_interleaved(stereo, probe);
                for bus in self.plan.buses.iter() {
                    for (tap, gr_db) in bus.compressor_samples() {
                        probe.push_compressor_gr_for(
                            bus.id,
                            tap.device_idx,
                            Some(tap.device_id),
                            gr_db,
                            0.0,
                        );
                    }
                }
            }
        }
        if self.audio_tails {
            self.audio_tails = false;
            for bus in self.plan.buses.iter_mut() {
                self.audio_tails |= bus::clip_switch::retire_finished(bus, &mut self.retired_audio);
            }
            if !self.audio_tails {
                self.fading_audio.store(false, Ordering::Release);
            }
        }
    }

    fn mix_buses_with_cue<const METER: bool>(
        &mut self,
        block: &mut [f32],
        cue_out: Option<&mut [f32]>,
    ) {
        let frames = block.len() / 2;
        let anchor_end = self.anchor_end();
        let restart_kind = std::mem::replace(&mut self.restart, RestartKind::None);
        let restart = restart_kind != RestartKind::None;
        if self.plan.mix_plan.is_none() {
            let plan = &mut *self.plan;
            let at = RunAt {
                frame: self.grid,
                timeline: self.position,
                playing: self.playing,
                restart,
                anchor_end,
                beats: &plan.beats,
            };
            let time = bus::BusAt {
                run: at,
                restart: restart_kind,
                launcher_frame: self.launcher_frame,
                rendered: self.rendered,
            };
            if let Some(ws) = self.parallel.as_mut().filter(|_| plan.buses.len() > 1) {
                let stats_out = &mut self.stats;
                ws.run_flat_buses(
                    &mut plan.buses,
                    &mut plan.bus_runtime.state,
                    frames,
                    |bus, left, right, local_stats| {
                        bus::render_pre_fader(bus, time, left, right, &[], &[], None, local_stats);
                    },
                    |bus, state, left, right, local_stats| {
                        merge_stats(stats_out, local_stats);
                        bus::accumulate_bus::<METER>(bus, state, &time, block, left, right);
                    },
                );
                return;
            }
            let left = &mut self.scratch_left[..frames];
            let right = &mut self.scratch_right[..frames];
            for (bus, state) in plan.buses.iter_mut().zip(plan.bus_runtime.state.iter_mut()) {
                bus::render::<METER>(bus, state, time, block, left, right, &mut self.stats);
            }
            return;
        }

        let RenderPlan {
            buses,
            bus_runtime,
            beats,
            cue_plan,
            mix_plan,
            ..
        } = &mut *self.plan;
        let Some(mix) = mix_plan.as_deref_mut() else {
            return;
        };
        let at = RunAt {
            frame: self.grid,
            timeline: self.position,
            playing: self.playing,
            restart,
            anchor_end,
            beats,
        };
        let time = bus::BusAt {
            run: at,
            restart: restart_kind,
            launcher_frame: self.launcher_frame,
            rendered: self.rendered,
        };
        let left = &mut self.scratch_left[..frames];
        let right = &mut self.scratch_right[..frames];
        for buf in mix.accum_left.iter_mut() {
            if let Some(slice) = buf.get_mut(..frames) {
                slice.fill(0.0);
            }
        }
        for buf in mix.accum_right.iter_mut() {
            if let Some(slice) = buf.get_mut(..frames) {
                slice.fill(0.0);
            }
        }
        for buf in mix.sc_left.iter_mut() {
            if let Some(slice) = buf.get_mut(..frames) {
                slice.fill(0.0);
            }
        }
        for buf in mix.sc_right.iter_mut() {
            if let Some(slice) = buf.get_mut(..frames) {
                slice.fill(0.0);
            }
        }
        let cue_out = cue_out.filter(|_| cue_plan.as_ref().is_some_and(CuePlan::has_cued_tracks));
        let has_cue_out = cue_out.is_some();
        if has_cue_out {
            mix.cue_left[..frames].fill(0.0);
            mix.cue_right[..frames].fill(0.0);
        }

        let MixPlan {
            dag_levels,
            routes,
            accum_left,
            accum_right,
            sc_left,
            sc_right,
            post_left,
            post_right,
            cue_left,
            cue_right,
            any_solo,
            ..
        } = &mut *mix;
        let any_solo_val = *any_solo;

        for wave in dag_levels.waves() {
            if let Some(ws) = self.parallel.as_mut().filter(|_| wave.len() > 1) {
                let stats_out = &mut self.stats;
                ws.run_mix_wave(
                    wave,
                    buses,
                    &mut bus_runtime.state,
                    routes,
                    accum_left,
                    accum_right,
                    sc_left,
                    sc_right,
                    frames,
                    |idx,
                     bus,
                     state,
                     route,
                     accum_l_ro,
                     accum_r_ro,
                     sc_l_ro,
                     sc_r_ro,
                     pre_l,
                     pre_r,
                     post_l,
                     post_r,
                     local_stats| {
                        if restart_kind == RestartKind::Seek {
                            if let Some(d) = route.root_delay.as_mut() {
                                d.reset();
                            }
                        }
                        let in_l = accum_l_ro
                            .get(idx)
                            .and_then(|b| b.get(..frames))
                            .unwrap_or(&[]);
                        let in_r = accum_r_ro
                            .get(idx)
                            .and_then(|b| b.get(..frames))
                            .unwrap_or(&[]);
                        let sc_in = match (
                            sc_l_ro.get(idx).and_then(|b| b.get(..frames)),
                            sc_r_ro.get(idx).and_then(|b| b.get(..frames)),
                        ) {
                            (Some(sl), Some(sr)) if !sl.is_empty() && !sr.is_empty() => {
                                Some((sl, sr))
                            }
                            _ => None,
                        };
                        bus::render_pre_fader_with_sidechain(
                            bus,
                            time,
                            pre_l,
                            pre_r,
                            in_l,
                            in_r,
                            sc_in,
                            route.root_delay.as_mut(),
                            local_stats,
                        );
                        apply_route_fader::<METER>(
                            bus,
                            state,
                            route,
                            any_solo_val,
                            &time,
                            pre_l,
                            pre_r,
                            post_l,
                            post_r,
                        )
                    },
                    |idx,
                     route,
                     accum_l_rw,
                     accum_r_rw,
                     sc_l_rw,
                     sc_r_rw,
                     pre_l,
                     pre_r,
                     post_l,
                     post_r,
                     local_stats,
                     pre_aud,
                     cue_gains| {
                        merge_stats(stats_out, local_stats);
                        route_bus_outputs(
                            idx,
                            route,
                            restart_kind,
                            frames,
                            pre_l,
                            pre_r,
                            post_l,
                            post_r,
                            pre_aud,
                            cue_gains,
                            has_cue_out,
                            cue_plan.as_ref(),
                            accum_l_rw,
                            accum_r_rw,
                            sc_l_rw,
                            sc_r_rw,
                            cue_left,
                            cue_right,
                            block,
                        );
                    },
                );
                continue;
            }

            for &idx in wave.iter() {
                let Some(bus) = buses.get_mut(idx) else {
                    continue;
                };
                let Some(state) = bus_runtime.state.get_mut(idx) else {
                    continue;
                };
                let Some(route) = routes.get_mut(idx) else {
                    continue;
                };
                if restart_kind == RestartKind::Seek {
                    if let Some(d) = route.root_delay.as_mut() {
                        d.reset();
                    }
                }
                let in_l = accum_left
                    .get(idx)
                    .and_then(|b| b.get(..frames))
                    .unwrap_or(&[]);
                let in_r = accum_right
                    .get(idx)
                    .and_then(|b| b.get(..frames))
                    .unwrap_or(&[]);
                let sc_in = match (
                    sc_left.get(idx).and_then(|b| b.get(..frames)),
                    sc_right.get(idx).and_then(|b| b.get(..frames)),
                ) {
                    (Some(sl), Some(sr)) if !sl.is_empty() && !sr.is_empty() => Some((sl, sr)),
                    _ => None,
                };
                bus::render_pre_fader_with_sidechain(
                    bus,
                    time,
                    left,
                    right,
                    in_l,
                    in_r,
                    sc_in,
                    route.root_delay.as_mut(),
                    &mut self.stats,
                );
                let post_l = &mut post_left[..frames];
                let post_r = &mut post_right[..frames];
                let (pre_audible, cue_gains) = apply_route_fader::<METER>(
                    bus,
                    state,
                    route,
                    any_solo_val,
                    &time,
                    left,
                    right,
                    post_l,
                    post_r,
                );
                route_bus_outputs(
                    idx,
                    route,
                    restart_kind,
                    frames,
                    left,
                    right,
                    post_l,
                    post_r,
                    pre_audible,
                    cue_gains,
                    has_cue_out,
                    cue_plan.as_ref(),
                    accum_left,
                    accum_right,
                    sc_left,
                    sc_right,
                    cue_left,
                    cue_right,
                    block,
                );
            }
        }

        if let Some(cue) = cue_out {
            for (frame, (&cl, &cr)) in cue
                .chunks_exact_mut(2)
                .zip(cue_left[..frames].iter().zip(cue_right[..frames].iter()))
            {
                frame[0] = cl;
                frame[1] = cr;
            }
        }
    }

    fn anchor_end(&self) -> i64 {
        match self.looping {
            Some(range) if self.playing && self.position < range.end => {
                self.grid.saturating_add(range.end - self.position)
            }
            _ => i64::MAX,
        }
    }

    /// Applies a transport change at once; a seek target is held to 0..=2^40 frames.
    pub fn apply_transport(&mut self, request: Transport) {
        self.reset_click();
        match request {
            Transport::Play => {
                self.playing = true;
                self.rewind_cursors();
                for bus in self.plan.buses.iter_mut() {
                    bus::sync_warps_play(bus, self.position);
                }
                self.release_graphs(false);
                self.anchor(RestartKind::Seek);
            }
            Transport::Stop => {
                self.playing = false;
                self.reset_launchers();
                for bus in self.plan.buses.iter_mut() {
                    bus::sync_warps_stop(bus);
                }
                self.release_all();
                self.release_graphs(false);
            }
            Transport::Seek(frame) => {
                self.position = frame.clamp(0, MAX_PLAN_FRAMES);
                self.reset_launchers();
                self.rewind_cursors();
                for bus in self.plan.buses.iter_mut() {
                    bus::sync_warps_seek(bus, self.position);
                }
                self.release_all();
                self.release_graphs(false);
                self.anchor(RestartKind::Seek);
            }
        }
    }

    pub(crate) fn start_launcher(&mut self, frame: i64, action: LauncherAction) {
        self.apply_transport(Transport::Seek(frame));
        self.apply_transport(Transport::Play);
        self.launcher_start = Some(action);
    }

    pub(crate) fn launcher_start_pending(&self) -> bool {
        self.launcher_start.is_some()
    }

    pub(crate) fn apply_commands(&mut self) {
        // Real-time: snapshot the readable count once. Producer refills cannot extend this batch.
        // Replaced plans, buses and tables move to the retire queue for control-thread reclamation.
        // Each swap may adopt graph state, move up to EVENT_CAP_GLOBAL staged events and release
        // voice slots and port events, each reading at most EVENT_CAP_GLOBAL table events.
        let mut swapped = false;
        for _ in 0..self.commands.slots() {
            if swapped && matches!(self.commands.peek(), Ok(Command::Swap(_))) {
                break;
            }
            let Ok(command) = self.commands.pop() else {
                break;
            };
            match command {
                Command::Play => self.apply_transport(Transport::Play),
                Command::Stop => self.apply_transport(Transport::Stop),
                Command::Seek(frame) => self.apply_transport(Transport::Seek(frame)),
                Command::Loop(range) => {
                    self.looping = range;
                    for bus in self.plan.buses.iter_mut() {
                        bus::sync_warps_seek(bus, self.position);
                    }
                }
                Command::Arm(bus, route) => {
                    self.arm_bus(bus);
                    self.arm_route = route;
                }
                Command::Launcher(action, timing) => self.schedule_launcher(action, timing),
                Command::Swap(mut plan) => {
                    swapped = true;
                    let steps = &mut self.stats.release_steps;
                    let positions = (self.position, self.launcher_frame, self.playing);
                    let carried =
                        plan.inherit_from(&mut self.plan, self.fade_frames, positions, steps);
                    let keep_click = self.plan.monitor_click_available()
                        && plan.monitor_click_available()
                        && self.monitor_latency_frames() == plan.delay_plan.total_latency_frames;
                    if keep_click {
                        // RT: carry the fixed tap and its pending audio, retire all other storage with the old plan.
                        std::mem::swap(&mut self.plan.click_delay, &mut plan.click_delay);
                    }
                    let replaced = std::mem::replace(&mut self.plan, plan);
                    if keep_click {
                        self.monitor_click.grid_changed();
                    } else {
                        self.reset_click();
                    }
                    let lost = healed(&replaced).saturating_sub(carried.healed);
                    self.count_lost(lost, carried.staged_lost);
                    self.rewind_cursors();
                    self.track_audio_releases();
                    self.retire(Retired::Plan(replaced));
                }
                Command::Bus(mut bus) => {
                    let steps = &mut self.stats.release_steps;
                    match self.plan.exchange_bus(
                        &mut bus,
                        self.fade_frames,
                        (self.position, self.launcher_frame, self.playing),
                        steps,
                    ) {
                        Some(carried) => {
                            let lost = bus.sanitized().saturating_sub(carried.healed);
                            self.count_lost(lost, carried.staged_lost);
                        }
                        None => self.count_stale(),
                    }
                    self.track_audio_releases();
                    self.retire(Retired::Bus(bus));
                }
                Command::BusTarget { id, target } => {
                    if !self.plan.retarget_bus(id, target, self.fade_frames) {
                        self.count_stale();
                    }
                }
                Command::BusMix { id, mix } => {
                    let lane_frame = if self.playing {
                        self.position.saturating_add(bus::control_period_frames(
                            self.grid,
                            self.anchor_end(),
                        ))
                    } else {
                        self.position
                    };
                    if !self.plan.set_bus_mix(id, mix, lane_frame, self.fade_frames) {
                        self.count_stale();
                    }
                }
                Command::Events { bus, mut table } => {
                    let steps = &mut self.stats.release_steps;
                    if !self
                        .plan
                        .exchange_events(bus, &mut table, self.position, steps)
                    {
                        self.count_stale();
                    }
                    self.retire(Retired::Events(table));
                }
                Command::Lanes { bus, slot, table } => {
                    let (replaced, found) = self.plan.exchange_lane(bus, slot, table);
                    if !found {
                        self.count_stale();
                    }
                    self.retire(Retired::Lanes(replaced));
                }
                Command::BusPlugins { bus, mut slots } => {
                    if !self.plan.exchange_plugins(bus, &mut slots) {
                        self.count_stale();
                    }
                    self.retire(Retired::Plugins(slots));
                }
            }
        }
    }

    fn track_audio_releases(&mut self) {
        // RT: publish before returning the old plan, clear only after all carried PCM has been queued.
        self.fading_audio.store(true, Ordering::Release);
        self.audio_tails = true;
    }

    fn retire(&mut self, item: Retired) {
        if let Err(PushError::Full(item)) = self.retired.push(item) {
            // Real-time: never free on the audio thread. Engine admits at most as many retired
            // items as the retire queue holds, so this branch only guards that bound.
            std::mem::forget(item);
        }
    }

    fn count_stale(&mut self) {
        self.stats.stale_bus_swaps = self.stats.stale_bus_swaps.saturating_add(1);
    }

    fn count_lost(&mut self, sanitized: u64, staged: u64) {
        self.stats.sanitized = self.stats.sanitized.saturating_add(sanitized);
        self.stats.staged_lost = self.stats.staged_lost.saturating_add(staged);
    }

    fn advance(&mut self, frames: usize) {
        let was_before_end = self.looping.is_some_and(|range| self.position < range.end);
        self.position += frames as i64;
        if let Some(range) = self.looping {
            if was_before_end && self.position >= range.end {
                let len = (range.end - range.start).max(1);
                let overshoot = (self.position - range.end).rem_euclid(len);
                self.position = range.start + overshoot;
                self.rewind_cursors();
                for bus in self.plan.buses.iter_mut() {
                    bus::sync_warps_seek(bus, self.position);
                }
                self.release_graphs(true);
                self.anchor(RestartKind::LoopWrap);
            }
        }
    }

    fn rewind_cursors(&mut self) {
        let position = self.position;
        let plan = &mut *self.plan;
        for (track, cursor) in plan.tracks.iter().zip(plan.cursors.iter_mut()) {
            *cursor = track.notes.partition_point(|note| note.start < position);
        }
    }

    fn release_all(&mut self) {
        for voice in &mut self.voices {
            voice.release();
        }
    }

    fn reset_launchers(&mut self) {
        self.launcher_start = None;
        for bus in self.plan.buses.iter_mut() {
            bus.launcher.reset(self.launcher_frame);
        }
    }

    fn schedule_launcher(&mut self, action: LauncherAction, timing: LaunchTiming) {
        let Some(grid) = self.plan.launcher_grid.as_ref() else {
            return;
        };
        let delay = if self.playing && !timing.is_immediate() {
            let boundary = grid.next_boundary(self.position, timing);
            let boundary = self
                .looping
                .filter(|range| self.position < range.end)
                .map_or(boundary, |range| range.end.min(boundary));
            boundary.saturating_sub(self.position).max(1)
        } else {
            0
        };
        let at = self.launcher_frame.saturating_add(delay);
        for bus in self.plan.buses.iter_mut() {
            if let Some(target) = bus.launcher.target(bus.id, action) {
                bus.launcher.schedule(at, target);
            }
        }
    }

    fn apply_launcher_boundaries(&mut self) {
        if self.plan.launcher_grid.is_none() {
            return;
        }
        let clocks = (self.launcher_frame, self.rendered, self.grid);
        for bus in self.plan.buses.iter_mut() {
            if bus.launcher.boundary(clocks, self.playing) {
                bus::release_clip_notes(bus);
            }
        }
    }

    fn release_graphs(&mut self, arranger_only: bool) {
        for bus in self.plan.buses.iter_mut() {
            if arranger_only && !bus.launcher.is_arranger() {
                continue;
            }
            if let Some(graph) = bus.graph.as_deref_mut() {
                graph.release_all();
                all_notes_off(bus);
            } else if bus.hosts_notes() {
                all_notes_off(bus);
            }
        }
    }

    fn anchor(&mut self, kind: RestartKind) {
        self.grid = self.position;
        self.restart = kind;
    }

    fn trigger_due_notes(&mut self) {
        for index in 0..self.plan.tracks.len() {
            while let Some(note) = self.due_note(index) {
                self.plan.cursors[index] += 1;
                self.start_voice(note);
            }
        }
    }

    fn due_note(&self, index: usize) -> Option<NoteOn> {
        let track = &self.plan.tracks[index];
        let note = track.notes.get(self.plan.cursors[index])?;
        if note.start > self.position {
            return None;
        }
        // Equal-power sine pan law.
        let left = ((1.0 - track.pan) * FRAC_PI_4).sin() * track.gain;
        let right = ((1.0 + track.pan) * FRAC_PI_4).sin() * track.gain;
        Some(NoteOn {
            instrument: track.instrument,
            pitch: note.pitch,
            velocity: note.velocity,
            gate: note.length,
            left,
            right,
            key: None,
        })
    }

    fn arm_bus(&mut self, bus: Option<u64>) {
        if self.arm.bus() == bus {
            return;
        }
        if let Some(old) = armed_bus(&mut self.plan, self.arm.bus()) {
            self.arm.release(old);
        }
        self.arm.set(bus);
        if armed_bus(&mut self.plan, bus).is_some() {
            for voice in self.voices.iter_mut().filter(|voice| voice.key().is_some()) {
                voice.release();
            }
        }
    }

    pub(crate) fn routed_midi_bus(&mut self) -> Option<u64> {
        let id = self.arm.bus()?;
        armed_bus(&mut self.plan, Some(id)).map(|_| id)
    }

    pub(crate) fn monitors_expression(&mut self) -> bool {
        armed_bus(&mut self.plan, self.arm.bus()).is_some_and(|bus| bus.graph.is_some())
    }

    fn arm_route_is_live(&self, route: u64) -> bool {
        // A second plan swap can postpone an arm command by one callback. Play new
        // arrivals on the actually audible graph, but never revive an already retired route.
        route.wrapping_sub(self.arm_route) < (1_u64 << 63)
    }

    fn apply_input(&mut self, event: MonitorEvent) {
        match event {
            MonitorEvent::Gate(event) => self.apply_live(event),
            MonitorEvent::RoutedGate {
                gate,
                route,
                disconnect,
            } if self.arm_route_is_live(route) => {
                if disconnect {
                    self.arm.keys.clear_expression();
                }
                self.apply_live(gate);
            }
            MonitorEvent::EmergencyOff => {
                self.arm.keys.clear_expression();
                self.apply_live(LiveEvent::AllSoundOff);
            }
            MonitorEvent::Shape {
                channel,
                change,
                route,
            } if self.arm_route_is_live(route) => self.arm.keys.change(channel, change),
            MonitorEvent::Shape { .. } | MonitorEvent::RoutedGate { .. } => {}
        }
    }

    fn stage_live_expression(&mut self, frames: usize) {
        let Some(bus) = armed_bus(&mut self.plan, self.arm.bus()) else {
            self.arm.keys.reset();
            return;
        };
        let room = bus::expression_room(
            bus,
            self.playing,
            self.position,
            self.launcher_frame,
            frames,
        );
        if let Some(graph) = bus.graph.as_deref_mut() {
            let lost = self.arm.keys.flush(&mut bus.staged, room);
            self.stats.feed_dropped = self.stats.feed_dropped.saturating_add(lost);
            graph.count_dropped(lost);
        } else {
            self.arm.keys.clear_expression();
        }
    }

    fn apply_live(&mut self, event: LiveEvent) {
        if let Some(bus) = armed_bus(&mut self.plan, self.arm.bus()) {
            self.arm.stage(bus, event);
            return;
        }
        if !self.midi_fallback {
            return;
        }
        match event {
            LiveEvent::NoteOn {
                channel,
                pitch,
                velocity,
            } => {
                if let Some(note) = self.live.note(channel, pitch, velocity) {
                    LiveState::retrigger(&mut self.voices, (channel, pitch));
                    self.start_voice(note);
                }
            }
            LiveEvent::NoteOff { channel, pitch } => {
                self.live.note_off(&mut self.voices, channel, pitch);
            }
            LiveEvent::Sustain { channel, down } => {
                self.live.sustain(&mut self.voices, channel, down);
            }
            LiveEvent::AllNotesOff { channel } => {
                self.live.all_notes_off(&mut self.voices, channel);
            }
            LiveEvent::AllSoundOff => self.live.all_sound_off(&mut self.voices),
        }
    }

    fn start_voice(&mut self, note: NoteOn) {
        let index = self
            .voices
            .iter()
            .position(|voice| !voice.is_active())
            .unwrap_or_else(|| self.oldest_voice());
        self.notes_started += 1;
        self.voices[index].start(note, self.notes_started);
    }

    fn oldest_voice(&self) -> usize {
        self.voices
            .iter()
            .enumerate()
            .min_by_key(|(_, voice)| (!voice.is_released(), voice.serial()))
            .map_or(0, |(index, _)| index)
    }

    fn frames_until_next_event(&self, limit: usize) -> usize {
        let mut next = self.position + limit as i64;
        for (track, &cursor) in self.plan.tracks.iter().zip(&self.plan.cursors) {
            if let Some(note) = track.notes.get(cursor) {
                next = next.min(note.start);
            }
        }
        if let Some(range) = self.looping {
            if self.position < range.end {
                next = next.min(range.end);
            }
        }
        let span = (next - self.position).max(1) as usize;
        if self.plan.launcher_grid.is_some() {
            self.plan.buses.iter().fold(span, |limit, bus| {
                bus.launcher.span(self.launcher_frame, limit)
            })
        } else {
            span
        }
    }
}

fn healed(plan: &RenderPlan) -> u64 {
    let buses = plan.buses.iter();
    buses.fold(0, |sum, bus| sum.saturating_add(bus.sanitized()))
}

fn find_bus(plan: &RenderPlan, id: u64) -> Option<usize> {
    let id_at = |&index: &u32| {
        plan.buses
            .get(index as usize)
            .map_or(u64::MAX, |bus| bus.id)
    };
    let at = plan.bus_order.binary_search_by_key(&id, id_at).ok()?;
    plan.bus_order.get(at).map(|&index| index as usize)
}

fn armed_bus(plan: &mut RenderPlan, id: Option<u64>) -> Option<&mut PlanBus> {
    let index = find_bus(plan, id?)?;
    plan.buses
        .get_mut(index)
        .filter(|bus| bus.graph.is_some() || bus.hosts_notes())
}

fn merge_stats(dst: &mut ProcessStats, src: ProcessStats) {
    dst.sanitized = dst.sanitized.saturating_add(src.sanitized);
    dst.lookups = dst.lookups.saturating_add(src.lookups);
    dst.max_active = dst.max_active.max(src.max_active);
    dst.feed_steps = dst.feed_steps.saturating_add(src.feed_steps);
    dst.feed_dropped = dst.feed_dropped.saturating_add(src.feed_dropped);
    dst.stale_bus_swaps = dst.stale_bus_swaps.saturating_add(src.stale_bus_swaps);
    dst.staged_lost = dst.staged_lost.saturating_add(src.staged_lost);
    dst.release_steps = dst.release_steps.saturating_add(src.release_steps);
}

#[allow(clippy::too_many_arguments)]
fn apply_route_fader<const METER: bool>(
    bus: &PlanBus,
    state: &mut bus::BusState,
    route: &mut BusMixRoute,
    any_solo: bool,
    time: &bus::BusAt<'_>,
    pre_l: &[f32],
    pre_r: &[f32],
    post_l: &mut [f32],
    post_r: &mut [f32],
) -> (bool, [f32; 2]) {
    let lane_gate = bus
        .lanes
        .as_ref()
        .is_some_and(|lanes| route.lane_gate(lanes));
    if let Some(safe_state) = route.solo_safe_state.as_mut() {
        if METER {
            safe_state.peaks = [0.0; 2];
        }
        bus::apply_fader_split::<METER>(
            bus,
            safe_state,
            time,
            [post_l, post_r],
            [pre_l, pre_r],
            lane_gate,
        );
        if METER {
            state.peaks = safe_state.peaks;
        }
        let gains = safe_state.current_gains();
        (!route.track_muted, gains)
    } else {
        bus::apply_fader_split::<METER>(
            bus,
            state,
            time,
            [post_l, post_r],
            [pre_l, pre_r],
            lane_gate,
        );
        let gains = state.current_gains();
        (!route.track_muted && (!any_solo || route.soloed), gains)
    }
}

fn mix_send(
    send: &mut CompiledSend,
    src_l: &[f32],
    src_r: &[f32],
    dst_l: &mut [f32],
    dst_r: &mut [f32],
    audible: bool,
) {
    let gain = send.gain.value();
    if gain == send.gain.target() {
        if !audible || gain == 0.0 {
            if let Some(delay) = send.delay.as_mut() {
                for (&l, &r) in src_l.iter().zip(src_r) {
                    let [left, right] = if audible { [l, r] } else { [0.0; 2] };
                    delay.process_sample(left, right);
                }
            }
        } else if let Some(delay) = send.delay.as_mut() {
            delay.process_into_add(src_l, src_r, dst_l, dst_r, gain, gain);
        } else {
            for ((dl, dr), (&sl, &sr)) in dst_l
                .iter_mut()
                .zip(dst_r.iter_mut())
                .zip(src_l.iter().zip(src_r))
            {
                *dl += sl * gain;
                *dr += sr * gain;
            }
        }
        return;
    }
    for ((dl, dr), (&sl, &sr)) in dst_l
        .iter_mut()
        .zip(dst_r.iter_mut())
        .zip(src_l.iter().zip(src_r))
    {
        let gain = send.gain.next_value();
        let mut pair = if audible { [sl, sr] } else { [0.0; 2] };
        if let Some(delay) = send.delay.as_mut() {
            pair = delay.process_sample(pair[0], pair[1]);
        }
        if audible && gain > 0.0 {
            *dl += pair[0] * gain;
            *dr += pair[1] * gain;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn route_bus_outputs(
    idx: usize,
    route: &mut BusMixRoute,
    restart_kind: RestartKind,
    frames: usize,
    pre_l: &[f32],
    pre_r: &[f32],
    post_l: &[f32],
    post_r: &[f32],
    pre_audible: bool,
    cue_gains: [f32; 2],
    has_cue_out: bool,
    cue_plan: Option<&CuePlan>,
    accum_left: &mut [Box<[f32]>],
    accum_right: &mut [Box<[f32]>],
    sc_left: &mut [Box<[f32]>],
    sc_right: &mut [Box<[f32]>],
    cue_left: &mut [f32],
    cue_right: &mut [f32],
    block: &mut [f32],
) {
    if restart_kind == RestartKind::Seek {
        if let Some(delay) = route.cue_delay.as_deref_mut() {
            delay.reset();
        }
        if let Some(d) = route.edge_delay.as_mut() {
            d.reset();
        }
        for send in route.sends.iter_mut() {
            send.gain.jump(send.gain.target());
            if let Some(d) = send.delay.as_mut() {
                d.reset();
            }
        }
        for sc in route.sidechain_sends.iter_mut() {
            if let Some(d) = sc.delay.as_mut() {
                d.reset();
            }
        }
    }

    for sc in route.sidechain_sends.iter_mut() {
        let target = sc.target_bus as usize;
        let (src_l, src_r) = match sc.tap {
            MixSendTap::PreFader => (pre_l, pre_r),
            MixSendTap::PostFader => (post_l, post_r),
        };
        if let (Some(dst_l), Some(dst_r)) = (
            sc_left.get_mut(target).and_then(|b| b.get_mut(..frames)),
            sc_right.get_mut(target).and_then(|b| b.get_mut(..frames)),
        ) {
            if let Some(delay) = sc.delay.as_mut() {
                delay.process_into_add(src_l, src_r, dst_l, dst_r, 1.0, 1.0);
            } else {
                for ((dl, dr), (&sl, &sr)) in dst_l
                    .iter_mut()
                    .zip(dst_r.iter_mut())
                    .zip(src_l.iter().zip(src_r.iter()))
                {
                    *dl += sl;
                    *dr += sr;
                }
            }
        }
    }

    if has_cue_out && cue_plan.is_some_and(|cp| cp.cues(idx)) {
        let gl = if cue_gains[0] > 0.0 {
            cue_gains[0]
        } else {
            1.0
        };
        let gr = if cue_gains[1] > 0.0 {
            cue_gains[1]
        } else {
            1.0
        };
        for ((cl, cr), (&sl, &sr)) in cue_left[..frames]
            .iter_mut()
            .zip(cue_right[..frames].iter_mut())
            .zip(pre_l.iter().zip(pre_r.iter()))
        {
            let mut pair = [sl * gl, sr * gr];
            if let Some(delay) = route.cue_delay.as_deref_mut() {
                pair = delay.process_sample(pair[0], pair[1]);
            }
            *cl += pair[0];
            *cr += pair[1];
        }
    }

    for send in route.sends.iter_mut().filter(|send| send.enabled) {
        let target = send.target_bus as usize;
        if let (Some(dst_l), Some(dst_r)) = (
            accum_left.get_mut(target).and_then(|b| b.get_mut(..frames)),
            accum_right
                .get_mut(target)
                .and_then(|b| b.get_mut(..frames)),
        ) {
            match send.tap {
                MixSendTap::PreFader => mix_send(send, pre_l, pre_r, dst_l, dst_r, pre_audible),
                MixSendTap::PostFader => mix_send(send, post_l, post_r, dst_l, dst_r, true),
            }
        }
    }

    match route.dest {
        MixDest::Bus(parent_idx) => {
            let parent = parent_idx as usize;
            if let (Some(dst_l), Some(dst_r)) = (
                accum_left.get_mut(parent).and_then(|b| b.get_mut(..frames)),
                accum_right
                    .get_mut(parent)
                    .and_then(|b| b.get_mut(..frames)),
            ) {
                if let Some(delay) = route.edge_delay.as_mut() {
                    delay.process_into_add(post_l, post_r, dst_l, dst_r, 1.0, 1.0);
                } else {
                    for ((dl, dr), (&sl, &sr)) in dst_l
                        .iter_mut()
                        .zip(dst_r.iter_mut())
                        .zip(post_l.iter().zip(post_r.iter()))
                    {
                        *dl += sl;
                        *dr += sr;
                    }
                }
            }
        }
        MixDest::Output => {
            if let Some(delay) = route.edge_delay.as_mut() {
                delay.process_into_add_interleaved(post_l, post_r, block, 1.0, 1.0);
            } else {
                for (frame, (&sl, &sr)) in block
                    .chunks_exact_mut(2)
                    .zip(post_l.iter().zip(post_r.iter()))
                {
                    frame[0] += sl;
                    frame[1] += sr;
                }
            }
        }
    }
}

fn sanitise(block: &mut [f32], stats: &mut ProcessStats) {
    for sample in block {
        if sample.is_finite() {
            *sample += 0.0;
        } else {
            *sample = 0.0;
            stats.sanitized += 1;
        }
    }
}

/// Fixed-size, stack-allocated 32-band constant-Q biquad spectrum probe for RT master output.
struct MasterSpectrumProbe {
    b0: [f32; DSP_PROBE_SPECTRUM_BANDS],
    a1: [f32; DSP_PROBE_SPECTRUM_BANDS],
    a2: [f32; DSP_PROBE_SPECTRUM_BANDS],
    x1: [f32; DSP_PROBE_SPECTRUM_BANDS],
    x2: [f32; DSP_PROBE_SPECTRUM_BANDS],
    y1: [f32; DSP_PROBE_SPECTRUM_BANDS],
    y2: [f32; DSP_PROBE_SPECTRUM_BANDS],
    sum_sq: [f32; DSP_PROBE_SPECTRUM_BANDS],
    hop_frames: usize,
    accum_frames: usize,
    settled: bool,
    sent_silent_tail: bool,
}

impl MasterSpectrumProbe {
    fn new(sample_rate: u32) -> Self {
        let sr = f64::from(sample_rate.max(8_000));
        let f_min = 25.0_f64;
        let f_max = (sr * 0.44).clamp(100.0, 18_000.0);
        let q = 4.3185_f64;
        let mut b0 = [0.0_f32; DSP_PROBE_SPECTRUM_BANDS];
        let mut a1 = [0.0_f32; DSP_PROBE_SPECTRUM_BANDS];
        let mut a2 = [0.0_f32; DSP_PROBE_SPECTRUM_BANDS];
        for i in 0..DSP_PROBE_SPECTRUM_BANDS {
            let ratio = i as f64 / (DSP_PROBE_SPECTRUM_BANDS - 1) as f64;
            let freq = f_min * (f_max / f_min).powf(ratio);
            let w0 = 2.0 * std::f64::consts::PI * freq / sr;
            let alpha = w0.sin() / (2.0 * q);
            let a0 = 1.0 + alpha;
            b0[i] = (alpha / a0) as f32;
            a1[i] = ((-2.0 * w0.cos()) / a0) as f32;
            a2[i] = ((1.0 - alpha) / a0) as f32;
        }
        Self {
            b0,
            a1,
            a2,
            x1: [0.0; DSP_PROBE_SPECTRUM_BANDS],
            x2: [0.0; DSP_PROBE_SPECTRUM_BANDS],
            y1: [0.0; DSP_PROBE_SPECTRUM_BANDS],
            y2: [0.0; DSP_PROBE_SPECTRUM_BANDS],
            sum_sq: [0.0; DSP_PROBE_SPECTRUM_BANDS],
            hop_frames: ((sample_rate as usize) / 60).clamp(256, 2048),
            accum_frames: 0,
            settled: true,
            sent_silent_tail: true,
        }
    }

    fn process_interleaved(&mut self, interleaved: &[f32], probe: &mut DspProbeProducer) {
        for pair in interleaved.chunks_exact(2) {
            let mono = 0.5 * (pair[0] + pair[1]);
            if mono.abs() > 1e-12 {
                self.settled = false;
                self.sent_silent_tail = false;
            }
            if !self.settled {
                for i in 0..DSP_PROBE_SPECTRUM_BANDS {
                    let mut y = self.b0[i] * (mono - self.x2[i])
                        - self.a1[i] * self.y1[i]
                        - self.a2[i] * self.y2[i];
                    if !y.is_finite() || y.abs() < 1e-24 {
                        y = 0.0;
                    }
                    self.x2[i] = self.x1[i];
                    self.x1[i] = mono;
                    self.y2[i] = self.y1[i];
                    self.y1[i] = y;
                    self.sum_sq[i] += y * y;
                }
            }
            self.accum_frames += 1;
            if self.accum_frames >= self.hop_frames {
                let inv_hop = 1.0 / (self.hop_frames as f32);
                let mut max_sq = 0.0_f32;
                let mut bands_db = [-120.0_f32; DSP_PROBE_SPECTRUM_BANDS];
                for (i, band) in bands_db.iter_mut().enumerate() {
                    let mean_sq = self.sum_sq[i] * inv_hop;
                    if mean_sq > max_sq {
                        max_sq = mean_sq;
                    }
                    if mean_sq > 1e-12 {
                        *band = (10.0 * mean_sq.log10()).clamp(-120.0, 12.0);
                    }
                    self.sum_sq[i] = 0.0;
                }
                self.accum_frames = 0;
                if max_sq > 1e-12 {
                    probe.push_eq_spectrum(0, bands_db);
                } else {
                    self.x1 = [0.0; DSP_PROBE_SPECTRUM_BANDS];
                    self.x2 = [0.0; DSP_PROBE_SPECTRUM_BANDS];
                    self.y1 = [0.0; DSP_PROBE_SPECTRUM_BANDS];
                    self.y2 = [0.0; DSP_PROBE_SPECTRUM_BANDS];
                    self.settled = true;
                    if !self.sent_silent_tail {
                        self.sent_silent_tail = true;
                        probe.push_eq_spectrum(0, bands_db);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{
        DeviceFormat, Engine, Instrument, ManualClock, PlanNote, PlanTrack, Pump, PumpConfig,
    };

    #[test]
    fn advance_wraps_when_position_exceeds_loop_end_and_keeps_past_end_linear() {
        let (_engine, mut processor) =
            Engine::new(EngineConfig::new(48_000), RenderPlan::empty()).unwrap();
        processor.looping = Some(LoopRange {
            start: 100,
            end: 1000,
        });
        processor.position = 990;
        processor.advance(25);
        assert_eq!(processor.position, 115);
        assert_eq!(processor.restart, RestartKind::LoopWrap);

        processor.restart = RestartKind::None;
        processor.position = 1050;
        processor.advance(25);
        assert_eq!(processor.position, 1075);
        assert_eq!(processor.restart, RestartKind::None);
    }

    #[test]
    fn processor_with_dsp_probe_streams_post_fx_master_pcm_and_spectrum() {
        let track = PlanTrack {
            instrument: Instrument::Bell,
            gain: 0.6,
            pan: 0.0,
            notes: vec![PlanNote {
                start: 0,
                length: 48_000,
                pitch: 69,
                velocity: 0.9,
            }],
        };
        let plan = RenderPlan::new(vec![track]).unwrap();
        let (mut engine, mut processor) = Engine::new(EngineConfig::new(48_000), plan).unwrap();
        let mut rx = processor.attach_dsp_probe_ring(128);
        assert!(processor.has_dsp_probe());

        engine.play().unwrap();
        let mut out = vec![0.0_f32; 1024 * 2];
        processor.process(&mut out);
        assert!(out.iter().any(|&s| s.abs() > 1e-4));

        let mut streamed_pcm = Vec::new();
        let mut spectrum_frames = 0_usize;
        let mut max_band_db = -120.0_f32;
        rx.drain_all(|packet| match packet {
            DspProbePacket::MasterPcmChunk {
                frames,
                len,
                sample_rate,
            } => {
                assert_eq!(sample_rate, 48_000);
                for frame in &frames[..usize::from(len)] {
                    streamed_pcm.push(frame[0]);
                    streamed_pcm.push(frame[1]);
                }
            }
            DspProbePacket::EqSpectrumFrame { track_id, bands_db } => {
                assert_eq!(track_id, 0);
                spectrum_frames += 1;
                for &db in &bands_db {
                    assert!(db.is_finite());
                    assert!((-120.0..=12.0).contains(&db));
                    if db > max_band_db {
                        max_band_db = db;
                    }
                }
            }
            _ => {}
        });

        assert_eq!(streamed_pcm, out);
        assert!(spectrum_frames >= 1);
        assert!(max_band_db > -60.0);
    }

    #[test]
    fn processor_dsp_probe_overflow_drops_cleanly_without_blocking_audio() {
        let track = PlanTrack {
            instrument: Instrument::Pluck,
            gain: 0.5,
            pan: -0.25,
            notes: vec![PlanNote {
                start: 0,
                length: 24_000,
                pitch: 60,
                velocity: 0.85,
            }],
        };
        let plan = RenderPlan::new(vec![track]).unwrap();
        let (mut engine, mut processor) = Engine::new(EngineConfig::new(48_000), plan).unwrap();
        let rx = processor.attach_dsp_probe_ring(2);

        engine.play().unwrap();
        let mut out = vec![0.0_f32; 1024 * 2];
        processor.process(&mut out);

        assert!(out.iter().all(|s| s.is_finite()));
        assert_eq!(rx.pushed(), 2);
        assert!(rx.dropped() > 0);
    }

    #[test]
    fn pump_render_with_dsp_probe_succeeds_without_panics_under_null_audio() {
        let track = PlanTrack {
            instrument: Instrument::Pad,
            gain: 0.4,
            pan: 0.25,
            notes: vec![PlanNote {
                start: 0,
                length: 24_000,
                pitch: 64,
                velocity: 0.8,
            }],
        };
        let plan = RenderPlan::new(vec![track]).unwrap();
        let (mut engine, processor) = Engine::new(EngineConfig::new(48_000), plan).unwrap();
        let (tx, mut rx) = DspProbeRing::new(64);
        let processor = processor.with_dsp_probe(tx);
        engine.play().unwrap();

        let clock = Arc::new(ManualClock::new(0));
        let mut pump = Pump::new(
            processor,
            48_000,
            PumpConfig::new(DeviceFormat::F32, 2),
            clock,
        )
        .unwrap();

        let mut out = vec![0.0_f32; 512 * 2];
        pump.render(&mut out);
        pump.render(&mut out);

        assert_eq!(pump.telemetry().callbacks(), 2);
        assert_eq!(pump.telemetry().frames(), 1024);
        let peaks = pump.telemetry().take_peaks();
        assert!(peaks[0] > 0.0 || peaks[1] > 0.0);

        let mut pcm_frames = 0_usize;
        rx.drain_all(|packet| {
            if let DspProbePacket::MasterPcmChunk { len, .. } = packet {
                pcm_frames += usize::from(len);
            }
        });
        assert_eq!(pcm_frames, 1024);
    }
}
