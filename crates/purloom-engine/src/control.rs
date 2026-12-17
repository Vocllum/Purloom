use std::ops::Range;
use std::sync::Arc;

use crate::bus_peaks::BusPeakReader;
use crate::cue::{ClickMix, CueBus, CueMix, CuePlan, CueShared};
use crate::dsp_probe::DspProbeConsumer;
use crate::launcher::{LaunchTiming, LauncherAction};
use crate::preview::{preview_channel, PreviewError, PreviewPhase, PreviewSender, PreviewStream};
use crate::transport::{transport_queue, Transport, TransportSender, TRANSPORT_QUEUE_CAPACITY};
use crate::{count_in, CountInSpec};
use crate::{
    BusMix, Clock, Engine, EngineConfig, EngineError, EventTable, HostError, HostState, LaneSlot,
    LaneTable, MidiPorts, PlanBus, Pump, PumpConfig, RenderPlan, Telemetry,
};
use purloom_audio_io::Pcm;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PollReport {
    pub collected: usize,
    pub events: u32,
    pub faulted: bool,
}

/// Control-thread half of the host: transport and plan edits go in, retired plans and driver events come out.
pub struct HostControl {
    stream: Option<Box<dyn Send>>,
    requested_arm: Option<u64>,
    transport: TransportSender,
    engine: Engine,
    telemetry: Arc<Telemetry>,
    bus_peaks: Option<BusPeakReader>,
    dsp_probe: Option<DspProbeConsumer>,
    preview: PreviewSender,
    cue_shared: Arc<CueShared>,
    sent: u64,
    last_seek: u64,
    last_count_in: u64,
    channels: usize,
    cue_defaults: Option<CuePlan>,
}

impl HostControl {
    /// Starts `pcm`, rendered for this host's rate, on the preview voice next to the project; `request` must exceed every earlier start.
    pub fn preview_start(&mut self, request: u64, pcm: Arc<Pcm>) -> Result<(), PreviewError> {
        self.preview.start(request, pcm)
    }

    pub fn preview_start_stream(
        &mut self,
        request: u64,
        stream: PreviewStream,
    ) -> Result<(), PreviewError> {
        self.preview.start_stream(request, stream)
    }

    /// Silences the preview voice and every start older than `request`; never blocks.
    pub fn preview_stop(&mut self, request: u64) {
        self.preview.stop(request);
    }

    pub fn preview_phase(&self, request: u64) -> PreviewPhase {
        self.preview.phase(request)
    }

    pub fn preview_ran_dry(&self, request: u64) -> bool {
        self.preview.ran_dry(request)
    }

    pub fn set_preview_gain(&self, linear: f32) {
        self.preview.set_gain(linear);
    }

    pub fn preview_played_frames(&self, request: u64) -> Option<u64> {
        self.preview.played_frames(request)
    }

    pub fn previews_in_flight(&self) -> usize {
        self.preview.in_flight()
    }

    /// Enable the live monitor click without changing the render plan.
    pub fn set_metronome_enabled(&self, enabled: bool) {
        self.cue_shared.set_metronome_enabled(enabled);
    }

    /// Set the monitor click independently of track cueing and file preview.
    pub fn set_click_mix(&self, mix: ClickMix) {
        self.cue_shared.set_click_mix(mix);
    }

    pub fn set_cue_mix(&self, mix: CueMix) {
        self.cue_shared.set(mix);
    }

    pub fn cue_peaks(&self) -> [f32; 2] {
        if self.telemetry.state() == HostState::Faulted {
            return [0.0, 0.0];
        }
        self.telemetry.take_cue_peaks()
    }

    /// Check the current route and transport before opening a recording input.
    pub fn can_count_in(&self) -> bool {
        self.telemetry.state() == HostState::Running
            && !self.telemetry.count_in.invalidated()
            && !self.telemetry.is_playing()
            && !self.telemetry.is_muted()
            && !self.seek_unapplied()
            && self.sent == self.telemetry.transport_requests()
            && (self.last_count_in == 0
                || self
                    .telemetry
                    .count_in_progress(self.last_count_in)
                    .is_some_and(|p| p.cancelled || p.start.is_some()))
            && count_in::audible(
                CueBus::new(Arc::clone(&self.cue_shared)).click_mix(),
                self.cue_shared.resolve(self.cue_defaults.as_ref()),
                self.channels,
            )
    }

    /// Enqueue the entry marker and its count-in as one nonblocking transport request.
    pub fn play_after_count_in(
        &mut self,
        frame: i64,
        spec: CountInSpec,
    ) -> Result<(), EngineError> {
        if !self.can_count_in()
            || spec.id() <= self.last_count_in
            || self.telemetry.count_in.cancelled(spec.id())
        {
            return Err(EngineError::CountInUnavailable);
        }
        self.transport.count_in(frame, spec)?;
        self.sent += 1;
        self.last_seek = self.sent;
        self.last_count_in = spec.id();
        Ok(())
    }

    pub fn play(&mut self) -> Result<(), EngineError> {
        self.send(Transport::Play)
    }

    pub fn stop(&mut self) -> Result<(), EngineError> {
        self.send(Transport::Stop)
    }

    pub fn seek(&mut self, frame: i64) -> Result<(), EngineError> {
        self.send(Transport::Seek(frame))?;
        self.last_seek = self.sent;
        Ok(())
    }

    /// True while the last accepted seek is still queued or waiting for a de-click ramp to end.
    pub fn seek_unapplied(&self) -> bool {
        self.last_seek > self.telemetry.transport_requests() || self.telemetry.seek_pending()
    }

    fn send(&mut self, request: Transport) -> Result<(), EngineError> {
        self.transport.send(request)?;
        self.telemetry.cancel_count_in(self.last_count_in);
        self.sent += 1;
        Ok(())
    }

    pub fn set_loop(&mut self, range: Option<Range<i64>>) -> Result<(), EngineError> {
        self.engine.set_loop(range)
    }

    pub fn launcher(
        &mut self,
        action: LauncherAction,
        timing: LaunchTiming,
    ) -> Result<(), EngineError> {
        self.engine.launcher(action, timing)?;
        self.telemetry.cancel_count_in(self.last_count_in);
        Ok(())
    }

    pub fn launch_from(&mut self, frame: i64, action: LauncherAction) -> Result<(), EngineError> {
        self.transport.launch_from(frame, action)?;
        self.telemetry.cancel_count_in(self.last_count_in);
        self.sent += 1;
        self.last_seek = self.sent;
        Ok(())
    }

    pub fn arm(&mut self, bus: Option<u64>) -> Result<(), EngineError> {
        use std::sync::atomic::Ordering;
        let current = self.telemetry.monitor_route.load(Ordering::Relaxed);
        let route = current.wrapping_add(u64::from(self.requested_arm != bus));
        self.engine.arm_routed(bus, route)?;
        // Publish only after acceptance. The pump independently checks the command it
        // has actually applied, including when a second plan swap delays the route.
        self.telemetry.monitor_route.store(route, Ordering::Release);
        self.requested_arm = bus;
        Ok(())
    }

    pub fn swap_plan(&mut self, plan: RenderPlan) -> Result<(), EngineError> {
        let bus_peaks = plan
            .bus_runtime
            .peaks
            .as_ref()
            .map(|writer| writer.reader());
        let defaults = cue_defaults(&plan);
        self.engine.swap_plan(plan)?;
        self.cue_defaults = defaults;
        self.bus_peaks = bus_peaks;
        Ok(())
    }

    pub fn swap_bus(&mut self, rate: u32, bus: PlanBus) -> Result<(), EngineError> {
        self.engine.swap_bus(rate, bus)
    }

    pub fn swap_events(&mut self, bus: u64, table: EventTable) -> Result<(), EngineError> {
        self.engine.swap_events(bus, table)
    }

    pub fn swap_lanes(
        &mut self,
        bus: u64,
        slot: LaneSlot,
        table: Option<LaneTable>,
    ) -> Result<(), EngineError> {
        self.engine.swap_lanes(bus, slot, table)
    }

    pub fn set_bus_target(&mut self, bus: u64, target: [f32; 2]) -> Result<(), EngineError> {
        self.engine.set_bus_target(bus, target)
    }

    pub fn set_bus_mix(&mut self, bus: u64, mix: BusMix) -> Result<(), EngineError> {
        self.engine.set_bus_mix(bus, mix)
    }

    pub fn set_bus_plugins(
        &mut self,
        bus: u64,
        slots: Vec<crate::HostedPluginSlot>,
    ) -> Result<(), EngineError> {
        self.engine.set_bus_plugins(bus, slots)
    }

    /// Makes the pump write exact zeros from the next callback on; the processor and the meters keep running.
    pub fn set_muted(&self, muted: bool) {
        self.telemetry.set_muted(muted);
    }

    /// Frees plans, buses and tables the audio thread has replaced and takes the driver events reported since the last poll.
    pub fn poll(&mut self) -> PollReport {
        self.preview.collect();
        PollReport {
            collected: self.engine.collect_retired(),
            events: self.telemetry.take_events(),
            faulted: self.telemetry.state() == HostState::Faulted,
        }
    }

    pub fn telemetry(&self) -> Arc<Telemetry> {
        Arc::clone(&self.telemetry)
    }

    /// Latest complete callback's stereo contributions by bus ID for the selected plan.
    pub fn bus_peaks(&self) -> Vec<(u64, [f32; 2])> {
        if self.telemetry.state() == HostState::Faulted {
            return Vec::new();
        }
        let mut peaks = Vec::new();
        if let Some(reader) = &self.bus_peaks {
            reader.read(|id, stereo| peaks.push((id, stereo)));
        }
        peaks
    }

    /// Takes the lock-free RT-to-UI DSP probe ring consumer once for UI telemetry polling.
    pub fn take_dsp_probe_consumer(&mut self) -> Option<DspProbeConsumer> {
        self.dsp_probe.take()
    }

    /// Whether an outgoing clip or launcher voice is still fading or awaiting collection.
    pub fn audio_releases_pending(&self) -> bool {
        self.engine.audio_releases_pending()
    }

    /// Plan, bus and table swaps sent whose replaced item `poll` has not freed yet.
    pub fn plans_in_flight(&self) -> usize {
        self.engine.plans_in_flight()
    }

    /// Hands over the running stream, which `shutdown` drops before it collects the retired plans.
    pub fn attach<S: Send + 'static>(&mut self, running: S) {
        self.stream = Some(Box::new(running));
    }

    /// Stops the attached stream, frees the plans, buses and tables it retired and returns how many that was.
    pub fn shutdown(self) -> usize {
        let Self {
            stream,
            transport,
            mut engine,
            telemetry,
            ..
        } = self;
        drop(stream);
        let collected = engine.collect_retired();
        drop(engine);
        drop(transport);
        drop(telemetry);
        collected
    }
}

fn cue_defaults(plan: &RenderPlan) -> Option<CuePlan> {
    plan.cue_plan.as_ref().map(|cue| CuePlan {
        gain: cue.gain,
        mute: cue.mute,
        output_pair: cue.output_pair,
        ..CuePlan::default()
    })
}

struct Parts {
    control: HostControl,
    pump: Pump,
}

fn assemble(
    engine: EngineConfig,
    pump_config: PumpConfig,
    plan: RenderPlan,
    clock: Arc<dyn Clock>,
) -> Result<Parts, HostError> {
    let bus_peaks = plan
        .bus_runtime
        .peaks
        .as_ref()
        .map(|writer| writer.reader());
    let cue_defaults = cue_defaults(&plan);
    let (handle, mut processor) = Engine::new(engine, plan).map_err(HostError::Engine)?;
    let dsp_probe = Some(processor.attach_dsp_probe_ring(crate::DEFAULT_DSP_PROBE_CAPACITY));
    let (sender, receiver) = transport_queue(TRANSPORT_QUEUE_CAPACITY);
    let (preview, voice) = preview_channel();
    let cue_shared = CueShared::new();
    let pump = Pump::new(processor, engine.sample_rate, pump_config, clock)?
        .with_transport(receiver)
        .with_preview(voice)
        .with_cue_shared(Arc::clone(&cue_shared));
    let control = HostControl {
        stream: None,
        requested_arm: None,
        transport: sender,
        engine: handle,
        telemetry: pump.telemetry(),
        bus_peaks,
        dsp_probe,
        preview,
        cue_shared,
        sent: 0,
        last_seek: 0,
        last_count_in: 0,
        channels: usize::from(pump_config.channels),
        cue_defaults,
    };
    Ok(Parts { control, pump })
}

/// Builds the control-thread and audio-thread halves of one host around a single engine.
pub fn host_pair(
    engine: EngineConfig,
    pump: PumpConfig,
    plan: RenderPlan,
    clock: Arc<dyn Clock>,
) -> Result<(HostControl, Pump), HostError> {
    let Parts { control, pump } = assemble(engine, pump, plan, clock)?;
    Ok((control, pump))
}

/// Like `host_pair`, with MIDI sender slots made from the pump's own clock and telemetry.
pub fn host_with_midi(
    engine: EngineConfig,
    pump: PumpConfig,
    plan: RenderPlan,
    clock: Arc<dyn Clock>,
) -> Result<(HostControl, Pump, MidiPorts), HostError> {
    let Parts { control, pump } = assemble(engine, pump, plan, Arc::clone(&clock))?;
    let (ports, consumers) = MidiPorts::new(clock, control.telemetry());
    Ok((control, pump.with_midi(consumers), ports))
}
