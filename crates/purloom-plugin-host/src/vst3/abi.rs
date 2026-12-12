use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;

use crate::supervisor::decode_midi_channel_message;
use crate::supervisor::DecodedMidiMessage;
use crate::types::{Event, EventKind};
use crate::vst3::{Vst3EditEvent, Vst3ParamPoint};

pub type TBool = u8;
pub type Char8 = c_char;
pub type Char16 = u16;
pub type TResult = i32;
pub type Tuid = [u8; 16];
pub type FidString = *const c_char;
pub type ParamId = u32;
pub type ParamValue = f64;
pub type MediaType = i32;
pub type BusDirection = i32;
pub type BusType = i32;
pub type IoMode = i32;
pub type SpeakerArrangement = u64;
pub type SampleRate = f64;
pub type TSamples = i64;
pub type TQuarterNotes = f64;

#[cfg(windows)]
pub const K_NO_INTERFACE: TResult = 0x8000_4002_u32 as i32;
#[cfg(not(windows))]
pub const K_NO_INTERFACE: TResult = -1;

pub const K_RESULT_OK: TResult = 0;
pub const K_RESULT_TRUE: TResult = 0;
pub const K_RESULT_FALSE: TResult = 1;

#[cfg(windows)]
pub const K_INVALID_ARGUMENT: TResult = 0x8007_0057_u32 as i32;
#[cfg(not(windows))]
pub const K_INVALID_ARGUMENT: TResult = 2;

#[cfg(windows)]
pub const K_NOT_IMPLEMENTED: TResult = 0x8000_4001_u32 as i32;
#[cfg(not(windows))]
pub const K_NOT_IMPLEMENTED: TResult = 3;

#[cfg(windows)]
pub const K_INTERNAL_ERROR: TResult = 0x8000_4005_u32 as i32;
#[cfg(not(windows))]
pub const K_INTERNAL_ERROR: TResult = 4;

#[cfg(windows)]
pub const K_NOT_INITIALIZED: TResult = 0x8000_FFFF_u32 as i32;
#[cfg(not(windows))]
pub const K_NOT_INITIALIZED: TResult = 5;

#[cfg(windows)]
pub const K_OUT_OF_MEMORY: TResult = 0x8007_000E_u32 as i32;
#[cfg(not(windows))]
pub const K_OUT_OF_MEMORY: TResult = 6;

pub const K_AUDIO: MediaType = 0;
pub const K_EVENT: MediaType = 1;

pub const K_INPUT: BusDirection = 0;
pub const K_OUTPUT: BusDirection = 1;

pub const K_MAIN: BusType = 0;
pub const K_AUX: BusType = 1;

pub const K_SIMPLE: IoMode = 0;
pub const K_ADVANCED: IoMode = 1;
pub const K_OFFLINE_PROCESSING: IoMode = 2;

pub const K_REALTIME: i32 = 0;
pub const K_PREFETCH: i32 = 1;
pub const K_OFFLINE: i32 = 2;

pub const K_SAMPLE_32: i32 = 0;
pub const K_SAMPLE_64: i32 = 1;

pub const SPEAKER_ARR_EMPTY: SpeakerArrangement = 0;
pub const SPEAKER_ARR_STEREO: SpeakerArrangement = (1 << 0) | (1 << 1);
pub const SPEAKER_ARR_MONO: SpeakerArrangement = 1 << 19;

pub const K_IB_SEEK_SET: i32 = 0;
pub const K_IB_SEEK_CUR: i32 = 1;
pub const K_IB_SEEK_END: i32 = 2;

pub const K_RELOAD_COMPONENT: u32 = 1 << 0;
pub const K_IO_CHANGED: u32 = 1 << 1;
pub const K_PARAM_VALUES_CHANGED: u32 = 1 << 2;
pub const K_LATENCY_CHANGED: u32 = 1 << 3;
pub const K_PARAM_TITLES_CHANGED: u32 = 1 << 4;
pub const K_MIDI_CC_ASSIGNMENT_CHANGED: u32 = 1 << 5;
pub const K_NOTE_EXPRESSION_CHANGED: u32 = 1 << 6;
pub const K_IO_TITLES_CHANGED: u32 = 1 << 7;
pub const K_PREFETCHABLE_SUPPORT_CHANGED: u32 = 1 << 8;
pub const K_ROUTING_INFO_CHANGED: u32 = 1 << 9;

pub const K_NOTE_ON_EVENT: u16 = 0;
pub const K_NOTE_OFF_EVENT: u16 = 1;
pub const K_DATA_EVENT: u16 = 2;
pub const K_POLY_PRESSURE_EVENT: u16 = 3;

pub const K_EVENT_IS_LIVE: u16 = 1 << 0;

pub const VST3_AUDIO_MODULE_CLASS: &str = "Audio Module Class";
pub const VST3_COMPONENT_CONTROLLER_CLASS: &str = "Component Controller Class";

#[must_use]
pub const fn tuid_from_u32s_unix(l1: u32, l2: u32, l3: u32, l4: u32) -> Tuid {
    [
        (l1 >> 24) as u8,
        (l1 >> 16) as u8,
        (l1 >> 8) as u8,
        l1 as u8,
        (l2 >> 24) as u8,
        (l2 >> 16) as u8,
        (l2 >> 8) as u8,
        l2 as u8,
        (l3 >> 24) as u8,
        (l3 >> 16) as u8,
        (l3 >> 8) as u8,
        l3 as u8,
        (l4 >> 24) as u8,
        (l4 >> 16) as u8,
        (l4 >> 8) as u8,
        l4 as u8,
    ]
}

#[must_use]
pub const fn tuid_from_u32s_windows(l1: u32, l2: u32, l3: u32, l4: u32) -> Tuid {
    [
        l1 as u8,
        (l1 >> 8) as u8,
        (l1 >> 16) as u8,
        (l1 >> 24) as u8,
        (l2 >> 16) as u8,
        (l2 >> 24) as u8,
        l2 as u8,
        (l2 >> 8) as u8,
        (l3 >> 24) as u8,
        (l3 >> 16) as u8,
        (l3 >> 8) as u8,
        l3 as u8,
        (l4 >> 24) as u8,
        (l4 >> 16) as u8,
        (l4 >> 8) as u8,
        l4 as u8,
    ]
}

#[must_use]
pub const fn tuid_from_u32s(l1: u32, l2: u32, l3: u32, l4: u32) -> Tuid {
    #[cfg(windows)]
    {
        tuid_from_u32s_windows(l1, l2, l3, l4)
    }
    #[cfg(not(windows))]
    {
        tuid_from_u32s_unix(l1, l2, l3, l4)
    }
}

#[must_use]
pub fn tuid_to_hex(tuid: &Tuid) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(32);
    for &b in tuid {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

#[must_use]
pub fn tuid_from_hex(hex: &str) -> Option<Tuid> {
    let bytes = hex.as_bytes();
    if bytes.len() != 32 {
        return None;
    }
    let mut out = [0_u8; 16];
    for (i, chunk) in bytes.chunks_exact(2).enumerate() {
        let hi = hex_nibble(chunk[0])?;
        let lo = hex_nibble(chunk[1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub const IID_FUNKNOWN: Tuid = tuid_from_u32s(0x00000000, 0x00000000, 0xC0000000, 0x00000046);
pub const IID_IPLUGIN_BASE: Tuid = tuid_from_u32s(0x22888DDB, 0x156E45AE, 0x8358B348, 0x08190625);
pub const IID_IPLUGIN_FACTORY: Tuid =
    tuid_from_u32s(0x7A4D811C, 0x52114A1F, 0xAED9D2EE, 0x0B43BF9F);
pub const IID_IPLUGIN_FACTORY2: Tuid =
    tuid_from_u32s(0x0007B650, 0xF24B4C0B, 0xA464EDB9, 0xF00B2ABB);
pub const IID_IPLUGIN_FACTORY3: Tuid =
    tuid_from_u32s(0x4555A2AB, 0xC1234E57, 0x9B122910, 0x36878931);
pub const IID_IBSTREAM: Tuid = tuid_from_u32s(0xC3BF6EA2, 0x30994EF5, 0x9B6BF990, 0x1EE33E9B);
pub const IID_ICOMPONENT: Tuid = tuid_from_u32s(0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802);
pub const IID_IAUDIO_PROCESSOR: Tuid =
    tuid_from_u32s(0x42043F99, 0xB7DA453C, 0xA569E79D, 0x9AAEC33D);
pub const IID_IEDIT_CONTROLLER: Tuid =
    tuid_from_u32s(0xDCD7BBE3, 0x7742448D, 0xA874AACC, 0x979C759E);
pub const IID_ICOMPONENT_HANDLER: Tuid =
    tuid_from_u32s(0x93A0BEA3, 0x0BD045DB, 0x8E890B0C, 0xC1E46AC6);
pub const IID_ICONNECTION_POINT: Tuid =
    tuid_from_u32s(0x70A4156F, 0x6E6E4026, 0x989148BF, 0xAA60D8D1);
pub const IID_IHOST_APPLICATION: Tuid =
    tuid_from_u32s(0x58E595CC, 0xDB2D4969, 0x8B6AAF8C, 0x36A664E5);
pub const IID_IPARAMETER_CHANGES: Tuid =
    tuid_from_u32s(0xA4779663, 0x0BB64A56, 0xB44384A8, 0x466FEB9D);
pub const IID_IPARAM_VALUE_QUEUE: Tuid =
    tuid_from_u32s(0x01263A18, 0xED074F6F, 0x98C9D356, 0x4686F9BA);
pub const IID_IEVENT_LIST: Tuid = tuid_from_u32s(0x3A2C4214, 0x346349FE, 0xB2C4F397, 0xB9695A44);

#[cfg(windows)]
macro_rules! vst3_fn {
    (fn($($arg:ident : $ty:ty),* $(,)?) -> $ret:ty) => {
        unsafe extern "system" fn($($arg: $ty),*) -> $ret
    };
    (fn($($arg:ident : $ty:ty),* $(,)?)) => {
        unsafe extern "system" fn($($arg: $ty),*)
    };
}

#[cfg(not(windows))]
macro_rules! vst3_fn {
    (fn($($arg:ident : $ty:ty),* $(,)?) -> $ret:ty) => {
        unsafe extern "C" fn($($arg: $ty),*) -> $ret
    };
    (fn($($arg:ident : $ty:ty),* $(,)?)) => {
        unsafe extern "C" fn($($arg: $ty),*)
    };
}

#[cfg(windows)]
macro_rules! vst3_cb {
    (fn $name:ident ($($arg:ident : $ty:ty),* $(,)?) -> $ret:ty $body:block) => {
        unsafe extern "system" fn $name($($arg: $ty),*) -> $ret $body
    };
}

#[cfg(not(windows))]
macro_rules! vst3_cb {
    (fn $name:ident ($($arg:ident : $ty:ty),* $(,)?) -> $ret:ty $body:block) => {
        unsafe extern "C" fn $name($($arg: $ty),*) -> $ret $body
    };
}

#[repr(C)]
pub struct FUnknownVtbl {
    pub query_interface:
        vst3_fn!(fn(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult),
    pub add_ref: vst3_fn!(fn(this: *mut c_void) -> u32),
    pub release: vst3_fn!(fn(this: *mut c_void) -> u32),
}

#[repr(C)]
pub struct FUnknown {
    pub vtbl: *const FUnknownVtbl,
}

#[repr(C)]
pub struct IPluginBaseVtbl {
    pub base: FUnknownVtbl,
    pub initialize: vst3_fn!(fn(this: *mut c_void, context: *mut c_void) -> TResult),
    pub terminate: vst3_fn!(fn(this: *mut c_void) -> TResult),
}

#[repr(C)]
pub struct IPluginBase {
    pub vtbl: *const IPluginBaseVtbl,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PFactoryInfo {
    pub vendor: [Char8; 64],
    pub url: [Char8; 256],
    pub email: [Char8; 128],
    pub flags: i32,
}

impl Default for PFactoryInfo {
    fn default() -> Self {
        Self {
            vendor: [0; 64],
            url: [0; 256],
            email: [0; 128],
            flags: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PClassInfo {
    pub cid: Tuid,
    pub cardinality: i32,
    pub category: [Char8; 32],
    pub name: [Char8; 64],
}

impl Default for PClassInfo {
    fn default() -> Self {
        Self {
            cid: [0; 16],
            cardinality: 0,
            category: [0; 32],
            name: [0; 64],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PClassInfo2 {
    pub cid: Tuid,
    pub cardinality: i32,
    pub category: [Char8; 32],
    pub name: [Char8; 64],
    pub class_flags: u32,
    pub sub_categories: [Char8; 128],
    pub vendor: [Char8; 64],
    pub version: [Char8; 64],
    pub sdk_version: [Char8; 64],
}

impl Default for PClassInfo2 {
    fn default() -> Self {
        Self {
            cid: [0; 16],
            cardinality: 0,
            category: [0; 32],
            name: [0; 64],
            class_flags: 0,
            sub_categories: [0; 128],
            vendor: [0; 64],
            version: [0; 64],
            sdk_version: [0; 64],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PClassInfoW {
    pub cid: Tuid,
    pub cardinality: i32,
    pub category: [Char8; 32],
    pub name: [Char16; 64],
    pub class_flags: u32,
    pub sub_categories: [Char8; 128],
    pub vendor: [Char16; 64],
    pub version: [Char16; 64],
    pub sdk_version: [Char16; 64],
}

impl Default for PClassInfoW {
    fn default() -> Self {
        Self {
            cid: [0; 16],
            cardinality: 0,
            category: [0; 32],
            name: [0; 64],
            class_flags: 0,
            sub_categories: [0; 128],
            vendor: [0; 64],
            version: [0; 64],
            sdk_version: [0; 64],
        }
    }
}

#[repr(C)]
pub struct IPluginFactoryVtbl {
    pub base: FUnknownVtbl,
    pub get_factory_info: vst3_fn!(fn(this: *mut c_void, info: *mut PFactoryInfo) -> TResult),
    pub count_classes: vst3_fn!(fn(this: *mut c_void) -> i32),
    pub get_class_info:
        vst3_fn!(fn(this: *mut c_void, index: i32, info: *mut PClassInfo) -> TResult),
    pub create_instance: vst3_fn!(
        fn(this: *mut c_void, cid: FidString, iid: FidString, obj: *mut *mut c_void) -> TResult
    ),
}

#[repr(C)]
pub struct IPluginFactory {
    pub vtbl: *const IPluginFactoryVtbl,
}

#[repr(C)]
pub struct IPluginFactory2Vtbl {
    pub base: IPluginFactoryVtbl,
    pub get_class_info2:
        vst3_fn!(fn(this: *mut c_void, index: i32, info: *mut PClassInfo2) -> TResult),
}

#[repr(C)]
pub struct IPluginFactory2 {
    pub vtbl: *const IPluginFactory2Vtbl,
}

#[repr(C)]
pub struct IPluginFactory3Vtbl {
    pub base: IPluginFactory2Vtbl,
    pub get_class_info_unicode:
        vst3_fn!(fn(this: *mut c_void, index: i32, info: *mut PClassInfoW) -> TResult),
    pub set_host_context: vst3_fn!(fn(this: *mut c_void, context: *mut c_void) -> TResult),
}

#[repr(C)]
pub struct IPluginFactory3 {
    pub vtbl: *const IPluginFactory3Vtbl,
}

#[repr(C)]
pub struct IBStreamVtbl {
    pub base: FUnknownVtbl,
    pub read: vst3_fn!(
        fn(
            this: *mut c_void,
            buffer: *mut c_void,
            num_bytes: i32,
            num_bytes_read: *mut i32,
        ) -> TResult
    ),
    pub write: vst3_fn!(
        fn(
            this: *mut c_void,
            buffer: *const c_void,
            num_bytes: i32,
            num_bytes_written: *mut i32,
        ) -> TResult
    ),
    pub seek: vst3_fn!(fn(this: *mut c_void, pos: i64, mode: i32, result: *mut i64) -> TResult),
    pub tell: vst3_fn!(fn(this: *mut c_void, pos: *mut i64) -> TResult),
}

#[repr(C)]
pub struct IBStream {
    pub vtbl: *const IBStreamVtbl,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct RoutingInfo {
    pub media_type: MediaType,
    pub bus_index: i32,
    pub channel: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct BusInfo {
    pub media_type: MediaType,
    pub direction: BusDirection,
    pub channel_count: i32,
    pub name: [Char16; 128],
    pub bus_type: BusType,
    pub flags: u32,
}

impl Default for BusInfo {
    fn default() -> Self {
        Self {
            media_type: 0,
            direction: 0,
            channel_count: 0,
            name: [0; 128],
            bus_type: 0,
            flags: 0,
        }
    }
}

#[repr(C)]
pub struct IComponentVtbl {
    pub base: IPluginBaseVtbl,
    pub get_controller_class_id: vst3_fn!(fn(this: *mut c_void, class_id: *mut Tuid) -> TResult),
    pub set_io_mode: vst3_fn!(fn(this: *mut c_void, mode: IoMode) -> TResult),
    pub get_bus_count:
        vst3_fn!(fn(this: *mut c_void, media_type: MediaType, dir: BusDirection) -> i32),
    pub get_bus_info: vst3_fn!(
        fn(
            this: *mut c_void,
            media_type: MediaType,
            dir: BusDirection,
            index: i32,
            bus: *mut BusInfo,
        ) -> TResult
    ),
    pub get_routing_info: vst3_fn!(
        fn(this: *mut c_void, in_info: *mut RoutingInfo, out_info: *mut RoutingInfo) -> TResult
    ),
    pub activate_bus: vst3_fn!(
        fn(
            this: *mut c_void,
            media_type: MediaType,
            dir: BusDirection,
            index: i32,
            state: TBool,
        ) -> TResult
    ),
    pub set_active: vst3_fn!(fn(this: *mut c_void, state: TBool) -> TResult),
    pub set_state: vst3_fn!(fn(this: *mut c_void, state: *mut c_void) -> TResult),
    pub get_state: vst3_fn!(fn(this: *mut c_void, state: *mut c_void) -> TResult),
}

#[repr(C)]
pub struct IComponent {
    pub vtbl: *const IComponentVtbl,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ProcessSetup {
    pub process_mode: i32,
    pub symbolic_sample_size: i32,
    pub max_samples_per_block: i32,
    pub sample_rate: SampleRate,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union AudioBusBuffersData {
    pub channel_buffers32: *mut *mut f32,
    pub channel_buffers64: *mut *mut f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AudioBusBuffers {
    pub num_channels: i32,
    pub silence_flags: u64,
    pub data: AudioBusBuffersData,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Chord {
    pub key_note: u8,
    pub root_note: u8,
    pub chord_mask: i16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct FrameRate {
    pub frames_per_second: u32,
    pub flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ProcessContext {
    pub state: u32,
    pub sample_rate: f64,
    pub project_time_samples: TSamples,
    pub system_time: i64,
    pub continous_time_samples: TSamples,
    pub project_time_music: TQuarterNotes,
    pub bar_position_music: TQuarterNotes,
    pub cycle_start_music: TQuarterNotes,
    pub cycle_end_music: TQuarterNotes,
    pub tempo: f64,
    pub time_sig_numerator: i32,
    pub time_sig_denominator: i32,
    pub chord: Chord,
    pub smpte_offset_subframes: i32,
    pub frame_rate: FrameRate,
    pub samples_to_next_clock: i32,
}

impl ProcessContext {
    #[must_use]
    pub const fn new(sample_rate: f64) -> Self {
        Self {
            state: 0,
            sample_rate,
            project_time_samples: 0,
            system_time: 0,
            continous_time_samples: 0,
            project_time_music: 0.0,
            bar_position_music: 0.0,
            cycle_start_music: 0.0,
            cycle_end_music: 0.0,
            tempo: 120.0,
            time_sig_numerator: 4,
            time_sig_denominator: 4,
            chord: Chord {
                key_note: 0,
                root_note: 0,
                chord_mask: 0,
            },
            smpte_offset_subframes: 0,
            frame_rate: FrameRate {
                frames_per_second: 30,
                flags: 0,
            },
            samples_to_next_clock: 0,
        }
    }
}

#[repr(C)]
pub struct ProcessData {
    pub process_mode: i32,
    pub symbolic_sample_size: i32,
    pub num_samples: i32,
    pub num_inputs: i32,
    pub num_outputs: i32,
    pub inputs: *mut AudioBusBuffers,
    pub outputs: *mut AudioBusBuffers,
    pub input_parameter_changes: *mut c_void,
    pub output_parameter_changes: *mut c_void,
    pub input_events: *mut c_void,
    pub output_events: *mut c_void,
    pub process_context: *mut ProcessContext,
}

#[repr(C)]
pub struct IAudioProcessorVtbl {
    pub base: FUnknownVtbl,
    pub set_bus_arrangements: vst3_fn!(
        fn(
            this: *mut c_void,
            inputs: *mut SpeakerArrangement,
            num_ins: i32,
            outputs: *mut SpeakerArrangement,
            num_outs: i32,
        ) -> TResult
    ),
    pub get_bus_arrangement: vst3_fn!(
        fn(
            this: *mut c_void,
            dir: BusDirection,
            index: i32,
            arr: *mut SpeakerArrangement,
        ) -> TResult
    ),
    pub can_process_sample_size:
        vst3_fn!(fn(this: *mut c_void, symbolic_sample_size: i32) -> TResult),
    pub get_latency_samples: vst3_fn!(fn(this: *mut c_void) -> u32),
    pub setup_processing: vst3_fn!(fn(this: *mut c_void, setup: *mut ProcessSetup) -> TResult),
    pub set_processing: vst3_fn!(fn(this: *mut c_void, state: TBool) -> TResult),
    pub process: vst3_fn!(fn(this: *mut c_void, data: *mut ProcessData) -> TResult),
    pub get_tail_samples: vst3_fn!(fn(this: *mut c_void) -> u32),
}

#[repr(C)]
pub struct IAudioProcessor {
    pub vtbl: *const IAudioProcessorVtbl,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ParameterInfo {
    pub id: ParamId,
    pub title: [Char16; 128],
    pub short_title: [Char16; 128],
    pub units: [Char16; 128],
    pub step_count: i32,
    pub default_normalized_value: ParamValue,
    pub unit_id: i32,
    pub flags: i32,
}

impl Default for ParameterInfo {
    fn default() -> Self {
        Self {
            id: 0,
            title: [0; 128],
            short_title: [0; 128],
            units: [0; 128],
            step_count: 0,
            default_normalized_value: 0.0,
            unit_id: 0,
            flags: 0,
        }
    }
}

#[repr(C)]
pub struct IEditControllerVtbl {
    pub base: IPluginBaseVtbl,
    pub set_component_state: vst3_fn!(fn(this: *mut c_void, state: *mut c_void) -> TResult),
    pub set_state: vst3_fn!(fn(this: *mut c_void, state: *mut c_void) -> TResult),
    pub get_state: vst3_fn!(fn(this: *mut c_void, state: *mut c_void) -> TResult),
    pub get_parameter_count: vst3_fn!(fn(this: *mut c_void) -> i32),
    pub get_parameter_info:
        vst3_fn!(fn(this: *mut c_void, param_index: i32, info: *mut ParameterInfo) -> TResult),
    pub get_param_string_by_value: vst3_fn!(
        fn(
            this: *mut c_void,
            id: ParamId,
            value_normalized: ParamValue,
            string: *mut [Char16; 128],
        ) -> TResult
    ),
    pub get_param_value_by_string: vst3_fn!(
        fn(
            this: *mut c_void,
            id: ParamId,
            string: *const Char16,
            value_normalized: *mut ParamValue,
        ) -> TResult
    ),
    pub normalized_param_to_plain:
        vst3_fn!(fn(this: *mut c_void, id: ParamId, value_normalized: ParamValue) -> ParamValue),
    pub plain_param_to_normalized:
        vst3_fn!(fn(this: *mut c_void, id: ParamId, plain_value: ParamValue) -> ParamValue),
    pub get_param_normalized: vst3_fn!(fn(this: *mut c_void, id: ParamId) -> ParamValue),
    pub set_param_normalized:
        vst3_fn!(fn(this: *mut c_void, id: ParamId, value: ParamValue) -> TResult),
    pub set_component_handler: vst3_fn!(fn(this: *mut c_void, handler: *mut c_void) -> TResult),
    pub create_view: vst3_fn!(fn(this: *mut c_void, name: FidString) -> *mut c_void),
}

#[repr(C)]
pub struct IEditController {
    pub vtbl: *const IEditControllerVtbl,
}

#[repr(C)]
pub struct IConnectionPointVtbl {
    pub base: FUnknownVtbl,
    pub connect: vst3_fn!(fn(this: *mut c_void, other: *mut c_void) -> TResult),
    pub disconnect: vst3_fn!(fn(this: *mut c_void, other: *mut c_void) -> TResult),
    pub notify: vst3_fn!(fn(this: *mut c_void, message: *mut c_void) -> TResult),
}

#[repr(C)]
pub struct IConnectionPoint {
    pub vtbl: *const IConnectionPointVtbl,
}

#[repr(C)]
pub struct IHostApplicationVtbl {
    pub base: FUnknownVtbl,
    pub get_name: vst3_fn!(fn(this: *mut c_void, name: *mut [Char16; 128]) -> TResult),
    pub create_instance: vst3_fn!(
        fn(this: *mut c_void, cid: *mut Tuid, iid: *mut Tuid, obj: *mut *mut c_void) -> TResult
    ),
}

#[repr(C)]
pub struct IHostApplication {
    pub vtbl: *const IHostApplicationVtbl,
}

#[repr(C)]
pub struct IComponentHandlerVtbl {
    pub base: FUnknownVtbl,
    pub begin_edit: vst3_fn!(fn(this: *mut c_void, id: ParamId) -> TResult),
    pub perform_edit:
        vst3_fn!(fn(this: *mut c_void, id: ParamId, value_normalized: ParamValue) -> TResult),
    pub end_edit: vst3_fn!(fn(this: *mut c_void, id: ParamId) -> TResult),
    pub restart_component: vst3_fn!(fn(this: *mut c_void, flags: i32) -> TResult),
}

#[repr(C)]
pub struct IComponentHandler {
    pub vtbl: *const IComponentHandlerVtbl,
}

#[repr(C)]
pub struct IParamValueQueueVtbl {
    pub base: FUnknownVtbl,
    pub get_parameter_id: vst3_fn!(fn(this: *mut c_void) -> ParamId),
    pub get_point_count: vst3_fn!(fn(this: *mut c_void) -> i32),
    pub get_point: vst3_fn!(
        fn(
            this: *mut c_void,
            index: i32,
            sample_offset: *mut i32,
            value: *mut ParamValue,
        ) -> TResult
    ),
    pub add_point: vst3_fn!(
        fn(this: *mut c_void, sample_offset: i32, value: ParamValue, index: *mut i32) -> TResult
    ),
}

#[repr(C)]
pub struct IParamValueQueue {
    pub vtbl: *const IParamValueQueueVtbl,
}

#[repr(C)]
pub struct IParameterChangesVtbl {
    pub base: FUnknownVtbl,
    pub get_parameter_count: vst3_fn!(fn(this: *mut c_void) -> i32),
    pub get_parameter_data: vst3_fn!(fn(this: *mut c_void, index: i32) -> *mut c_void),
    pub add_parameter_data:
        vst3_fn!(fn(this: *mut c_void, id: *const ParamId, index: *mut i32) -> *mut c_void),
}

#[repr(C)]
pub struct IParameterChanges {
    pub vtbl: *const IParameterChangesVtbl,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vst3NoteOnEvent {
    pub channel: i16,
    pub pitch: i16,
    pub tuning: f32,
    pub velocity: f32,
    pub length: i32,
    pub note_id: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vst3NoteOffEvent {
    pub channel: i16,
    pub pitch: i16,
    pub velocity: f32,
    pub note_id: i32,
    pub tuning: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vst3PolyPressureEvent {
    pub channel: i16,
    pub pitch: i16,
    pub pressure: f32,
    pub note_id: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Vst3DataEvent {
    pub size: u32,
    pub r#type: u32,
    pub bytes: *const u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Vst3NoteExpressionValueEvent {
    pub type_id: u32,
    pub note_id: i32,
    pub value: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Vst3NoteExpressionTextEvent {
    pub type_id: u32,
    pub note_id: i32,
    pub text_len: u32,
    pub text: *const Char16,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union Vst3EventData {
    pub note_on: Vst3NoteOnEvent,
    pub note_off: Vst3NoteOffEvent,
    pub data: Vst3DataEvent,
    pub poly_pressure: Vst3PolyPressureEvent,
    pub note_expression_value: Vst3NoteExpressionValueEvent,
    pub note_expression_text: Vst3NoteExpressionTextEvent,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Vst3Event {
    pub bus_index: i32,
    pub sample_offset: i32,
    pub ppq_position: TQuarterNotes,
    pub flags: u16,
    pub r#type: u16,
    pub data: Vst3EventData,
}

#[repr(C)]
pub struct IEventListVtbl {
    pub base: FUnknownVtbl,
    pub get_event_count: vst3_fn!(fn(this: *mut c_void) -> i32),
    pub get_event: vst3_fn!(fn(this: *mut c_void, index: i32, e: *mut Vst3Event) -> TResult),
    pub add_event: vst3_fn!(fn(this: *mut c_void, e: *mut Vst3Event) -> TResult),
}

#[repr(C)]
pub struct IEventList {
    pub vtbl: *const IEventListVtbl,
}

// =========================================================================
// Host COM Object: IHostApplication
// =========================================================================

#[repr(C)]
pub struct HostApplication {
    vtbl: *const IHostApplicationVtbl,
    ref_count: AtomicU32,
}

impl HostApplication {
    #[must_use]
    pub fn new_raw() -> *mut Self {
        Box::into_raw(Box::new(Self {
            vtbl: &HOST_APP_VTBL,
            ref_count: AtomicU32::new(1),
        }))
    }
}

vst3_cb!(
    fn host_app_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
        if this.is_null() || iid.is_null() || obj.is_null() {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `iid` is verified non-null and points to a 16-byte Tuid per VST3 COM ABI.
        let want = unsafe { *iid };
        if want == IID_FUNKNOWN || want == IID_IHOST_APPLICATION {
            // SAFETY: `this` points to a live heap-allocated `HostApplication`.
            unsafe {
                (*this.cast::<HostApplication>())
                    .ref_count
                    .fetch_add(1, Ordering::Relaxed)
            };
            // SAFETY: `obj` is verified non-null out-pointer.
            unsafe { *obj = this };
            K_RESULT_OK
        } else {
            // SAFETY: `obj` is verified non-null out-pointer.
            unsafe { *obj = std::ptr::null_mut() };
            K_NO_INTERFACE
        }
    }
);

vst3_cb!(
    fn host_app_add_ref(this: *mut c_void) -> u32 {
        if this.is_null() {
            return 0;
        }
        // SAFETY: `this` points to a live heap-allocated `HostApplication`.
        unsafe {
            (*this.cast::<HostApplication>())
                .ref_count
                .fetch_add(1, Ordering::Relaxed)
                + 1
        }
    }
);

vst3_cb!(
    fn host_app_release(this: *mut c_void) -> u32 {
        if this.is_null() {
            return 0;
        }
        let ptr = this.cast::<HostApplication>();
        // SAFETY: `ptr` points to a live heap-allocated `HostApplication` with ref_count >= 1.
        let prev = unsafe { (*ptr).ref_count.fetch_sub(1, Ordering::AcqRel) };
        if prev == 1 {
            // SAFETY: Refcount reached zero; exclusively reclaiming `Box::into_raw` allocation.
            unsafe { drop(Box::from_raw(ptr)) };
            0
        } else {
            prev.saturating_sub(1)
        }
    }
);

vst3_cb!(
    fn host_app_get_name(_this: *mut c_void, name: *mut [Char16; 128]) -> TResult {
        if name.is_null() {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `name` is a non-null pointer to a 128-element UTF-16 buffer per VST3 ABI.
        let buf = unsafe { &mut *name };
        buf.fill(0);
        for (idx, unit) in "Purloom Studio".encode_utf16().take(127).enumerate() {
            buf[idx] = unit;
        }
        K_RESULT_OK
    }
);

vst3_cb!(
    fn host_app_create_instance(
        _this: *mut c_void,
        _cid: *mut Tuid,
        _iid: *mut Tuid,
        obj: *mut *mut c_void,
    ) -> TResult {
        if !obj.is_null() {
            // SAFETY: `obj` is verified non-null out-pointer.
            unsafe { *obj = std::ptr::null_mut() };
        }
        K_NOT_IMPLEMENTED
    }
);

static HOST_APP_VTBL: IHostApplicationVtbl = IHostApplicationVtbl {
    base: FUnknownVtbl {
        query_interface: host_app_qi,
        add_ref: host_app_add_ref,
        release: host_app_release,
    },
    get_name: host_app_get_name,
    create_instance: host_app_create_instance,
};

// =========================================================================
// Host COM Object: IComponentHandler
// =========================================================================

pub struct HostHandlerState {
    pub main_thread_id: ThreadId,
    pub pending_edits: Mutex<Vec<(Vst3EditEvent, bool)>>,
    pub restart_flags: AtomicU32,
    pub latency_dirty: AtomicBool,
}

impl HostHandlerState {
    #[must_use]
    pub fn new() -> Self {
        Self {
            main_thread_id: std::thread::current().id(),
            pending_edits: Mutex::new(Vec::new()),
            restart_flags: AtomicU32::new(0),
            latency_dirty: AtomicBool::new(false),
        }
    }

    pub fn push_edit(&self, event: Vst3EditEvent) {
        let on_main = std::thread::current().id() == self.main_thread_id;
        if let Ok(mut list) = self.pending_edits.lock() {
            list.push((event, on_main));
        }
    }

    #[must_use]
    pub fn drain_edits(&self) -> Vec<(Vst3EditEvent, bool)> {
        match self.pending_edits.lock() {
            Ok(mut list) => std::mem::take(&mut *list),
            Err(_) => Vec::new(),
        }
    }

    #[must_use]
    pub fn take_restart_flags(&self) -> u32 {
        self.restart_flags.swap(0, Ordering::AcqRel)
    }

    #[must_use]
    pub fn take_latency_dirty(&self) -> bool {
        self.latency_dirty.swap(false, Ordering::AcqRel)
    }
}

impl Default for HostHandlerState {
    fn default() -> Self {
        Self::new()
    }
}

#[repr(C)]
pub struct HostComponentHandler {
    vtbl: *const IComponentHandlerVtbl,
    ref_count: AtomicU32,
    state: Arc<HostHandlerState>,
}

impl HostComponentHandler {
    #[must_use]
    pub fn new_raw(state: Arc<HostHandlerState>) -> *mut Self {
        Box::into_raw(Box::new(Self {
            vtbl: &HOST_HANDLER_VTBL,
            ref_count: AtomicU32::new(1),
            state,
        }))
    }
}

vst3_cb!(
    fn host_handler_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
        if this.is_null() || iid.is_null() || obj.is_null() {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `iid` is verified non-null and points to a Tuid.
        let want = unsafe { *iid };
        if want == IID_FUNKNOWN || want == IID_ICOMPONENT_HANDLER {
            // SAFETY: `this` points to a live `HostComponentHandler`.
            unsafe {
                (*this.cast::<HostComponentHandler>())
                    .ref_count
                    .fetch_add(1, Ordering::Relaxed)
            };
            // SAFETY: `obj` is verified non-null out-pointer.
            unsafe { *obj = this };
            K_RESULT_OK
        } else {
            // SAFETY: `obj` is verified non-null out-pointer.
            unsafe { *obj = std::ptr::null_mut() };
            K_NO_INTERFACE
        }
    }
);

vst3_cb!(
    fn host_handler_add_ref(this: *mut c_void) -> u32 {
        if this.is_null() {
            return 0;
        }
        // SAFETY: `this` points to a live `HostComponentHandler`.
        unsafe {
            (*this.cast::<HostComponentHandler>())
                .ref_count
                .fetch_add(1, Ordering::Relaxed)
                + 1
        }
    }
);

vst3_cb!(
    fn host_handler_release(this: *mut c_void) -> u32 {
        if this.is_null() {
            return 0;
        }
        let ptr = this.cast::<HostComponentHandler>();
        // SAFETY: `ptr` points to a live heap-allocated `HostComponentHandler`.
        let prev = unsafe { (*ptr).ref_count.fetch_sub(1, Ordering::AcqRel) };
        if prev == 1 {
            // SAFETY: Refcount reached zero; reclaiming `Box::into_raw` allocation.
            unsafe { drop(Box::from_raw(ptr)) };
            0
        } else {
            prev.saturating_sub(1)
        }
    }
);

vst3_cb!(
    fn host_handler_begin_edit(this: *mut c_void, id: ParamId) -> TResult {
        if this.is_null() {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `this` points to a live `HostComponentHandler`.
        let handler = unsafe { &*this.cast::<HostComponentHandler>() };
        handler
            .state
            .push_edit(Vst3EditEvent::BeginEdit { param_id: id });
        K_RESULT_OK
    }
);

vst3_cb!(
    fn host_handler_perform_edit(
        this: *mut c_void,
        id: ParamId,
        value_normalized: ParamValue,
    ) -> TResult {
        if this.is_null() {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `this` points to a live `HostComponentHandler`.
        let handler = unsafe { &*this.cast::<HostComponentHandler>() };
        let clean = if value_normalized.is_finite() {
            value_normalized
        } else {
            0.0
        };
        handler.state.push_edit(Vst3EditEvent::PerformEdit {
            param_id: id,
            value: clean,
        });
        K_RESULT_OK
    }
);

vst3_cb!(
    fn host_handler_end_edit(this: *mut c_void, id: ParamId) -> TResult {
        if this.is_null() {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `this` points to a live `HostComponentHandler`.
        let handler = unsafe { &*this.cast::<HostComponentHandler>() };
        handler
            .state
            .push_edit(Vst3EditEvent::EndEdit { param_id: id });
        K_RESULT_OK
    }
);

vst3_cb!(
    fn host_handler_restart_component(this: *mut c_void, flags: i32) -> TResult {
        if this.is_null() {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `this` points to a live `HostComponentHandler`.
        let handler = unsafe { &*this.cast::<HostComponentHandler>() };
        let bits = flags as u32;
        handler.state.restart_flags.fetch_or(bits, Ordering::AcqRel);
        if (bits & K_LATENCY_CHANGED) != 0 {
            handler.state.latency_dirty.store(true, Ordering::Release);
        }
        K_RESULT_OK
    }
);

static HOST_HANDLER_VTBL: IComponentHandlerVtbl = IComponentHandlerVtbl {
    base: FUnknownVtbl {
        query_interface: host_handler_qi,
        add_ref: host_handler_add_ref,
        release: host_handler_release,
    },
    begin_edit: host_handler_begin_edit,
    perform_edit: host_handler_perform_edit,
    end_edit: host_handler_end_edit,
    restart_component: host_handler_restart_component,
};

// =========================================================================
// Host COM Object: IBStream (backed by Vec<u8>)
// =========================================================================

#[repr(C)]
pub struct HostBStream {
    vtbl: *const IBStreamVtbl,
    ref_count: AtomicU32,
    data: Vec<u8>,
    pos: usize,
}

impl HostBStream {
    #[must_use]
    pub fn new_empty() -> Box<Self> {
        Box::new(Self {
            vtbl: &HOST_BSTREAM_VTBL,
            ref_count: AtomicU32::new(1),
            data: Vec::new(),
            pos: 0,
        })
    }

    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> Box<Self> {
        Box::new(Self {
            vtbl: &HOST_BSTREAM_VTBL,
            ref_count: AtomicU32::new(1),
            data: bytes.to_vec(),
            pos: 0,
        })
    }

    pub fn rewind(&mut self) {
        self.pos = 0;
    }

    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.data
    }

    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.data
    }

    #[must_use]
    pub fn as_mut_void(&mut self) -> *mut c_void {
        (self as *mut Self).cast::<c_void>()
    }
}

vst3_cb!(
    fn bstream_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
        if this.is_null() || iid.is_null() || obj.is_null() {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `iid` is verified non-null and points to a Tuid.
        let want = unsafe { *iid };
        if want == IID_FUNKNOWN || want == IID_IBSTREAM {
            // SAFETY: `this` points to a live `HostBStream`.
            unsafe {
                (*this.cast::<HostBStream>())
                    .ref_count
                    .fetch_add(1, Ordering::Relaxed)
            };
            // SAFETY: `obj` is verified non-null out-pointer.
            unsafe { *obj = this };
            K_RESULT_OK
        } else {
            // SAFETY: `obj` is verified non-null out-pointer.
            unsafe { *obj = std::ptr::null_mut() };
            K_NO_INTERFACE
        }
    }
);

vst3_cb!(
    fn bstream_add_ref(this: *mut c_void) -> u32 {
        if this.is_null() {
            return 0;
        }
        // SAFETY: `this` points to a live `HostBStream`.
        unsafe {
            (*this.cast::<HostBStream>())
                .ref_count
                .fetch_add(1, Ordering::Relaxed)
                + 1
        }
    }
);

vst3_cb!(
    fn bstream_release(this: *mut c_void) -> u32 {
        if this.is_null() {
            return 0;
        }
        // SAFETY: `this` points to a live `HostBStream` owned by caller stack `Box<HostBStream>`.
        let prev = unsafe {
            (*this.cast::<HostBStream>())
                .ref_count
                .fetch_sub(1, Ordering::AcqRel)
        };
        prev.saturating_sub(1)
    }
);

vst3_cb!(
    fn bstream_read(
        this: *mut c_void,
        buffer: *mut c_void,
        num_bytes: i32,
        num_bytes_read: *mut i32,
    ) -> TResult {
        if this.is_null() || num_bytes < 0 || (num_bytes > 0 && buffer.is_null()) {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `this` points to a live uniquely borrowed `HostBStream` during synchronous state call.
        let stream = unsafe { &mut *this.cast::<HostBStream>() };
        let remaining = stream.data.len().saturating_sub(stream.pos);
        let to_read = (num_bytes as usize).min(remaining);
        if to_read > 0 {
            // SAFETY: `buffer` is writable for at least `num_bytes >= to_read` bytes per IBStream contract.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    stream.data.as_ptr().add(stream.pos),
                    buffer.cast::<u8>(),
                    to_read,
                );
            }
            stream.pos += to_read;
        }
        if !num_bytes_read.is_null() {
            // SAFETY: `num_bytes_read` is verified non-null out-pointer.
            unsafe { *num_bytes_read = to_read as i32 };
        }
        K_RESULT_OK
    }
);

vst3_cb!(
    fn bstream_write(
        this: *mut c_void,
        buffer: *const c_void,
        num_bytes: i32,
        num_bytes_written: *mut i32,
    ) -> TResult {
        if this.is_null() || num_bytes < 0 || (num_bytes > 0 && buffer.is_null()) {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `this` points to a live uniquely borrowed `HostBStream` during synchronous state call.
        let stream = unsafe { &mut *this.cast::<HostBStream>() };
        let n = num_bytes as usize;
        if n > 0 {
            // SAFETY: `buffer` is readable for `n` bytes per IBStream::write contract.
            let src = unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), n) };
            if stream.pos > stream.data.len() {
                stream.data.resize(stream.pos, 0);
            }
            let end = stream.pos.saturating_add(n);
            if end > stream.data.len() {
                stream.data.resize(end, 0);
            }
            stream.data[stream.pos..end].copy_from_slice(src);
            stream.pos = end;
        }
        if !num_bytes_written.is_null() {
            // SAFETY: `num_bytes_written` is verified non-null out-pointer.
            unsafe { *num_bytes_written = n as i32 };
        }
        K_RESULT_OK
    }
);

vst3_cb!(
    fn bstream_seek(this: *mut c_void, pos: i64, mode: i32, result: *mut i64) -> TResult {
        if this.is_null() {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `this` points to a live uniquely borrowed `HostBStream`.
        let stream = unsafe { &mut *this.cast::<HostBStream>() };
        let target = match mode {
            K_IB_SEEK_SET => pos,
            K_IB_SEEK_CUR => (stream.pos as i64).saturating_add(pos),
            K_IB_SEEK_END => (stream.data.len() as i64).saturating_add(pos),
            _ => return K_INVALID_ARGUMENT,
        };
        if target < 0 {
            return K_INVALID_ARGUMENT;
        }
        stream.pos = target as usize;
        if !result.is_null() {
            // SAFETY: `result` is verified non-null out-pointer.
            unsafe { *result = target };
        }
        K_RESULT_OK
    }
);

vst3_cb!(
    fn bstream_tell(this: *mut c_void, pos: *mut i64) -> TResult {
        if this.is_null() || pos.is_null() {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `this` points to a live `HostBStream`.
        let stream = unsafe { &*this.cast::<HostBStream>() };
        // SAFETY: `pos` is verified non-null out-pointer.
        unsafe { *pos = stream.pos as i64 };
        K_RESULT_OK
    }
);

static HOST_BSTREAM_VTBL: IBStreamVtbl = IBStreamVtbl {
    base: FUnknownVtbl {
        query_interface: bstream_qi,
        add_ref: bstream_add_ref,
        release: bstream_release,
    },
    read: bstream_read,
    write: bstream_write,
    seek: bstream_seek,
    tell: bstream_tell,
};

// =========================================================================
// Host COM Objects: IParameterChanges & IParamValueQueue
// =========================================================================

#[repr(C)]
pub struct HostParamValueQueue {
    vtbl: *const IParamValueQueueVtbl,
    ref_count: AtomicU32,
    param_id: ParamId,
    points: Vec<(i32, ParamValue)>,
}

impl HostParamValueQueue {
    fn new(param_id: ParamId) -> Box<Self> {
        Box::new(Self {
            vtbl: &HOST_PARAM_QUEUE_VTBL,
            ref_count: AtomicU32::new(1),
            param_id,
            points: Vec::with_capacity(8),
        })
    }

    fn reset(&mut self, param_id: ParamId) {
        self.param_id = param_id;
        self.points.clear();
    }
}

vst3_cb!(
    fn queue_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
        if this.is_null() || iid.is_null() || obj.is_null() {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `iid` is verified non-null and points to a Tuid.
        let want = unsafe { *iid };
        if want == IID_FUNKNOWN || want == IID_IPARAM_VALUE_QUEUE {
            // SAFETY: `this` points to a live `HostParamValueQueue`.
            unsafe {
                (*this.cast::<HostParamValueQueue>())
                    .ref_count
                    .fetch_add(1, Ordering::Relaxed)
            };
            // SAFETY: `obj` is verified non-null out-pointer.
            unsafe { *obj = this };
            K_RESULT_OK
        } else {
            // SAFETY: `obj` is verified non-null out-pointer.
            unsafe { *obj = std::ptr::null_mut() };
            K_NO_INTERFACE
        }
    }
);

vst3_cb!(
    fn queue_add_ref(this: *mut c_void) -> u32 {
        if this.is_null() {
            return 0;
        }
        // SAFETY: `this` points to a live `HostParamValueQueue`.
        unsafe {
            (*this.cast::<HostParamValueQueue>())
                .ref_count
                .fetch_add(1, Ordering::Relaxed)
                + 1
        }
    }
);

vst3_cb!(
    fn queue_release(this: *mut c_void) -> u32 {
        if this.is_null() {
            return 0;
        }
        // SAFETY: `this` points to a `HostParamValueQueue` owned by `HostParameterChanges`.
        let prev = unsafe {
            (*this.cast::<HostParamValueQueue>())
                .ref_count
                .fetch_sub(1, Ordering::AcqRel)
        };
        prev.saturating_sub(1)
    }
);

vst3_cb!(
    fn queue_get_param_id(this: *mut c_void) -> ParamId {
        if this.is_null() {
            return 0;
        }
        // SAFETY: `this` points to a live `HostParamValueQueue`.
        unsafe { (*this.cast::<HostParamValueQueue>()).param_id }
    }
);

vst3_cb!(
    fn queue_get_point_count(this: *mut c_void) -> i32 {
        if this.is_null() {
            return 0;
        }
        // SAFETY: `this` points to a live `HostParamValueQueue`.
        let q = unsafe { &*this.cast::<HostParamValueQueue>() };
        i32::try_from(q.points.len()).unwrap_or(i32::MAX)
    }
);

vst3_cb!(
    fn queue_get_point(
        this: *mut c_void,
        index: i32,
        sample_offset: *mut i32,
        value: *mut ParamValue,
    ) -> TResult {
        if this.is_null() || index < 0 || sample_offset.is_null() || value.is_null() {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `this` points to a live `HostParamValueQueue`.
        let q = unsafe { &*this.cast::<HostParamValueQueue>() };
        let Some(&(offset, val)) = q.points.get(index as usize) else {
            return K_INVALID_ARGUMENT;
        };
        // SAFETY: `sample_offset` and `value` are verified non-null out-pointers.
        unsafe {
            *sample_offset = offset;
            *value = val;
        }
        K_RESULT_OK
    }
);

vst3_cb!(
    fn queue_add_point(
        this: *mut c_void,
        sample_offset: i32,
        value: ParamValue,
        index: *mut i32,
    ) -> TResult {
        if this.is_null() {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `this` points to a live uniquely borrowed `HostParamValueQueue` during `process()`.
        let q = unsafe { &mut *this.cast::<HostParamValueQueue>() };
        let pos = q.points.len();
        q.points.push((sample_offset.max(0), value));
        if !index.is_null() {
            // SAFETY: `index` is verified non-null out-pointer.
            unsafe { *index = pos as i32 };
        }
        K_RESULT_OK
    }
);

static HOST_PARAM_QUEUE_VTBL: IParamValueQueueVtbl = IParamValueQueueVtbl {
    base: FUnknownVtbl {
        query_interface: queue_qi,
        add_ref: queue_add_ref,
        release: queue_release,
    },
    get_parameter_id: queue_get_param_id,
    get_point_count: queue_get_point_count,
    get_point: queue_get_point,
    add_point: queue_add_point,
};

#[repr(C)]
pub struct HostParameterChanges {
    vtbl: *const IParameterChangesVtbl,
    ref_count: AtomicU32,
    // Boxed so pointers handed out via `IParameterChanges::getParameterData` stay stable on Vec growth.
    #[allow(clippy::vec_box)]
    queues: Vec<Box<HostParamValueQueue>>,
    active_count: usize,
}

impl HostParameterChanges {
    #[must_use]
    pub fn new() -> Box<Self> {
        Box::new(Self {
            vtbl: &HOST_PARAM_CHANGES_VTBL,
            ref_count: AtomicU32::new(1),
            queues: Vec::with_capacity(16),
            active_count: 0,
        })
    }

    pub fn clear(&mut self) {
        self.active_count = 0;
    }

    pub fn refill_from_points(&mut self, points: &[Vst3ParamPoint]) {
        self.clear();
        for pt in points {
            let queue = self.get_or_add_queue(pt.param_id);
            queue.points.push((pt.sample_offset as i32, pt.value));
        }
    }

    fn get_or_add_queue(&mut self, param_id: ParamId) -> &mut HostParamValueQueue {
        if let Some(idx) = self.queues[..self.active_count]
            .iter()
            .position(|q| q.param_id == param_id)
        {
            return &mut self.queues[idx];
        }
        let idx = self.active_count;
        if idx < self.queues.len() {
            self.queues[idx].reset(param_id);
        } else {
            self.queues.push(HostParamValueQueue::new(param_id));
        }
        self.active_count += 1;
        &mut self.queues[idx]
    }

    #[must_use]
    pub fn as_mut_void(&mut self) -> *mut c_void {
        (self as *mut Self).cast::<c_void>()
    }
}

vst3_cb!(
    fn param_changes_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
        if this.is_null() || iid.is_null() || obj.is_null() {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `iid` is verified non-null and points to a Tuid.
        let want = unsafe { *iid };
        if want == IID_FUNKNOWN || want == IID_IPARAMETER_CHANGES {
            // SAFETY: `this` points to a live `HostParameterChanges`.
            unsafe {
                (*this.cast::<HostParameterChanges>())
                    .ref_count
                    .fetch_add(1, Ordering::Relaxed)
            };
            // SAFETY: `obj` is verified non-null out-pointer.
            unsafe { *obj = this };
            K_RESULT_OK
        } else {
            // SAFETY: `obj` is verified non-null out-pointer.
            unsafe { *obj = std::ptr::null_mut() };
            K_NO_INTERFACE
        }
    }
);

vst3_cb!(
    fn param_changes_add_ref(this: *mut c_void) -> u32 {
        if this.is_null() {
            return 0;
        }
        // SAFETY: `this` points to a live `HostParameterChanges`.
        unsafe {
            (*this.cast::<HostParameterChanges>())
                .ref_count
                .fetch_add(1, Ordering::Relaxed)
                + 1
        }
    }
);

vst3_cb!(
    fn param_changes_release(this: *mut c_void) -> u32 {
        if this.is_null() {
            return 0;
        }
        // SAFETY: `this` points to a `HostParameterChanges` owned by `Vst3PluginInstance`.
        let prev = unsafe {
            (*this.cast::<HostParameterChanges>())
                .ref_count
                .fetch_sub(1, Ordering::AcqRel)
        };
        prev.saturating_sub(1)
    }
);

vst3_cb!(
    fn param_changes_get_count(this: *mut c_void) -> i32 {
        if this.is_null() {
            return 0;
        }
        // SAFETY: `this` points to a live `HostParameterChanges`.
        let changes = unsafe { &*this.cast::<HostParameterChanges>() };
        i32::try_from(changes.active_count).unwrap_or(i32::MAX)
    }
);

vst3_cb!(
    fn param_changes_get_data(this: *mut c_void, index: i32) -> *mut c_void {
        if this.is_null() || index < 0 {
            return std::ptr::null_mut();
        }
        // SAFETY: `this` points to a live `HostParameterChanges`.
        let changes = unsafe { &mut *this.cast::<HostParameterChanges>() };
        let idx = index as usize;
        if idx >= changes.active_count {
            return std::ptr::null_mut();
        }
        (&mut *changes.queues[idx] as *mut HostParamValueQueue).cast::<c_void>()
    }
);

vst3_cb!(
    fn param_changes_add_data(
        this: *mut c_void,
        id: *const ParamId,
        index: *mut i32,
    ) -> *mut c_void {
        if this.is_null() || id.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: `this` points to a live `HostParameterChanges` and `id` is non-null.
        let changes = unsafe { &mut *this.cast::<HostParameterChanges>() };
        // SAFETY: `id` is verified non-null.
        let param_id = unsafe { *id };
        let queue_idx = if let Some(existing) = changes.queues[..changes.active_count]
            .iter()
            .position(|q| q.param_id == param_id)
        {
            existing
        } else {
            let idx = changes.active_count;
            if idx < changes.queues.len() {
                changes.queues[idx].reset(param_id);
            } else {
                changes.queues.push(HostParamValueQueue::new(param_id));
            }
            changes.active_count += 1;
            idx
        };
        if !index.is_null() {
            // SAFETY: `index` is verified non-null out-pointer.
            unsafe { *index = queue_idx as i32 };
        }
        (&mut *changes.queues[queue_idx] as *mut HostParamValueQueue).cast::<c_void>()
    }
);

static HOST_PARAM_CHANGES_VTBL: IParameterChangesVtbl = IParameterChangesVtbl {
    base: FUnknownVtbl {
        query_interface: param_changes_qi,
        add_ref: param_changes_add_ref,
        release: param_changes_release,
    },
    get_parameter_count: param_changes_get_count,
    get_parameter_data: param_changes_get_data,
    add_parameter_data: param_changes_add_data,
};

// =========================================================================
// Host COM Object: IEventList
// =========================================================================

impl Vst3Event {
    fn live(sample_offset: i32, kind: u16, data: Vst3EventData) -> Self {
        Self {
            bus_index: 0,
            sample_offset,
            ppq_position: 0.0,
            flags: K_EVENT_IS_LIVE,
            r#type: kind,
            data,
        }
    }

    fn note_off(sample_offset: i32, note_off: Vst3NoteOffEvent) -> Self {
        Self::live(sample_offset, K_NOTE_OFF_EVENT, Vst3EventData { note_off })
    }
}

#[repr(C)]
pub struct HostEventList {
    vtbl: *const IEventListVtbl,
    ref_count: AtomicU32,
    events: Vec<Vst3Event>,
    held_notes: Vec<Vst3NoteOffEvent>,
    released_notes: Vec<Vst3NoteOffEvent>,
}

impl HostEventList {
    #[must_use]
    pub fn new() -> Box<Self> {
        Box::new(Self {
            vtbl: &HOST_EVENT_LIST_VTBL,
            ref_count: AtomicU32::new(1),
            events: Vec::with_capacity(64),
            held_notes: Vec::with_capacity(64),
            released_notes: Vec::with_capacity(64),
        })
    }

    pub fn clear(&mut self) {
        self.events.clear();
    }

    pub(super) fn has_held_notes(&self) -> bool {
        !self.held_notes.is_empty()
    }

    fn note_on(&mut self, offset: i32, channel: i16, pitch: i16, note_id: i32, velocity: f32) {
        self.released_notes
            .retain(|note| (note.channel, note.pitch, note.note_id) != (channel, pitch, note_id));
        self.held_notes.push(Vst3NoteOffEvent {
            channel,
            pitch,
            note_id,
            velocity: 0.0,
            tuning: 0.0,
        });
        let note_on = Vst3NoteOnEvent {
            channel,
            pitch,
            note_id,
            velocity,
            length: 0,
            tuning: 0.0,
        };
        self.events.push(Vst3Event::live(
            offset,
            K_NOTE_ON_EVENT,
            Vst3EventData { note_on },
        ));
    }

    fn note_off(&mut self, offset: i32, channel: i16, pitch: i16, note_id: i32, velocity: f32) {
        let matches = |note: &Vst3NoteOffEvent| {
            (note.channel, note.pitch, note.note_id) == (channel, pitch, note_id)
        };
        if let Some(index) = self.held_notes.iter().position(matches) {
            self.held_notes.swap_remove(index);
        } else if let Some(index) = self.released_notes.iter().position(matches) {
            self.released_notes.swap_remove(index);
            return;
        }
        let note_off = Vst3NoteOffEvent {
            channel,
            pitch,
            note_id,
            velocity,
            tuning: 0.0,
        };
        self.events.push(Vst3Event::note_off(offset, note_off));
    }

    fn release_notes(&mut self, offset: i32, channel: Option<i16>) {
        let selected = |note: &Vst3NoteOffEvent| channel.is_none_or(|c| c == note.channel);
        if !self.held_notes.iter().any(selected) {
            return;
        }
        self.released_notes.retain(|past| {
            !self.held_notes.iter().any(|held| {
                selected(held) && held.channel == past.channel && held.pitch == past.pitch
            })
        });
        self.held_notes.retain(|note| {
            if !selected(note) {
                return true;
            }
            self.released_notes.push(*note);
            self.events.push(Vst3Event::note_off(offset, *note));
            false
        });
    }

    pub fn refill_from_host_events(&mut self, events: &[Event]) {
        self.events.clear();
        let mut sorted;
        let events = if events.is_sorted_by_key(|event| event.sample_offset) {
            events
        } else {
            sorted = events.to_vec();
            sorted.sort_by_key(|event| event.sample_offset);
            &sorted
        };
        for ev in events {
            let offset = ev.sample_offset as i32;
            match ev.kind {
                EventKind::NoteOn {
                    channel,
                    key,
                    note_id,
                    velocity,
                } => {
                    self.note_on(
                        offset,
                        channel as i16,
                        key as i16,
                        note_id,
                        velocity.clamp(0.0, 1.0) as f32,
                    );
                }
                EventKind::NoteOff {
                    channel,
                    key,
                    note_id,
                    velocity,
                } => {
                    self.note_off(
                        offset,
                        channel as i16,
                        key as i16,
                        note_id,
                        velocity.clamp(0.0, 1.0) as f32,
                    );
                }
                EventKind::NoteChoke {
                    channel,
                    key,
                    note_id,
                } => {
                    self.note_off(offset, channel as i16, key as i16, note_id, 0.0);
                }
                EventKind::Midi { data, .. } => match decode_midi_channel_message(data) {
                    Some(DecodedMidiMessage::NoteOn {
                        channel,
                        key,
                        velocity,
                    }) => {
                        self.note_on(
                            offset,
                            channel.into(),
                            key.into(),
                            -1,
                            f32::from(velocity) / 127.0,
                        );
                    }
                    Some(DecodedMidiMessage::NoteOff {
                        channel,
                        key,
                        velocity,
                    }) => {
                        self.note_off(
                            offset,
                            channel.into(),
                            key.into(),
                            -1,
                            f32::from(velocity) / 127.0,
                        );
                    }
                    Some(DecodedMidiMessage::PolyAftertouch {
                        channel,
                        key,
                        pressure,
                    }) => {
                        let poly_pressure = Vst3PolyPressureEvent {
                            channel: channel.into(),
                            pitch: key.into(),
                            pressure: f32::from(pressure) / 127.0,
                            note_id: -1,
                        };
                        self.events.push(Vst3Event::live(
                            offset,
                            K_POLY_PRESSURE_EVENT,
                            Vst3EventData { poly_pressure },
                        ));
                    }
                    Some(DecodedMidiMessage::ControlChange {
                        channel,
                        controller: 120 | 123,
                        ..
                    }) => {
                        self.release_notes(offset, Some(channel.into()));
                    }
                    _ => {}
                },
                EventKind::AllNotesOff | EventKind::AllSoundOff => self.release_notes(offset, None),
                EventKind::ParamValue { .. } => {}
            }
        }
    }

    #[must_use]
    pub fn as_mut_void(&mut self) -> *mut c_void {
        (self as *mut Self).cast::<c_void>()
    }
}

vst3_cb!(
    fn event_list_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
        if this.is_null() || iid.is_null() || obj.is_null() {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `iid` is verified non-null and points to a Tuid.
        let want = unsafe { *iid };
        if want == IID_FUNKNOWN || want == IID_IEVENT_LIST {
            // SAFETY: `this` points to a live `HostEventList`.
            unsafe {
                (*this.cast::<HostEventList>())
                    .ref_count
                    .fetch_add(1, Ordering::Relaxed)
            };
            // SAFETY: `obj` is verified non-null out-pointer.
            unsafe { *obj = this };
            K_RESULT_OK
        } else {
            // SAFETY: `obj` is verified non-null out-pointer.
            unsafe { *obj = std::ptr::null_mut() };
            K_NO_INTERFACE
        }
    }
);

vst3_cb!(
    fn event_list_add_ref(this: *mut c_void) -> u32 {
        if this.is_null() {
            return 0;
        }
        // SAFETY: `this` points to a live `HostEventList`.
        unsafe {
            (*this.cast::<HostEventList>())
                .ref_count
                .fetch_add(1, Ordering::Relaxed)
                + 1
        }
    }
);

vst3_cb!(
    fn event_list_release(this: *mut c_void) -> u32 {
        if this.is_null() {
            return 0;
        }
        // SAFETY: `this` points to a `HostEventList` owned by `Vst3PluginInstance`.
        let prev = unsafe {
            (*this.cast::<HostEventList>())
                .ref_count
                .fetch_sub(1, Ordering::AcqRel)
        };
        prev.saturating_sub(1)
    }
);

vst3_cb!(
    fn event_list_get_count(this: *mut c_void) -> i32 {
        if this.is_null() {
            return 0;
        }
        // SAFETY: `this` points to a live `HostEventList`.
        let list = unsafe { &*this.cast::<HostEventList>() };
        i32::try_from(list.events.len()).unwrap_or(i32::MAX)
    }
);

vst3_cb!(
    fn event_list_get_event(this: *mut c_void, index: i32, e: *mut Vst3Event) -> TResult {
        if this.is_null() || index < 0 || e.is_null() {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `this` points to a live `HostEventList`.
        let list = unsafe { &*this.cast::<HostEventList>() };
        let Some(&ev) = list.events.get(index as usize) else {
            return K_INVALID_ARGUMENT;
        };
        // SAFETY: `e` is verified non-null out-pointer.
        unsafe { *e = ev };
        K_RESULT_OK
    }
);

vst3_cb!(
    fn event_list_add_event(this: *mut c_void, e: *mut Vst3Event) -> TResult {
        if this.is_null() || e.is_null() {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `this` points to a live `HostEventList` and `e` is non-null.
        let list = unsafe { &mut *this.cast::<HostEventList>() };
        // SAFETY: `e` is verified non-null.
        list.events.push(unsafe { *e });
        K_RESULT_OK
    }
);

static HOST_EVENT_LIST_VTBL: IEventListVtbl = IEventListVtbl {
    base: FUnknownVtbl {
        query_interface: event_list_qi,
        add_ref: event_list_add_ref,
        release: event_list_release,
    },
    get_event_count: event_list_get_count,
    get_event: event_list_get_event,
    add_event: event_list_add_event,
};
