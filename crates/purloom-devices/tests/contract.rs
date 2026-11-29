use purloom_devices::modulator::Tick;
use purloom_devices::{
    check_wire, AsAnyMut, Build, Caps, Conversion, Dir, Domain, DuplicateModule, EffectModule,
    Event, EventBuf, EventKind, Frame, Io, ModuleDef, ModuleDescription, ModuleMigration,
    ModuleRegistry, ModuleRuntime, ParameterDefinition, ParameterId, ParameterSet, PortDesc,
    PortIn, PortOut, Rig, ScopeCap, Slope, StereoEffect, Unit, WireError, MAX_MODULE_PORTS,
};

struct Minimal;

impl ModuleRuntime for Minimal {
    fn process(&mut self, _io: &mut Io<'_>) {}

    fn reset(&mut self) {}
}

#[derive(Clone)]
struct Legacy;

impl StereoEffect for Legacy {
    fn process(&mut self, _left: &mut [f32], _right: &mut [f32]) {}
}

fn io_signatures<'a>(_: &'a ()) {
    let _: fn(Frame, &'a [PortIn<'a>], &'a mut [PortOut<'a>], &'a [Slope]) -> Io<'a> = Io::new;
    let _: for<'s> fn(&'s Io<'a>) -> usize = Io::frames;
    let _: for<'s> fn(&'s Io<'a>) -> Option<Tick> = Io::tick;
    let _: for<'s> fn(&'s Io<'a>) -> i64 = Io::grid;
    let _: for<'s> fn(&'s Io<'a>, usize, usize) -> &'a [f32] = Io::audio_in;
    let _: for<'s> fn(&'s mut Io<'a>, usize, usize) -> &'s mut [f32] = Io::audio_out;
    let _: for<'s> fn(&'s Io<'a>, usize) -> Slope = Io::control_in;
    let _: for<'s> fn(&'s mut Io<'a>, usize, f32) = Io::control_out;
    let _: for<'s> fn(&'s Io<'a>, usize) -> f32 = Io::control_written;
    let _: for<'s> fn(&'s Io<'a>, usize) -> &'a [Event] = Io::events_in;
    let _: for<'s> fn(&'s mut Io<'a>, usize, Event) = Io::event_out;
    let _: for<'s> fn(&'s Io<'a>, usize) -> Slope = Io::param;
    let _: for<'s> fn(&'s Io<'a>, Slope, usize) -> f32 = Io::ramp;
}

#[test]
fn the_function_and_method_signatures_are_as_contracted() {
    type Lookup = for<'s> fn(&'s ModuleRegistry, &str, u32) -> Option<&'s ModuleDef>;
    let _: for<'s> fn(&'s ModuleDescription, &str) -> Option<PortDesc> = ModuleDescription::port;
    let _: fn(ParameterDefinition) -> ParameterDefinition = ParameterDefinition::rebuilds;
    let _: fn(&ParameterDefinition) -> bool = ParameterDefinition::is_live;
    let _: fn(&mut ModuleRegistry, ModuleDef) -> Result<(), DuplicateModule> =
        ModuleRegistry::register_module;
    let _: Lookup = ModuleRegistry::module;
    let _: fn(&mut ModuleRegistry, &'static str, u32, u32, ModuleMigration) =
        ModuleRegistry::register_migration;
    let _: for<'s> fn(&'s ModuleRegistry, &str, u32, u32) -> Option<&'s ModuleMigration> =
        ModuleRegistry::migration;
    let _: fn(&PortDesc, &PortDesc) -> Result<Conversion, WireError> = check_wire;
    let _: fn(usize) -> EventBuf = EventBuf::new;
    let _: fn(&mut EventBuf, Event) = EventBuf::push;
    let _: fn(&mut EventBuf) = EventBuf::clear;
    let _: for<'s> fn(&'s EventBuf) -> &'s [Event] = EventBuf::as_slice;
    let _: fn(&mut Minimal) -> &mut dyn std::any::Any = <Minimal as AsAnyMut>::as_any_mut;
    let _: fn(&mut Minimal, &mut Io<'_>) = <Minimal as ModuleRuntime>::process;
    let _: fn(&mut Minimal) = <Minimal as ModuleRuntime>::reset;
    let _: fn(&Minimal) -> u64 = <Minimal as ModuleRuntime>::tail_frames;
    let _: fn(&Minimal) -> bool = <Minimal as ModuleRuntime>::active;
    let _: fn(&mut Minimal, &mut dyn ModuleRuntime) -> bool = <Minimal as ModuleRuntime>::adopt;
    let _: fn(&mut Legacy, &[f32]) = <Legacy as StereoEffect>::set_params;
    let _: fn(Legacy, &[f32]) -> EffectModule<Legacy> = EffectModule::new;
    let _: Box<dyn ModuleRuntime> = Box::new(EffectModule::new(Legacy, &[]));
    let _: fn(&ModuleDescription, u32) -> Rig = Rig::new;
    let _: fn(&mut Rig, usize, usize, &[f32]) = Rig::feed_audio;
    let _: fn(&mut Rig, usize, Event) = Rig::push_event;
    let _: fn(&mut Rig, &mut dyn ModuleRuntime, usize) = Rig::run;
    let _: for<'s> fn(&'s Rig, usize, usize) -> &'s [f32] = Rig::audio_out;
    let _: for<'s> fn(&'s Rig, usize) -> &'s [Event] = Rig::events_out;
    io_signatures(&());
}

macro_rules! fields {
    ($value:expr => $name:ident { $($field:ident: $ty:ty),* }) => {{
        let $name { $($field),* } = $value;
        $(let _: $ty = $field;)*
    }};
}

#[test]
fn the_data_types_have_exactly_the_contracted_fields() {
    let def = ModuleRegistry::builtin()
        .module("purloom.gain", 1)
        .unwrap()
        .clone();
    fields!(def.description.ports[0].clone() => PortDesc { id: ParameterId, name: Box<str>, domain: Domain, dir: Dir, unit: Unit, channels: u8, fallback: bool });
    fields!(def.description.caps => Caps { scope: ScopeCap, latency_frames: u32, cost: u32, state_bytes: u32 });
    fields!(def.description.clone() => ModuleDescription { kind: &'static str, version: u32, ports: Box<[PortDesc]>, params: ParameterSet, caps: Caps, asset_slots: &[&str], note_range: Option<[&str; 2]> });
    fields!(def => ModuleDef { description: ModuleDescription, build: fn(&Build<'_>) -> Box<dyn ModuleRuntime> });
    let build = Build {
        rate: 1,
        values: &[],
        instance: 2,
        voice: 3,
        assets: &[],
    };
    fields!(build => Build { rate: u32, values: &[f32], instance: u64, voice: u16, assets: &[(&str, std::sync::Arc<purloom_audio_io::Pcm>)] });
    let event = Event {
        frame: -1,
        kind: EventKind::Trigger,
        note: 5,
        key: 60,
        value: 0.5,
    };
    fields!(event => Event { frame: i64, kind: EventKind, note: u64, key: u8, value: f32 });
    fields!(Slope::default() => Slope { from: f32, to: f32 });
    let frame = Frame {
        frames: 1,
        offset: 2,
        length: 3,
        tick: Some(Tick::free(1)),
        grid: 4,
    };
    fields!(frame => Frame { frames: u32, offset: u32, length: u32, tick: Option<Tick>, grid: i64 });
    fields!(ModuleMigration::default() => ModuleMigration { renames: Vec<(&'static str, &'static str)>, port_renames: Vec<(&'static str, &'static str)>, dropped: Vec<&'static str> });
    let (mut left, mut right, mut events) = ([0.0f32], [0.0f32], EventBuf::new(1));
    let out = PortOut {
        audio: [&mut left, &mut right],
        control: 0.5,
        events: &mut events,
    };
    fields!(out => PortOut { audio: [&mut [f32]; 2], control: f32, events: &mut EventBuf });
    let silence: [&[f32]; 2] = [&[], &[]];
    let input = PortIn {
        audio: silence,
        control: Slope::default(),
        events: &[],
    };
    fields!(input => PortIn { audio: [&[f32]; 2], control: Slope, events: &[Event] });
    assert_eq!(MAX_MODULE_PORTS, 16);
}

#[test]
fn the_enums_have_exactly_the_contracted_variants() {
    use Unit::*;
    match (Domain::Audio, Dir::In, ScopeCap::Global, Conversion::Direct) {
        (Domain::Audio | Domain::Control | Domain::Event, Dir::In | Dir::Out, _, _) => {}
    }
    match ScopeCap::Global {
        ScopeCap::Global | ScopeCap::Voice | ScopeCap::Either | ScopeCap::Reduce => {}
    }
    match EventKind::Trigger {
        EventKind::NoteOn | EventKind::NoteOff | EventKind::Sustain => {}
        EventKind::AllNotesOff | EventKind::AllSoundOff | EventKind::Trigger => {}
        EventKind::PitchBend | EventKind::Timbre | EventKind::Pressure => {}
    }
    match (Conversion::Mean, WireError::UnknownPort) {
        (Conversion::Direct | Conversion::Ramp | Conversion::Sample, _) => {}
        (Conversion::Duplicate | Conversion::Mean, WireError::Direction | WireError::Domain) => {}
        (_, WireError::Channels | WireError::UnknownPort) => {}
    }
    match Unit::Any {
        Unitless | Hertz | Seconds | Decibels | Percent | Ratio | Semitones | Bipolar | Beats => {}
        Any => {}
    }
}

#[test]
fn trait_defaults_and_bounds_are_as_contracted() {
    fn send<T: ?Sized + Send>() {}
    fn any<T: ?Sized + AsAnyMut>() {}
    send::<dyn ModuleRuntime>();
    any::<dyn ModuleRuntime>();
    any::<Box<dyn ModuleRuntime>>();
    let (mut minimal, mut other) = (Minimal, Minimal);
    assert_eq!((minimal.tail_frames(), minimal.active()), (0, false));
    assert!(!minimal.adopt(&mut other));
    Legacy.set_params(&[1.0]);
    let mut value = 5u32;
    assert_eq!(value.as_any_mut().downcast_mut::<u32>(), Some(&mut 5));
}
