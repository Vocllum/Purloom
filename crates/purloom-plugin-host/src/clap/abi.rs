use std::ffi::{c_char, c_void};
use std::mem::size_of;

use crate::types::{Event, EventKind, ParamModEvent};

pub const CLAP_NAME_SIZE: usize = 256;
pub const CLAP_PATH_SIZE: usize = 1024;

pub const CLAP_VERSION: ClapVersion = ClapVersion {
    major: 1,
    minor: 2,
    revision: 0,
};

pub const CLAP_CORE_EVENT_SPACE_ID: u16 = 0;

pub const CLAP_EVENT_IS_LIVE: u32 = 1 << 0;
pub const CLAP_EVENT_DONT_RECORD: u32 = 1 << 1;

pub const CLAP_EVENT_NOTE_ON: u16 = 0;
pub const CLAP_EVENT_NOTE_OFF: u16 = 1;
pub const CLAP_EVENT_NOTE_CHOKE: u16 = 2;
pub const CLAP_EVENT_NOTE_END: u16 = 3;
pub const CLAP_EVENT_NOTE_EXPRESSION: u16 = 4;
pub const CLAP_EVENT_PARAM_VALUE: u16 = 5;
pub const CLAP_EVENT_PARAM_MOD: u16 = 6;
pub const CLAP_EVENT_MIDI: u16 = 10;

pub const CLAP_PROCESS_ERROR: i32 = 0;
pub const CLAP_PROCESS_CONTINUE: i32 = 1;
pub const CLAP_PROCESS_CONTINUE_IF_NOT_QUIET: i32 = 2;
pub const CLAP_PROCESS_TAIL: i32 = 3;
pub const CLAP_PROCESS_SLEEP: i32 = 4;

pub const CLAP_PLUGIN_FACTORY_ID: &[u8] = b"clap.plugin-factory\0";
pub const CLAP_EXT_LATENCY: &[u8] = b"clap.latency\0";
pub const CLAP_EXT_GUI: &[u8] = b"clap.gui\0";
pub const CLAP_EXT_STATE: &[u8] = b"clap.state\0";
pub const CLAP_EXT_PARAMS: &[u8] = b"clap.params\0";

pub const CLAP_WINDOW_API_WIN32: &[u8] = b"win32\0";
pub const CLAP_WINDOW_API_COCOA: &[u8] = b"cocoa\0";
pub const CLAP_WINDOW_API_X11: &[u8] = b"x11\0";
pub const CLAP_WINDOW_API_WAYLAND: &[u8] = b"wayland\0";

pub type ClapId = u32;
pub type ClapProcessStatus = i32;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClapVersion {
    pub major: u32,
    pub minor: u32,
    pub revision: u32,
}

#[must_use]
pub const fn clap_version_is_compatible(version: ClapVersion) -> bool {
    version.major >= 1
}

#[repr(C)]
pub struct ClapPluginEntry {
    pub clap_version: ClapVersion,
    pub init: Option<unsafe extern "C" fn(plugin_path: *const c_char) -> bool>,
    pub deinit: Option<unsafe extern "C" fn()>,
    pub get_factory: Option<unsafe extern "C" fn(factory_id: *const c_char) -> *const c_void>,
}

#[repr(C)]
pub struct ClapPluginDescriptor {
    pub clap_version: ClapVersion,
    pub id: *const c_char,
    pub name: *const c_char,
    pub vendor: *const c_char,
    pub url: *const c_char,
    pub manual_url: *const c_char,
    pub support_url: *const c_char,
    pub version: *const c_char,
    pub description: *const c_char,
    pub features: *const *const c_char,
}

#[repr(C)]
pub struct ClapPluginFactory {
    pub get_plugin_count: Option<unsafe extern "C" fn(factory: *const ClapPluginFactory) -> u32>,
    pub get_plugin_descriptor: Option<
        unsafe extern "C" fn(
            factory: *const ClapPluginFactory,
            index: u32,
        ) -> *const ClapPluginDescriptor,
    >,
    pub create_plugin: Option<
        unsafe extern "C" fn(
            factory: *const ClapPluginFactory,
            host: *const ClapHost,
            plugin_id: *const c_char,
        ) -> *const ClapPlugin,
    >,
}

#[repr(C)]
pub struct ClapHost {
    pub clap_version: ClapVersion,
    pub host_data: *mut c_void,
    pub name: *const c_char,
    pub vendor: *const c_char,
    pub url: *const c_char,
    pub version: *const c_char,
    pub get_extension: Option<
        unsafe extern "C" fn(host: *const ClapHost, extension_id: *const c_char) -> *const c_void,
    >,
    pub request_restart: Option<unsafe extern "C" fn(host: *const ClapHost)>,
    pub request_process: Option<unsafe extern "C" fn(host: *const ClapHost)>,
    pub request_callback: Option<unsafe extern "C" fn(host: *const ClapHost)>,
}

#[repr(C)]
pub struct ClapPlugin {
    pub desc: *const ClapPluginDescriptor,
    pub plugin_data: *mut c_void,
    pub init: Option<unsafe extern "C" fn(plugin: *const ClapPlugin) -> bool>,
    pub destroy: Option<unsafe extern "C" fn(plugin: *const ClapPlugin)>,
    pub activate: Option<
        unsafe extern "C" fn(
            plugin: *const ClapPlugin,
            sample_rate: f64,
            min_frames_count: u32,
            max_frames_count: u32,
        ) -> bool,
    >,
    pub deactivate: Option<unsafe extern "C" fn(plugin: *const ClapPlugin)>,
    pub start_processing: Option<unsafe extern "C" fn(plugin: *const ClapPlugin) -> bool>,
    pub stop_processing: Option<unsafe extern "C" fn(plugin: *const ClapPlugin)>,
    pub reset: Option<unsafe extern "C" fn(plugin: *const ClapPlugin)>,
    pub process: Option<
        unsafe extern "C" fn(
            plugin: *const ClapPlugin,
            process: *const ClapProcess,
        ) -> ClapProcessStatus,
    >,
    pub get_extension:
        Option<unsafe extern "C" fn(plugin: *const ClapPlugin, id: *const c_char) -> *const c_void>,
    pub on_main_thread: Option<unsafe extern "C" fn(plugin: *const ClapPlugin)>,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClapEventHeader {
    pub size: u32,
    pub time: u32,
    pub space_id: u16,
    pub r#type: u16,
    pub flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClapEventNote {
    pub header: ClapEventHeader,
    pub note_id: i32,
    pub port_index: i16,
    pub channel: i16,
    pub key: i16,
    pub velocity: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClapEventParamValue {
    pub header: ClapEventHeader,
    pub param_id: ClapId,
    pub cookie: *mut c_void,
    pub note_id: i32,
    pub port_index: i16,
    pub channel: i16,
    pub key: i16,
    pub value: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClapEventParamMod {
    pub header: ClapEventHeader,
    pub param_id: ClapId,
    pub cookie: *mut c_void,
    pub note_id: i32,
    pub port_index: i16,
    pub channel: i16,
    pub key: i16,
    pub amount: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClapEventMidi {
    pub header: ClapEventHeader,
    pub port_index: u16,
    pub data: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClapEventTransport {
    pub header: ClapEventHeader,
    pub flags: u32,
    pub song_pos_beats: i64,
    pub song_pos_seconds: i64,
    pub tempo: f64,
    pub tempo_inc: f64,
    pub loop_start_beats: i64,
    pub loop_end_beats: i64,
    pub loop_start_seconds: i64,
    pub loop_end_seconds: i64,
    pub bar_start: i64,
    pub bar_number: i32,
    pub tsig_num: u16,
    pub tsig_denom: u16,
}

#[repr(C)]
pub struct ClapInputEvents {
    pub ctx: *mut c_void,
    pub size: Option<unsafe extern "C" fn(list: *const ClapInputEvents) -> u32>,
    pub get: Option<
        unsafe extern "C" fn(list: *const ClapInputEvents, index: u32) -> *const ClapEventHeader,
    >,
}

#[repr(C)]
pub struct ClapOutputEvents {
    pub ctx: *mut c_void,
    pub try_push: Option<
        unsafe extern "C" fn(list: *const ClapOutputEvents, event: *const ClapEventHeader) -> bool,
    >,
}

#[repr(C)]
pub struct ClapAudioBuffer {
    pub data32: *mut *mut f32,
    pub data64: *mut *mut f64,
    pub channel_count: u32,
    pub latency: u32,
    pub constant_mask: u64,
}

#[repr(C)]
pub struct ClapProcess {
    pub steady_time: i64,
    pub frames_count: u32,
    pub transport: *const ClapEventTransport,
    pub audio_inputs: *const ClapAudioBuffer,
    pub audio_outputs: *mut ClapAudioBuffer,
    pub audio_inputs_count: u32,
    pub audio_outputs_count: u32,
    pub in_events: *const ClapInputEvents,
    pub out_events: *const ClapOutputEvents,
}

#[repr(C)]
pub struct ClapPluginLatency {
    pub get: Option<unsafe extern "C" fn(plugin: *const ClapPlugin) -> u32>,
}

#[repr(C)]
pub struct ClapHostLatency {
    pub changed: Option<unsafe extern "C" fn(host: *const ClapHost)>,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union ClapWindowHandle {
    pub cocoa: *mut c_void,
    pub x11: u64,
    pub win32: *mut c_void,
    pub ptr: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ClapWindow {
    pub api: *const c_char,
    pub specific: ClapWindowHandle,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClapGuiResizeHints {
    pub can_resize_horizontally: bool,
    pub can_resize_vertically: bool,
    pub preserve_aspect_ratio: bool,
    pub aspect_ratio_width: u32,
    pub aspect_ratio_height: u32,
}

#[repr(C)]
pub struct ClapPluginGui {
    pub is_api_supported: Option<
        unsafe extern "C" fn(
            plugin: *const ClapPlugin,
            api: *const c_char,
            is_floating: bool,
        ) -> bool,
    >,
    pub get_preferred_api: Option<
        unsafe extern "C" fn(
            plugin: *const ClapPlugin,
            api: *mut *const c_char,
            is_floating: *mut bool,
        ) -> bool,
    >,
    pub create: Option<
        unsafe extern "C" fn(
            plugin: *const ClapPlugin,
            api: *const c_char,
            is_floating: bool,
        ) -> bool,
    >,
    pub destroy: Option<unsafe extern "C" fn(plugin: *const ClapPlugin)>,
    pub set_scale: Option<unsafe extern "C" fn(plugin: *const ClapPlugin, scale: f64) -> bool>,
    pub get_size: Option<
        unsafe extern "C" fn(plugin: *const ClapPlugin, width: *mut u32, height: *mut u32) -> bool,
    >,
    pub can_resize: Option<unsafe extern "C" fn(plugin: *const ClapPlugin) -> bool>,
    pub get_resize_hints: Option<
        unsafe extern "C" fn(plugin: *const ClapPlugin, hints: *mut ClapGuiResizeHints) -> bool,
    >,
    pub adjust_size: Option<
        unsafe extern "C" fn(plugin: *const ClapPlugin, width: *mut u32, height: *mut u32) -> bool,
    >,
    pub set_size:
        Option<unsafe extern "C" fn(plugin: *const ClapPlugin, width: u32, height: u32) -> bool>,
    pub set_parent:
        Option<unsafe extern "C" fn(plugin: *const ClapPlugin, window: *const ClapWindow) -> bool>,
    pub set_transient:
        Option<unsafe extern "C" fn(plugin: *const ClapPlugin, window: *const ClapWindow) -> bool>,
    pub suggest_title:
        Option<unsafe extern "C" fn(plugin: *const ClapPlugin, title: *const c_char)>,
    pub show: Option<unsafe extern "C" fn(plugin: *const ClapPlugin) -> bool>,
    pub hide: Option<unsafe extern "C" fn(plugin: *const ClapPlugin) -> bool>,
}

#[repr(C)]
pub struct ClapHostGui {
    pub resize_hints_changed: Option<unsafe extern "C" fn(host: *const ClapHost)>,
    pub request_resize:
        Option<unsafe extern "C" fn(host: *const ClapHost, width: u32, height: u32) -> bool>,
    pub closed: Option<unsafe extern "C" fn(host: *const ClapHost, was_destroyed: bool)>,
    pub request_show: Option<unsafe extern "C" fn(host: *const ClapHost) -> bool>,
    pub request_hide: Option<unsafe extern "C" fn(host: *const ClapHost) -> bool>,
}

#[repr(C)]
pub struct ClapIStream {
    pub ctx: *mut c_void,
    pub read: Option<
        unsafe extern "C" fn(stream: *const ClapIStream, buffer: *mut c_void, size: u64) -> i64,
    >,
}

#[repr(C)]
pub struct ClapOStream {
    pub ctx: *mut c_void,
    pub write: Option<
        unsafe extern "C" fn(stream: *const ClapOStream, buffer: *const c_void, size: u64) -> i64,
    >,
}

#[repr(C)]
pub struct ClapPluginState {
    pub save:
        Option<unsafe extern "C" fn(plugin: *const ClapPlugin, stream: *const ClapOStream) -> bool>,
    pub load:
        Option<unsafe extern "C" fn(plugin: *const ClapPlugin, stream: *const ClapIStream) -> bool>,
}

#[repr(C)]
pub struct ClapHostState {
    pub mark_dirty: Option<unsafe extern "C" fn(host: *const ClapHost)>,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ClapParamInfo {
    pub id: ClapId,
    pub flags: u32,
    pub cookie: *mut c_void,
    pub name: [c_char; CLAP_NAME_SIZE],
    pub module: [c_char; CLAP_PATH_SIZE],
    pub min_value: f64,
    pub max_value: f64,
    pub default_value: f64,
}

#[repr(C)]
pub struct ClapPluginParams {
    pub count: Option<unsafe extern "C" fn(plugin: *const ClapPlugin) -> u32>,
    pub get_info: Option<
        unsafe extern "C" fn(
            plugin: *const ClapPlugin,
            param_index: u32,
            param_info: *mut ClapParamInfo,
        ) -> bool,
    >,
    pub get_value: Option<
        unsafe extern "C" fn(
            plugin: *const ClapPlugin,
            param_id: ClapId,
            out_value: *mut f64,
        ) -> bool,
    >,
    pub value_to_text: Option<
        unsafe extern "C" fn(
            plugin: *const ClapPlugin,
            param_id: ClapId,
            value: f64,
            out_buffer: *mut c_char,
            out_buffer_capacity: u32,
        ) -> bool,
    >,
    pub text_to_value: Option<
        unsafe extern "C" fn(
            plugin: *const ClapPlugin,
            param_id: ClapId,
            param_value_text: *const c_char,
            out_value: *mut f64,
        ) -> bool,
    >,
    pub flush: Option<
        unsafe extern "C" fn(
            plugin: *const ClapPlugin,
            in_events: *const ClapInputEvents,
            out_events: *const ClapOutputEvents,
        ),
    >,
}

#[repr(C)]
pub struct ClapHostParams {
    pub rescan: Option<unsafe extern "C" fn(host: *const ClapHost, flags: u32)>,
    pub clear: Option<unsafe extern "C" fn(host: *const ClapHost, param_id: ClapId, flags: u32)>,
    pub request_flush: Option<unsafe extern "C" fn(host: *const ClapHost)>,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union ClapStoredEvent {
    pub header: ClapEventHeader,
    pub note: ClapEventNote,
    pub param_value: ClapEventParamValue,
    pub param_mod: ClapEventParamMod,
    pub midi: ClapEventMidi,
}

#[derive(Default)]
pub struct ClapEventList {
    items: Vec<ClapStoredEvent>,
}

impl ClapEventList {
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            items: Vec::with_capacity(capacity),
        }
    }

    #[must_use]
    pub fn from_host_events(events: &[Event], param_mods: &[ParamModEvent]) -> Self {
        let mut list = Self::with_capacity(events.len() + param_mods.len());
        list.refill_from_host_events(events, param_mods);
        list
    }

    pub fn refill_from_host_events(&mut self, events: &[Event], param_mods: &[ParamModEvent]) {
        self.items.clear();
        for e in events {
            let stored = match e.kind {
                EventKind::NoteOn {
                    channel,
                    key,
                    note_id,
                    velocity,
                } => ClapStoredEvent {
                    note: ClapEventNote {
                        header: ClapEventHeader {
                            size: size_of::<ClapEventNote>() as u32,
                            time: e.sample_offset,
                            space_id: CLAP_CORE_EVENT_SPACE_ID,
                            r#type: CLAP_EVENT_NOTE_ON,
                            flags: e.flags,
                        },
                        note_id,
                        port_index: 0,
                        channel: channel as i16,
                        key: key as i16,
                        velocity,
                    },
                },
                EventKind::NoteOff {
                    channel,
                    key,
                    note_id,
                    velocity,
                } => ClapStoredEvent {
                    note: ClapEventNote {
                        header: ClapEventHeader {
                            size: size_of::<ClapEventNote>() as u32,
                            time: e.sample_offset,
                            space_id: CLAP_CORE_EVENT_SPACE_ID,
                            r#type: CLAP_EVENT_NOTE_OFF,
                            flags: e.flags,
                        },
                        note_id,
                        port_index: 0,
                        channel: channel as i16,
                        key: key as i16,
                        velocity,
                    },
                },
                EventKind::NoteChoke {
                    channel,
                    key,
                    note_id,
                } => ClapStoredEvent {
                    note: ClapEventNote {
                        header: ClapEventHeader {
                            size: size_of::<ClapEventNote>() as u32,
                            time: e.sample_offset,
                            space_id: CLAP_CORE_EVENT_SPACE_ID,
                            r#type: CLAP_EVENT_NOTE_CHOKE,
                            flags: e.flags,
                        },
                        note_id,
                        port_index: 0,
                        channel: channel as i16,
                        key: key as i16,
                        velocity: 0.0,
                    },
                },
                EventKind::ParamValue {
                    param_id,
                    cookie,
                    note_id,
                    port_index,
                    channel,
                    key,
                    value,
                } => ClapStoredEvent {
                    param_value: ClapEventParamValue {
                        header: ClapEventHeader {
                            size: size_of::<ClapEventParamValue>() as u32,
                            time: e.sample_offset,
                            space_id: CLAP_CORE_EVENT_SPACE_ID,
                            r#type: CLAP_EVENT_PARAM_VALUE,
                            flags: e.flags,
                        },
                        param_id,
                        cookie: cookie as *mut c_void,
                        note_id,
                        port_index,
                        channel,
                        key,
                        value,
                    },
                },
                EventKind::Midi { port_index, data } => ClapStoredEvent {
                    midi: ClapEventMidi {
                        header: ClapEventHeader {
                            size: size_of::<ClapEventMidi>() as u32,
                            time: e.sample_offset,
                            space_id: CLAP_CORE_EVENT_SPACE_ID,
                            r#type: CLAP_EVENT_MIDI,
                            flags: e.flags,
                        },
                        port_index,
                        data,
                    },
                },
                EventKind::AllNotesOff | EventKind::AllSoundOff => ClapStoredEvent {
                    note: ClapEventNote {
                        header: ClapEventHeader {
                            size: size_of::<ClapEventNote>() as u32,
                            time: e.sample_offset,
                            space_id: CLAP_CORE_EVENT_SPACE_ID,
                            r#type: CLAP_EVENT_NOTE_CHOKE,
                            flags: e.flags,
                        },
                        note_id: -1,
                        port_index: -1,
                        channel: -1,
                        key: -1,
                        velocity: 0.0,
                    },
                },
            };
            self.items.push(stored);
        }
        for m in param_mods {
            self.items.push(ClapStoredEvent {
                param_mod: ClapEventParamMod {
                    header: ClapEventHeader {
                        size: size_of::<ClapEventParamMod>() as u32,
                        time: m.sample_offset,
                        space_id: CLAP_CORE_EVENT_SPACE_ID,
                        r#type: CLAP_EVENT_PARAM_MOD,
                        flags: CLAP_EVENT_IS_LIVE,
                    },
                    param_id: m.param_id,
                    cookie: m.cookie as *mut c_void,
                    note_id: m.note_id,
                    port_index: m.port_index,
                    channel: m.channel,
                    key: m.key,
                    amount: m.amount,
                },
            });
        }
        self.items.sort_by(|a, b| {
            // SAFETY: Every ClapStoredEvent variant starts with ClapEventHeader at offset 0.
            let ha = unsafe { a.header };
            // SAFETY: Every ClapStoredEvent variant starts with ClapEventHeader at offset 0.
            let hb = unsafe { b.header };
            let tier = |r#type: u16| -> u8 {
                match r#type {
                    CLAP_EVENT_PARAM_VALUE => 1,
                    CLAP_EVENT_PARAM_MOD => 2,
                    _ => 0,
                }
            };
            ha.time
                .cmp(&hb.time)
                .then_with(|| tier(ha.r#type).cmp(&tier(hb.r#type)))
        });
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    #[must_use]
    pub fn headers(&self) -> Vec<ClapEventHeader> {
        self.items
            .iter()
            .map(|item| {
                // SAFETY: Every ClapStoredEvent variant starts with ClapEventHeader at offset 0.
                unsafe { item.header }
            })
            .collect()
    }

    #[must_use]
    pub fn as_input_events(&self) -> ClapInputEvents {
        ClapInputEvents {
            ctx: (self as *const Self) as *mut c_void,
            size: Some(clap_input_events_size),
            get: Some(clap_input_events_get),
        }
    }
}

unsafe extern "C" fn clap_input_events_size(list: *const ClapInputEvents) -> u32 {
    if list.is_null() {
        return 0;
    }
    // SAFETY: Caller passes a valid ClapInputEvents whose ctx points to ClapEventList.
    let ctx = unsafe { (*list).ctx } as *const ClapEventList;
    if ctx.is_null() {
        return 0;
    }
    // SAFETY: ctx remains alive for the duration of process() / flush().
    let event_list = unsafe { &*ctx };
    u32::try_from(event_list.items.len()).unwrap_or(u32::MAX)
}

unsafe extern "C" fn clap_input_events_get(
    list: *const ClapInputEvents,
    index: u32,
) -> *const ClapEventHeader {
    if list.is_null() {
        return std::ptr::null();
    }
    // SAFETY: Caller passes a valid ClapInputEvents whose ctx points to ClapEventList.
    let ctx = unsafe { (*list).ctx } as *const ClapEventList;
    if ctx.is_null() {
        return std::ptr::null();
    }
    // SAFETY: ctx remains alive for the duration of process() / flush().
    let event_list = unsafe { &*ctx };
    let Some(item) = event_list.items.get(index as usize) else {
        return std::ptr::null();
    };
    // SAFETY: ClapStoredEvent is #[repr(C)] with header as the common initial sequence.
    unsafe { &item.header as *const ClapEventHeader }
}
