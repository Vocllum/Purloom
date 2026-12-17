use crate::telemetry::OutputAnchor;
use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use crate::count_in::Handoff;
use crate::cue::{ClickRoute, CueBus, CueShared, MonitorBuffers};
use crate::midi::{take_events, MidiConsumers, MidiIntake, Window};
use crate::panic_hook;
use crate::plan::{MAX_ENGINE_RATE, MIN_ENGINE_RATE};
use crate::preview::{Preview, PreviewReceiver};
use crate::telemetry::FaultCause;
use crate::transport::{Declick, TransportReceiver};
use crate::{Clock, EngineError, Processor, Telemetry};

pub const DEFAULT_STAGE_FRAMES: usize = 4096;
pub const MAX_STAGE_FRAMES: usize = 1 << 20;

const DITHER_SEED: u64 = 0x7075_726C_6F6F_6D31;
const DITHER_STRIDE: u64 = 0x9E37_79B9_7F4A_7C15;
const TWO_POW_32: f64 = 4_294_967_296.0;
const NANOS_PER_SECOND: u128 = 1_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceFormat {
    F32,
    I32,
    I16,
}

mod sealed {
    pub trait Sealed: Copy {
        const SILENCE: Self;
        const DITHERED: bool;
        fn quantise(value: f32, dither: f64) -> Self;
        fn as_f32_mut(samples: &mut [Self]) -> Option<&mut [f32]>;
    }
}

/// Sample types a device callback can hand to `Pump::render`: `f32`, `i32` and `i16`.
pub trait DeviceSample: sealed::Sealed {
    const FORMAT: DeviceFormat;
}

impl sealed::Sealed for f32 {
    const SILENCE: Self = 0.0;
    const DITHERED: bool = false;

    fn quantise(value: f32, _dither: f64) -> Self {
        value + 0.0
    }

    fn as_f32_mut(samples: &mut [Self]) -> Option<&mut [f32]> {
        Some(samples)
    }
}

impl DeviceSample for f32 {
    const FORMAT: DeviceFormat = DeviceFormat::F32;
}

impl sealed::Sealed for i32 {
    const SILENCE: Self = 0;
    const DITHERED: bool = false;

    fn quantise(value: f32, _dither: f64) -> Self {
        let code = (f64::from(value) * 2_147_483_648.0).round_ties_even() as i64;
        code.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    }

    fn as_f32_mut(_samples: &mut [Self]) -> Option<&mut [f32]> {
        None
    }
}

impl DeviceSample for i32 {
    const FORMAT: DeviceFormat = DeviceFormat::I32;
}

impl sealed::Sealed for i16 {
    const SILENCE: Self = 0;
    const DITHERED: bool = true;

    fn quantise(value: f32, dither: f64) -> Self {
        let code = (f64::from(value) * 32_768.0 + dither).round_ties_even() as i64;
        code.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
    }

    fn as_f32_mut(_samples: &mut [Self]) -> Option<&mut [f32]> {
        None
    }
}

impl DeviceSample for i16 {
    const FORMAT: DeviceFormat = DeviceFormat::I16;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PumpConfig {
    pub format: DeviceFormat,
    pub channels: u16,
    pub stage_frames: usize,
    /// Ramps the output around queued transport changes instead of applying them at once.
    pub declick: bool,
}

impl PumpConfig {
    pub fn new(format: DeviceFormat, channels: u16) -> Self {
        Self {
            format,
            channels,
            stage_frames: DEFAULT_STAGE_FRAMES,
            declick: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostError {
    Rate,
    Channels,
    StageFrames,
    Engine(EngineError),
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rate => f.write_str("the sample rate must be 8000 to 384000 Hz"),
            Self::Channels => f.write_str("the device needs at least one channel"),
            Self::StageFrames => f.write_str("the staging buffer must hold 1 to 1048576 frames"),
            Self::Engine(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for HostError {}

#[derive(Clone, Copy, Debug, Default)]
struct Exit {
    clipped: u64,
    peak: [f32; 2],
}

impl Exit {
    fn merge(&mut self, other: Exit) {
        self.clipped += other.clipped;
        for (peak, other) in self.peak.iter_mut().zip(other.peak) {
            if other > *peak {
                *peak = other;
            }
        }
    }
}

struct Rendered {
    exit: Exit,
    position: i64,
    playing: bool,
}

/// The audio-thread half of the host: owns the processor and turns its stereo output into device frames.
pub struct Pump {
    processor: Processor,
    stage: Box<[f32]>,
    cue_stage: Box<[f32]>,
    click_stage: Box<[f32]>,
    cue_bus: CueBus,
    telemetry: Arc<Telemetry>,
    clock: Arc<dyn Clock>,
    declick: Declick,
    format: DeviceFormat,
    channels: usize,
    sample_rate: u32,
    output_frames: u64,
    previous: Option<(u64, u64)>,
    faulted: bool,
    midi: Option<MidiIntake>,
    preview: Option<Preview>,
}

impl Pump {
    /// `sample_rate` is the rate `processor` was built for.
    pub fn new(
        processor: Processor,
        sample_rate: u32,
        config: PumpConfig,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, HostError> {
        if !(MIN_ENGINE_RATE..=MAX_ENGINE_RATE).contains(&sample_rate) {
            return Err(HostError::Rate);
        }
        if config.channels == 0 {
            return Err(HostError::Channels);
        }
        if !(1..=MAX_STAGE_FRAMES).contains(&config.stage_frames) {
            return Err(HostError::StageFrames);
        }
        Ok(Self {
            processor,
            stage: vec![0.0; config.stage_frames * 2].into_boxed_slice(),
            cue_stage: vec![0.0; config.stage_frames * 2].into_boxed_slice(),
            click_stage: vec![0.0; config.stage_frames * 2].into_boxed_slice(),
            cue_bus: CueBus::new(CueShared::new()),
            telemetry: Arc::new(Telemetry::new()),
            clock,
            declick: Declick::new(sample_rate, config.declick),
            format: config.format,
            channels: usize::from(config.channels),
            sample_rate,
            output_frames: 0,
            previous: None,
            faulted: false,
            midi: None,
            preview: None,
        })
    }

    pub(crate) fn with_cue_shared(mut self, shared: Arc<CueShared>) -> Self {
        self.cue_bus = CueBus::new(shared);
        self
    }

    /// Takes the consumer ends made together with this pump's clock and telemetry by `MidiPorts::new`.
    pub fn with_midi(mut self, consumers: MidiConsumers) -> Self {
        self.midi = Some(MidiIntake::new(consumers));
        self
    }

    /// Mixes the preview voice into the output after the project's de-click and meters.
    pub fn with_preview(mut self, receiver: PreviewReceiver) -> Self {
        self.preview = Some(Preview::new(receiver, self.sample_rate));
        self
    }

    /// Attach a bounded retrospective buffer before handing the senders to MIDI devices.
    pub fn capture_midi(
        &mut self,
        ports: &mut crate::MidiPorts,
    ) -> Option<crate::ArmedMidiCapture> {
        self.midi
            .as_mut()?
            .enable_capture(ports, self.sample_rate, Arc::clone(&self.telemetry))
    }

    pub fn without_midi_fallback(mut self) -> Self {
        self.processor.disable_midi_fallback();
        self
    }

    pub fn telemetry(&self) -> Arc<Telemetry> {
        Arc::clone(&self.telemetry)
    }

    /// Lets the pump take transport requests from `queue` at the start of each callback.
    pub fn with_transport(mut self, queue: TransportReceiver) -> Self {
        self.declick.attach(queue);
        self
    }

    /// Fills `out` with interleaved device frames; a trailing partial frame is silence.
    pub fn render<T: DeviceSample>(&mut self, out: &mut [T]) {
        self.render_with_output_delay(out, 0);
    }

    pub fn render_with_output_delay<T: DeviceSample>(&mut self, out: &mut [T], delay_ns: u64) {
        // Real-time: audio thread. No allocation, locks or frees; work is bounded by the buffer length,
        // rendered in pieces of at most `stage_frames` frames.
        let frames = out.len() / self.channels;
        if frames == 0 {
            out.fill(T::SILENCE);
            return;
        }
        let started = self.clock.now_ns();
        self.collect_midi(started, frames);
        let dac_ns = started.saturating_add(delay_ns);
        let mut handoff_ns = None;
        let result = self.guarded(out, dac_ns, &mut handoff_ns);
        if matches!(result, Ok(Some(_))) {
            if let Some(midi) = self.midi.as_mut().filter(|input| input.has_performance()) {
                midi.publish_performance(self.processor.routed_midi_bus());
            }
        }
        let ended = handoff_ns.unwrap_or_else(|| self.clock.now_ns());
        let rendered = match result {
            Ok(block) => block,
            Err(cause) => {
                self.fault(cause, ended);
                None
            }
        };
        let end_ns = dac_ns.saturating_add(
            (frames as u64).saturating_mul(1_000_000_000) / u64::from(self.sample_rate),
        );
        self.publish(started, ended, end_ns, frames as u64, rendered);
    }

    fn collect_midi(&mut self, started: u64, frames: usize) {
        if self.faulted {
            return;
        }
        if let Some(midi) = &mut self.midi {
            let window = Window {
                now_ns: started,
                previous: self.previous,
                frames,
                sample_rate: self.sample_rate,
            };
            midi.collect(&window, &self.telemetry);
        }
    }

    fn guarded<T: DeviceSample>(
        &mut self,
        out: &mut [T],
        dac_ns: u64,
        handoff_ns: &mut Option<u64>,
    ) -> Result<Option<Rendered>, FaultCause> {
        if self.faulted {
            out.fill(T::SILENCE);
            return Ok(None);
        }
        if T::FORMAT != self.format {
            out.fill(T::SILENCE);
            return Err(FaultCause::Format);
        }
        let slot = self.telemetry.panic_slot();
        match catch_unwind(AssertUnwindSafe(|| {
            let _scope = panic_hook::enter(slot);
            let mut rendered = self.process_all(out);
            if let Some(count) = &mut self.declick.count_in {
                *handoff_ns = Some(self.clock.now_ns());
                let mix = self.cue_bus.click_mix();
                let cue = self.cue_bus.current_mix(self.processor.cue_plan());
                if self.telemetry.is_muted() || !crate::count_in::audible(mix, cue, self.channels) {
                    self.telemetry.cancel_count_in(count.id());
                }
                match count.publish(
                    &self.telemetry.count_in,
                    dac_ns,
                    (out.len() / self.channels) as u64,
                ) {
                    Handoff::Pending => {
                        rendered.position = count.marker;
                        rendered.playing = false;
                    }
                    Handoff::Complete => self.declick.count_in = None,
                    Handoff::Cancelled => {
                        out.fill(T::SILENCE);
                        self.declick.abort_count_in(&mut self.processor);
                        rendered = Rendered {
                            exit: Exit::default(),
                            position: self.processor.position(),
                            playing: false,
                        };
                    }
                }
            }
            rendered
        })) {
            Ok(rendered) => Ok(Some(rendered)),
            Err(payload) => {
                // Real-time: the payload is leaked so that none of its destructors runs on the audio thread.
                std::mem::forget(payload);
                out.fill(T::SILENCE);
                Err(FaultCause::Panic)
            }
        }
    }

    fn fault(&mut self, cause: FaultCause, ended: u64) {
        self.faulted = true;
        self.telemetry.fault_time_ns.store(ended, Ordering::Relaxed);
        self.telemetry
            .fault_cause
            .store(cause.code(), Ordering::Relaxed);
        self.telemetry.playing.store(false, Ordering::Relaxed);
        self.telemetry.faulted.store(true, Ordering::Release);
    }

    fn process_all<T: DeviceSample>(&mut self, out: &mut [T]) -> Rendered {
        self.declick.drain(&mut self.processor, &self.telemetry);
        if self
            .declick
            .count_in
            .as_ref()
            .is_some_and(|c| self.telemetry.count_in.cancelled(c.id()))
        {
            self.declick.abort_count_in(&mut self.processor);
        }
        self.processor.apply_commands();
        if let Some(midi) = self.midi.as_mut().filter(|m| m.has_expression()) {
            if !self.processor.monitors_expression() {
                midi.retain_gates();
            }
        }
        let mix = self.cue_bus.click_mix();
        let regular = self.cue_bus.metronome_enabled() && mix.gain > 0.0;
        if let Some(count) = self.declick.count_in.as_mut() {
            let cue = self.cue_bus.current_mix(self.processor.cue_plan());
            if self.telemetry.is_muted()
                || self.telemetry.count_in.cancelled(count.id())
                || !crate::count_in::audible(mix, cue, self.channels)
                || !count.prepare(self.processor.monitor_latency_frames(), mix.gain)
            {
                self.telemetry.cancel_count_in(count.id());
                self.declick.abort_count_in(&mut self.processor);
            }
        }
        let click = (regular || self.declick.count_in.is_some()).then_some(mix.route);
        self.processor.set_metronome(regular, mix.gain);
        self.processor.clear_bus_peaks();
        if let Some(preview) = self.preview.as_mut() {
            preview.begin();
        }
        let exit = if self.channels == 2 {
            match T::as_f32_mut(out) {
                Some(samples) => self.render_direct(samples, click),
                None => self.render_staged(out, click),
            }
        } else {
            self.render_staged(out, click)
        };
        if self.telemetry.is_muted() {
            out.fill(T::SILENCE);
        }
        self.processor.publish_bus_peaks();
        if let Some(preview) = self.preview.as_mut() {
            preview.publish_progress();
        }
        Rendered {
            exit,
            position: self.processor.position(),
            playing: self.processor.is_playing(),
        }
    }

    fn render_direct(&mut self, out: &mut [f32], click: Option<ClickRoute>) -> Exit {
        let (body, tail) = out.split_at_mut(out.len() / 2 * 2);
        tail.fill(0.0);
        let has_cued = self.declick.count_in.is_some() || self.processor.needs_cue_render();
        if has_cued {
            let frames = body.len() / 2;
            let mut exit = Exit::default();
            let mut done = 0;
            let mut taken = 0;
            while done < frames {
                let piece = (frames - done).min(self.cue_stage.len() / 2);
                let slice = &mut body[done * 2..(done + piece) * 2];
                let cue_slice = &mut self.cue_stage[..piece * 2];
                let events = self.midi.as_mut().map_or(&mut [][..], MidiIntake::staged);
                let batch = take_events(events, &mut taken, done, piece);
                self.declick.process_with_cue(
                    &mut self.processor,
                    slice,
                    Some(MonitorBuffers {
                        cue: cue_slice,
                        click: &mut self.click_stage[..piece * 2],
                    }),
                    batch,
                    &self.telemetry,
                );
                exit.merge(clamp_stereo(slice));
                if let Some(preview) = self.preview.as_mut() {
                    preview.mix(cue_slice);
                }
                let cue_mix = self.cue_bus.current_mix(self.processor.cue_plan());
                if let Some(route) = click {
                    route_click(
                        route,
                        cue_mix.output_pair,
                        &self.click_stage[..piece * 2],
                        slice,
                        cue_slice,
                    );
                }
                let cue_peaks = self.cue_bus.process(cue_slice, cue_mix);
                self.telemetry.raise_cue_peaks(cue_peaks);
                if cue_mix.output_pair.unwrap_or(0) == 0 && cue_peaks != [0.0, 0.0] {
                    mix_cue_into(slice, cue_slice);
                }
                done += piece;
            }
            return exit;
        }
        let events = self.midi.as_mut().map_or(&mut [][..], MidiIntake::staged);
        self.declick
            .process(&mut self.processor, body, events, &self.telemetry);
        let exit = clamp_stereo(body);
        if self.preview.is_some() {
            let cue_cap = self.cue_stage.len();
            let cue_mix = self.cue_bus.current_mix(self.processor.cue_plan());
            for chunk in body.chunks_mut(cue_cap) {
                let cue_slice = &mut self.cue_stage[..chunk.len()];
                cue_slice.fill(0.0);
                if let Some(preview) = self.preview.as_mut() {
                    preview.mix(cue_slice);
                }
                let cue_peaks = self.cue_bus.process(cue_slice, cue_mix);
                self.telemetry.raise_cue_peaks(cue_peaks);
                if cue_mix.output_pair.unwrap_or(0) == 0 && cue_peaks != [0.0, 0.0] {
                    mix_cue_into(chunk, cue_slice);
                }
            }
        }
        exit
    }

    fn render_staged<T: DeviceSample>(&mut self, out: &mut [T], click: Option<ClickRoute>) -> Exit {
        let channels = self.channels;
        let frames = out.len() / channels;
        let (body, tail) = out.split_at_mut(frames * channels);
        tail.fill(T::SILENCE);
        let has_cued = self.declick.count_in.is_some() || self.processor.needs_cue_render();
        let mut exit = Exit::default();
        let mut done = 0;
        let mut taken = 0;
        while done < frames {
            let piece = (frames - done).min(self.stage.len() / 2);
            let stage = &mut self.stage[..piece * 2];
            let cue_stage = &mut self.cue_stage[..piece * 2];
            let events = self.midi.as_mut().map_or(&mut [][..], MidiIntake::staged);
            let batch = take_events(events, &mut taken, done, piece);
            if has_cued {
                self.declick.process_with_cue(
                    &mut self.processor,
                    stage,
                    Some(MonitorBuffers {
                        cue: cue_stage,
                        click: &mut self.click_stage[..piece * 2],
                    }),
                    batch,
                    &self.telemetry,
                );
            } else {
                self.declick
                    .process(&mut self.processor, stage, batch, &self.telemetry);
                cue_stage.fill(0.0);
            }
            exit.merge(clamp_stereo(stage));
            if let Some(preview) = self.preview.as_mut() {
                preview.mix(cue_stage);
            }
            let cue_mix = self.cue_bus.current_mix(self.processor.cue_plan());
            if let Some(route) = click.filter(|_| has_cued) {
                route_click(
                    route,
                    cue_mix.output_pair,
                    &self.click_stage[..piece * 2],
                    stage,
                    cue_stage,
                );
            }
            let cue_peaks = self.cue_bus.process(cue_stage, cue_mix);
            self.telemetry.raise_cue_peaks(cue_peaks);
            if let Some(pair) = cue_mix
                .output_pair
                .filter(|&p| channels >= (usize::from(p) + 1) * 2)
            {
                convert_with_cue(
                    stage,
                    cue_stage,
                    &mut body[done * channels..(done + piece) * channels],
                    channels,
                    pair,
                    self.output_frames + done as u64,
                );
            } else {
                if cue_mix.output_pair.unwrap_or(0) == 0 && cue_peaks != [0.0, 0.0] {
                    mix_cue_into(stage, cue_stage);
                }
                convert(
                    stage,
                    &mut body[done * channels..(done + piece) * channels],
                    channels,
                    self.output_frames + done as u64,
                );
            }
            done += piece;
        }
        exit
    }

    fn publish(
        &mut self,
        started: u64,
        ended: u64,
        end_ns: u64,
        frames: u64,
        rendered: Option<Rendered>,
    ) {
        let telemetry = &*self.telemetry;
        telemetry.callbacks.fetch_add(1, Ordering::Relaxed);
        telemetry.frames.fetch_add(frames, Ordering::Relaxed);
        telemetry
            .buffer_frames
            .store(u32::try_from(frames).unwrap_or(u32::MAX), Ordering::Relaxed);
        let duration = ended.saturating_sub(started);
        telemetry
            .max_callback_ns
            .fetch_max(duration, Ordering::Relaxed);
        // Variable block sizes make maximum duration and maximum load independent.
        let cost = duration as f64 * f64::from(self.sample_rate);
        let load = (cost * 100. / (frames as f64 * NANOS_PER_SECOND as f64)) as f32;
        telemetry
            .peak_callback_pct
            .fetch_max(load.to_bits(), Ordering::Relaxed);
        if over_budget(duration, frames, self.sample_rate, 1) {
            telemetry.deadline_misses.fetch_add(1, Ordering::Relaxed);
        }
        if let Some((previous_start, previous_frames)) = self.previous {
            let interval = started.saturating_sub(previous_start);
            if over_budget(interval, previous_frames, self.sample_rate, 2) {
                telemetry.late_callbacks.fetch_add(1, Ordering::Relaxed);
            }
        }
        self.previous = Some((started, frames));
        if let Some(rendered) = rendered {
            telemetry
                .clipped
                .fetch_add(rendered.exit.clipped, Ordering::Relaxed);
            telemetry.raise_peaks(rendered.exit.peak);
            telemetry.playing.store(rendered.playing, Ordering::Relaxed);
            self.output_frames += frames;
            telemetry
                .position
                .store(rendered.position, Ordering::Release);
            let seeking = self.declick.seek_pending() || self.processor.launcher_start_pending();
            telemetry.seek_pending.store(seeking, Ordering::Release);
            telemetry.output_clock.publish(
                (rendered.playing && !seeking).then_some(OutputAnchor {
                    frame: rendered.position,
                    time_ns: end_ns,
                }),
                self.processor.monitor_latency_frames(),
            );
        }
    }
}

// Real-time: audio thread; no allocation, bounded by the block length.
fn clamp_stereo(block: &mut [f32]) -> Exit {
    let mut exit = Exit::default();
    for frame in block.chunks_exact_mut(2) {
        let over = frame[0].abs() > 1.0 || frame[1].abs() > 1.0;
        exit.clipped += u64::from(over);
        for (sample, peak) in frame.iter_mut().zip(&mut exit.peak) {
            let clamped = sample.clamp(-1.0, 1.0);
            *sample = clamped;
            if clamped.abs() > *peak {
                *peak = clamped.abs();
            }
        }
    }
    exit
}

// Monitor the click after the master meter and DSP taps, once per physical pair.
fn route_click(
    route: ClickRoute,
    pair: Option<u16>,
    click: &[f32],
    master: &mut [f32],
    cue: &mut [f32],
) {
    if route != ClickRoute::Cue {
        mix_cue_into(master, click);
    }
    if route == ClickRoute::Cue || (route == ClickRoute::Both && pair.unwrap_or(0) != 0) {
        for (sample, tone) in cue.iter_mut().zip(click) {
            *sample += tone;
        }
    }
}

fn mix_cue_into(master: &mut [f32], cue: &[f32]) {
    for (m, &c) in master.iter_mut().zip(cue.iter()) {
        *m = (*m + c).clamp(-1.0, 1.0);
    }
}

// Real-time: audio thread; no allocation, bounded by the block length.
fn convert<T: DeviceSample>(stage: &[f32], out: &mut [T], channels: usize, first_frame: u64) {
    let frames = stage.chunks_exact(2).zip(out.chunks_exact_mut(channels));
    if channels == 1 {
        for (index, (pair, device)) in frames.enumerate() {
            let frame = first_frame + index as u64;
            device[0] = T::quantise((pair[0] + pair[1]) * 0.5, dither::<T>(frame, 0, 1));
        }
    } else {
        for (index, (pair, device)) in frames.enumerate() {
            let frame = first_frame + index as u64;
            device[0] = T::quantise(pair[0], dither::<T>(frame, 0, channels));
            device[1] = T::quantise(pair[1], dither::<T>(frame, 1, channels));
            device[2..].fill(T::SILENCE);
        }
    }
}

fn convert_with_cue<T: DeviceSample>(
    master: &[f32],
    cue: &[f32],
    out: &mut [T],
    channels: usize,
    cue_pair: u16,
    first_frame: u64,
) {
    let cue_ch0 = usize::from(cue_pair) * 2;
    let cue_ch1 = cue_ch0 + 1;
    let frames = master
        .chunks_exact(2)
        .zip(cue.chunks_exact(2))
        .zip(out.chunks_exact_mut(channels));
    for (index, ((m_pair, c_pair), device)) in frames.enumerate() {
        let frame = first_frame + index as u64;
        device.fill(T::SILENCE);
        if cue_ch0 == 0 {
            device[0] = T::quantise(
                (m_pair[0] + c_pair[0]).clamp(-1.0, 1.0),
                dither::<T>(frame, 0, channels),
            );
            device[1] = T::quantise(
                (m_pair[1] + c_pair[1]).clamp(-1.0, 1.0),
                dither::<T>(frame, 1, channels),
            );
        } else {
            device[0] = T::quantise(m_pair[0], dither::<T>(frame, 0, channels));
            device[1] = T::quantise(m_pair[1], dither::<T>(frame, 1, channels));
            device[cue_ch0] = T::quantise(c_pair[0], dither::<T>(frame, cue_ch0, channels));
            device[cue_ch1] = T::quantise(c_pair[1], dither::<T>(frame, cue_ch1, channels));
        }
    }
}

fn dither<T: DeviceSample>(frame: u64, channel: usize, channels: usize) -> f64 {
    if T::DITHERED {
        tpdf(frame, channel as u64, channels as u64)
    } else {
        0.0
    }
}

// TPDF offset in LSB: the difference of two uniform variates (Lipshitz, Wannamaker and Vanderkooy, JAES 1992).
fn tpdf(frame: u64, channel: u64, channels: u64) -> f64 {
    let counter = frame.wrapping_mul(channels).wrapping_add(channel);
    let bits = splitmix64(DITHER_SEED ^ counter.wrapping_mul(DITHER_STRIDE));
    (f64::from((bits >> 32) as u32) - f64::from(bits as u32)) / TWO_POW_32
}

// SplitMix64 finalizer (Steele, Lea and Flood, OOPSLA 2014).
fn splitmix64(mut value: u64) -> u64 {
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

fn over_budget(elapsed_ns: u64, frames: u64, sample_rate: u32, allowance: u64) -> bool {
    u128::from(elapsed_ns) * u128::from(sample_rate)
        > u128::from(frames) * u128::from(allowance) * NANOS_PER_SECOND
}
