use std::cell::UnsafeCell;
use std::ffi::{c_char, c_void, CStr, CString};
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use libloading::Library;

use crate::clap::abi::{
    clap_version_is_compatible, ClapAudioBuffer, ClapEventHeader, ClapEventList,
    ClapEventParamValue, ClapHost, ClapHostGui, ClapHostLatency, ClapHostParams, ClapHostState,
    ClapIStream, ClapOStream, ClapOutputEvents, ClapParamInfo, ClapPlugin, ClapPluginEntry,
    ClapPluginFactory, ClapPluginGui, ClapPluginLatency, ClapPluginParams, ClapPluginState,
    ClapProcess, ClapWindow, ClapWindowHandle, CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_PARAM_VALUE,
    CLAP_EXT_GUI, CLAP_EXT_LATENCY, CLAP_EXT_PARAMS, CLAP_EXT_STATE, CLAP_PLUGIN_FACTORY_ID,
    CLAP_PROCESS_ERROR, CLAP_VERSION,
};
use crate::editor::EditorSurface;
use crate::lifecycle::{FlushOutcome, LatencyNotifyOutcome, LifecycleMachine};
use crate::types::{
    sort_descriptors, EditorSize, Event, ParamModEvent, PluginDescriptor, PluginError,
    PluginFormat, PluginHostBackend, PluginId, PluginInstance, PluginParamInfo, RawWindowHandle,
};

pub const CLAP_PARAM_IS_STEPPED: u32 = 1 << 0;
pub const CLAP_PARAM_IS_PERIODIC: u32 = 1 << 1;
pub const CLAP_PARAM_IS_HIDDEN: u32 = 1 << 2;
pub const CLAP_PARAM_IS_READONLY: u32 = 1 << 3;
pub const CLAP_PARAM_IS_BYPASS: u32 = 1 << 4;
pub const CLAP_PARAM_IS_AUTOMATABLE: u32 = 1 << 5;
pub const CLAP_PARAM_IS_AUTOMATABLE_PER_NOTE_ID: u32 = 1 << 6;
pub const CLAP_PARAM_IS_AUTOMATABLE_PER_KEY: u32 = 1 << 7;
pub const CLAP_PARAM_IS_AUTOMATABLE_PER_CHANNEL: u32 = 1 << 8;
pub const CLAP_PARAM_IS_AUTOMATABLE_PER_PORT: u32 = 1 << 9;
pub const CLAP_PARAM_IS_MODULATABLE: u32 = 1 << 10;
pub const CLAP_PARAM_IS_MODULATABLE_PER_NOTE_ID: u32 = 1 << 11;
pub const CLAP_PARAM_IS_MODULATABLE_PER_KEY: u32 = 1 << 12;
pub const CLAP_PARAM_IS_MODULATABLE_PER_CHANNEL: u32 = 1 << 13;
pub const CLAP_PARAM_IS_MODULATABLE_PER_PORT: u32 = 1 << 14;
pub const CLAP_PARAM_REQUIRES_PROCESS: u32 = 1 << 15;
pub const CLAP_PARAM_IS_ENUM: u32 = 1 << 16;

pub const CLAP_PARAM_RESCAN_VALUES: u32 = 1 << 0;
pub const CLAP_PARAM_RESCAN_TEXT: u32 = 1 << 1;
pub const CLAP_PARAM_RESCAN_INFO: u32 = 1 << 2;
pub const CLAP_PARAM_RESCAN_ALL: u32 = 1 << 3;

pub const CLAP_PARAM_CLEAR_ALL: u32 = 1 << 0;
pub const CLAP_PARAM_CLEAR_AUTOMATION: u32 = 1 << 1;
pub const CLAP_PARAM_CLEAR_MODULATION: u32 = 1 << 2;

pub const CLAP_EVENT_PARAM_GESTURE_BEGIN: u16 = 7;
pub const CLAP_EVENT_PARAM_GESTURE_END: u16 = 8;

const UI_EVENT_RING_CAP: usize = 256;
const UI_EVENT_RING_MASK: usize = UI_EVENT_RING_CAP - 1;
const PARAM_CLEAR_RING_CAP: usize = 64;
const PARAM_CLEAR_RING_MASK: usize = PARAM_CLEAR_RING_CAP - 1;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClapEventParamGesture {
    pub header: ClapEventHeader,
    pub param_id: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClapParamFlags {
    pub raw: u32,
}

impl ClapParamFlags {
    #[must_use]
    pub const fn from_raw(raw: u32) -> Self {
        Self { raw }
    }

    #[must_use]
    pub const fn is_stepped(self) -> bool {
        (self.raw & CLAP_PARAM_IS_STEPPED) != 0
    }

    #[must_use]
    pub const fn is_periodic(self) -> bool {
        (self.raw & CLAP_PARAM_IS_PERIODIC) != 0
    }

    #[must_use]
    pub const fn is_hidden(self) -> bool {
        (self.raw & CLAP_PARAM_IS_HIDDEN) != 0
    }

    #[must_use]
    pub const fn is_readonly(self) -> bool {
        (self.raw & CLAP_PARAM_IS_READONLY) != 0
    }

    #[must_use]
    pub const fn is_bypass(self) -> bool {
        (self.raw & CLAP_PARAM_IS_BYPASS) != 0
    }

    #[must_use]
    pub const fn is_automatable(self) -> bool {
        (self.raw & CLAP_PARAM_IS_AUTOMATABLE) != 0
    }

    #[must_use]
    pub const fn is_modulatable(self) -> bool {
        (self.raw & CLAP_PARAM_IS_MODULATABLE) != 0
    }

    #[must_use]
    pub const fn is_enum(self) -> bool {
        (self.raw & CLAP_PARAM_IS_ENUM) != 0
    }

    #[must_use]
    pub const fn requires_process(self) -> bool {
        (self.raw & CLAP_PARAM_REQUIRES_PROCESS) != 0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClapEnumeratedParam {
    pub info: PluginParamInfo,
    pub module: String,
    pub flags: ClapParamFlags,
    pub is_stepped: bool,
    pub is_automatable: bool,
    pub is_modulatable: bool,
    pub is_hidden: bool,
    pub is_readonly: bool,
    pub is_bypass: bool,
    pub is_periodic: bool,
    pub is_enum: bool,
    pub requires_process: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClapUiParamEvent {
    BeginGesture {
        sample_offset: u32,
        param_id: u32,
        flags: u32,
    },
    ParamValue {
        sample_offset: u32,
        flags: u32,
        param_id: u32,
        cookie: usize,
        note_id: i32,
        port_index: i16,
        channel: i16,
        key: i16,
        value: f64,
    },
    EndGesture {
        sample_offset: u32,
        param_id: u32,
        flags: u32,
    },
}

const EMPTY_UI_PARAM_EVENT: ClapUiParamEvent = ClapUiParamEvent::BeginGesture {
    sample_offset: 0,
    param_id: 0,
    flags: 0,
};

struct ClapUiEventRing {
    slots: [UnsafeCell<ClapUiParamEvent>; UI_EVENT_RING_CAP],
    head: AtomicUsize,
    tail: AtomicUsize,
    dropped: AtomicU64,
}

// SAFETY: Single-producer (`process`/`flush` under `&mut self`) / single-consumer SPSC ring
// synchronized via Release/Acquire `head` and `tail` indices.
unsafe impl Sync for ClapUiEventRing {}

impl ClapUiEventRing {
    fn new() -> Self {
        Self {
            slots: std::array::from_fn(|_| UnsafeCell::new(EMPTY_UI_PARAM_EVENT)),
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
            dropped: AtomicU64::new(0),
        }
    }

    fn try_push(&self, event: ClapUiParamEvent) -> bool {
        let head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        if head.wrapping_sub(tail) >= UI_EVENT_RING_CAP {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        let idx = head & UI_EVENT_RING_MASK;
        // SAFETY: `head` owns this slot exclusively until `head` is advanced with Release.
        unsafe { *self.slots[idx].get() = event };
        self.head.store(head.wrapping_add(1), Ordering::Release);
        true
    }

    fn try_pop(&self) -> Option<ClapUiParamEvent> {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        if head == tail {
            return None;
        }
        let idx = tail & UI_EVENT_RING_MASK;
        // SAFETY: `tail` reads this committed slot exclusively until `tail` advances.
        let event = unsafe { *self.slots[idx].get() };
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        Some(event)
    }

    fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Acquire)
    }
}

struct ClapParamClearRing {
    slots: [UnsafeCell<(u32, u32)>; PARAM_CLEAR_RING_CAP],
    head: AtomicUsize,
    tail: AtomicUsize,
}

// SAFETY: Single-producer / single-consumer SPSC ring synchronized via Release/Acquire indices.
unsafe impl Sync for ClapParamClearRing {}

impl ClapParamClearRing {
    fn new() -> Self {
        Self {
            slots: std::array::from_fn(|_| UnsafeCell::new((0, 0))),
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    fn try_push(&self, param_id: u32, flags: u32) -> bool {
        let head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        if head.wrapping_sub(tail) >= PARAM_CLEAR_RING_CAP {
            return false;
        }
        let idx = head & PARAM_CLEAR_RING_MASK;
        // SAFETY: `head` owns this slot exclusively until stored below.
        unsafe { *self.slots[idx].get() = (param_id, flags) };
        self.head.store(head.wrapping_add(1), Ordering::Release);
        true
    }

    fn try_pop(&self) -> Option<(u32, u32)> {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        if head == tail {
            return None;
        }
        let idx = tail & PARAM_CLEAR_RING_MASK;
        // SAFETY: `tail` reads this committed slot exclusively until stored below.
        let entry = unsafe { *self.slots[idx].get() };
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        Some(entry)
    }
}

fn fixed_c_char_array_to_string(buf: &[c_char]) -> String {
    // SAFETY: Reinterpreting `[c_char]` bytes as `[u8]` of identical length for UTF-8 decoding.
    let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), buf.len()) };
    let len = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..len]).into_owned()
}

#[must_use]
pub fn resolve_clap_binary_path(path: &Path) -> PathBuf {
    if path.is_dir() {
        if let Some(stem) = path.file_stem() {
            let mac_bin = path.join("Contents").join("MacOS").join(stem);
            if mac_bin.exists() || path.extension().is_some_and(|ext| ext == "clap") {
                return mac_bin;
            }
        }
    }
    path.to_path_buf()
}

fn cstr_to_string(ptr: *const c_char, fallback: &str) -> String {
    if ptr.is_null() {
        return fallback.to_owned();
    }
    // SAFETY: Plugin descriptors expose NUL-terminated static C strings per CLAP 1.2 ABI.
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

pub struct ClapLibrary {
    _library: Option<Library>,
    entry: *const ClapPluginEntry,
    entry_initialized: bool,
}

// SAFETY: ClapLibrary holds an immutable module handle and entry table; deinit runs once on Drop.
unsafe impl Send for ClapLibrary {}

// SAFETY: ClapLibrary fields are immutable after construction and deinit runs only on final Drop.
unsafe impl Sync for ClapLibrary {}

impl ClapLibrary {
    pub fn load(path: &Path) -> Result<Self, PluginError> {
        let binary_path = resolve_clap_binary_path(path);
        // SAFETY: Dynamic library loading of a user-selected CLAP module at control-thread boundary.
        let library = unsafe { Library::new(&binary_path) }
            .map_err(|err| PluginError::LoadFailed(format!("{}: {err}", binary_path.display())))?;
        // SAFETY: CLAP 1.2 exports `clap_entry` symbol as a static ClapPluginEntry struct.
        let entry_symbol = unsafe { library.get::<*const ClapPluginEntry>(b"clap_entry\0") }
            .map_err(|_| PluginError::SymbolMissing("clap_entry"))?;
        let entry = *entry_symbol;
        Self::from_raw_entry(Some(library), entry, path)
    }

    pub fn from_in_memory_entry(
        entry: *const ClapPluginEntry,
        plugin_path: &Path,
    ) -> Result<Self, PluginError> {
        Self::from_raw_entry(None, entry, plugin_path)
    }

    fn from_raw_entry(
        library: Option<Library>,
        entry: *const ClapPluginEntry,
        plugin_path: &Path,
    ) -> Result<Self, PluginError> {
        if entry.is_null() {
            return Err(PluginError::SymbolMissing("clap_entry"));
        }
        // SAFETY: Verified non-null ClapPluginEntry pointer above.
        let entry_ref = unsafe { &*entry };
        if !clap_version_is_compatible(entry_ref.clap_version) {
            return Err(PluginError::InvalidFormat(format!(
                "incompatible CLAP version {}.{}.{}",
                entry_ref.clap_version.major,
                entry_ref.clap_version.minor,
                entry_ref.clap_version.revision
            )));
        }
        let init_fn = entry_ref
            .init
            .ok_or(PluginError::SymbolMissing("clap_entry.init"))?;
        let c_path = CString::new(plugin_path.to_string_lossy().as_bytes())
            .map_err(|_| PluginError::LoadFailed("plugin path contains interior NUL".to_owned()))?;
        let mut lifecycle = LifecycleMachine::new();
        // SAFETY: `c_path` is a valid NUL-terminated C string passed for the duration of `init`.
        let ok = unsafe { init_fn(c_path.as_ptr()) };
        lifecycle.on_entry_init(ok)?;
        Ok(Self {
            _library: library,
            entry,
            entry_initialized: lifecycle.should_call_entry_deinit(),
        })
    }

    #[must_use]
    pub const fn entry_initialized(&self) -> bool {
        self.entry_initialized
    }

    pub fn factory(&self) -> Result<*const ClapPluginFactory, PluginError> {
        if self.entry.is_null() {
            return Err(PluginError::SymbolMissing("clap_entry"));
        }
        // SAFETY: `self.entry` is non-null and initialized.
        let get_factory = unsafe { (*self.entry).get_factory }
            .ok_or(PluginError::SymbolMissing("clap_entry.get_factory"))?;
        // SAFETY: CLAP_PLUGIN_FACTORY_ID is NUL-terminated static bytes.
        let raw = unsafe { get_factory(CLAP_PLUGIN_FACTORY_ID.as_ptr().cast::<c_char>()) };
        if raw.is_null() {
            return Err(PluginError::SymbolMissing("clap.plugin-factory"));
        }
        Ok(raw.cast::<ClapPluginFactory>())
    }

    pub fn descriptors(&self, source_path: &Path) -> Result<Vec<PluginDescriptor>, PluginError> {
        let factory = self.factory()?;
        // SAFETY: `factory` was validated non-null by `factory()`.
        let count_fn = unsafe { (*factory).get_plugin_count }
            .ok_or(PluginError::SymbolMissing("factory.get_plugin_count"))?;
        // SAFETY: `factory` is valid for the lifetime of `self`.
        let desc_fn = unsafe { (*factory).get_plugin_descriptor }
            .ok_or(PluginError::SymbolMissing("factory.get_plugin_descriptor"))?;
        // SAFETY: `factory` points to a valid ClapPluginFactory.
        let count = unsafe { count_fn(factory) };
        let mut out = Vec::with_capacity(count as usize);
        for index in 0..count {
            // SAFETY: Index is bounded by `get_plugin_count`.
            let desc_ptr = unsafe { desc_fn(factory, index) };
            if desc_ptr.is_null() {
                continue;
            }
            // SAFETY: `desc_ptr` is non-null per check above.
            let desc = unsafe { &*desc_ptr };
            let stable_id = cstr_to_string(desc.id, "unknown.clap.plugin");
            let hash = blake3::hash(stable_id.as_bytes());
            let mut id_bytes = [0_u8; 8];
            id_bytes.copy_from_slice(&hash.as_bytes()[..8]);
            out.push(PluginDescriptor {
                id: PluginId(u64::from_le_bytes(id_bytes)),
                stable_id,
                name: cstr_to_string(desc.name, "Unnamed CLAP"),
                vendor: cstr_to_string(desc.vendor, "Unknown"),
                version: cstr_to_string(desc.version, "0.0.0"),
                format: PluginFormat::Clap,
                path: source_path.to_path_buf(),
                audio_inputs: 2,
                audio_outputs: 2,
                supports_note_input: true,
                supports_param_mod: true,
                has_gui: true,
                default_latency_frames: 0,
            });
        }
        sort_descriptors(&mut out);
        Ok(out)
    }
}

impl Drop for ClapLibrary {
    fn drop(&mut self) {
        if self.entry_initialized && !self.entry.is_null() {
            // SAFETY: `entry_initialized` is true only when `entry.init()` returned true.
            if let Some(deinit_fn) = unsafe { (*self.entry).deinit } {
                // SAFETY: Calling `entry.deinit()` exactly once after successful `entry.init()`.
                unsafe { deinit_fn() };
            }
        }
    }
}

struct ClapHostStateInner {
    host_name: CString,
    host_vendor: CString,
    host_url: CString,
    host_version: CString,
    in_activate_transition: AtomicBool,
    restart_requested: AtomicBool,
    callback_requested: AtomicBool,
    flush_requested: AtomicBool,
    dirty_marked: AtomicBool,
    rescan_flags: AtomicU32,
    param_clears: ClapParamClearRing,
    ui_events: ClapUiEventRing,
    host_latency: ClapHostLatency,
    host_gui: ClapHostGui,
    host_state: ClapHostState,
    host_params: ClapHostParams,
    host: ClapHost,
}

impl ClapHostStateInner {
    fn new_pinned() -> *mut Self {
        let inner = Box::new(Self {
            host_name: CString::new("Purloom Studio").expect("static host name"),
            host_vendor: CString::new("Project. Lotus").expect("static host vendor"),
            host_url: CString::new("https://purloom.studio").expect("static host url"),
            host_version: CString::new("0.1.0").expect("static host version"),
            in_activate_transition: AtomicBool::new(false),
            restart_requested: AtomicBool::new(false),
            callback_requested: AtomicBool::new(false),
            flush_requested: AtomicBool::new(false),
            dirty_marked: AtomicBool::new(false),
            rescan_flags: AtomicU32::new(0),
            param_clears: ClapParamClearRing::new(),
            ui_events: ClapUiEventRing::new(),
            host_latency: ClapHostLatency {
                changed: Some(host_latency_changed),
            },
            host_gui: ClapHostGui {
                resize_hints_changed: Some(host_gui_resize_hints_changed),
                request_resize: Some(host_gui_request_resize),
                closed: Some(host_gui_closed),
                request_show: Some(host_gui_request_show),
                request_hide: Some(host_gui_request_hide),
            },
            host_state: ClapHostState {
                mark_dirty: Some(host_state_mark_dirty),
            },
            host_params: ClapHostParams {
                rescan: Some(host_params_rescan),
                clear: Some(host_params_clear),
                request_flush: Some(host_params_request_flush),
            },
            host: ClapHost {
                clap_version: CLAP_VERSION,
                host_data: std::ptr::null_mut(),
                name: std::ptr::null(),
                vendor: std::ptr::null(),
                url: std::ptr::null(),
                version: std::ptr::null(),
                get_extension: Some(host_get_extension),
                request_restart: Some(host_request_restart),
                request_process: Some(host_request_process),
                request_callback: Some(host_request_callback),
            },
        });
        let raw = Box::into_raw(inner);
        // SAFETY: `raw` is a uniquely owned heap allocation of `ClapHostStateInner`.
        unsafe {
            let name_ptr = (*raw).host_name.as_ptr();
            let vendor_ptr = (*raw).host_vendor.as_ptr();
            let url_ptr = (*raw).host_url.as_ptr();
            let version_ptr = (*raw).host_version.as_ptr();
            (*raw).host.host_data = raw.cast::<c_void>();
            (*raw).host.name = name_ptr;
            (*raw).host.vendor = vendor_ptr;
            (*raw).host.url = url_ptr;
            (*raw).host.version = version_ptr;
        }
        raw
    }
}

unsafe extern "C" fn host_get_extension(
    host: *const ClapHost,
    extension_id: *const c_char,
) -> *const c_void {
    if host.is_null() || extension_id.is_null() {
        return std::ptr::null();
    }
    // SAFETY: `host` points to `ClapHostStateInner::host`.
    let inner_ptr = unsafe { (*host).host_data }.cast::<ClapHostStateInner>();
    if inner_ptr.is_null() {
        return std::ptr::null();
    }
    // SAFETY: `inner_ptr` stays alive until `ClapPluginInstance` drops.
    let inner = unsafe { &*inner_ptr };
    // SAFETY: `extension_id` is a NUL-terminated C string from the plugin.
    let ext = unsafe { CStr::from_ptr(extension_id) }.to_bytes_with_nul();
    if ext == CLAP_EXT_LATENCY {
        (&inner.host_latency as *const ClapHostLatency).cast::<c_void>()
    } else if ext == CLAP_EXT_GUI {
        (&inner.host_gui as *const ClapHostGui).cast::<c_void>()
    } else if ext == CLAP_EXT_STATE {
        (&inner.host_state as *const ClapHostState).cast::<c_void>()
    } else if ext == CLAP_EXT_PARAMS {
        (&inner.host_params as *const ClapHostParams).cast::<c_void>()
    } else {
        std::ptr::null()
    }
}

unsafe extern "C" fn host_request_restart(host: *const ClapHost) {
    if host.is_null() {
        return;
    }
    // SAFETY: `host.host_data` points to `ClapHostStateInner`.
    let inner_ptr = unsafe { (*host).host_data }.cast::<ClapHostStateInner>();
    if !inner_ptr.is_null() {
        // SAFETY: `inner_ptr` is valid for the instance lifetime.
        unsafe {
            (*inner_ptr)
                .restart_requested
                .store(true, Ordering::Release)
        };
    }
}

unsafe extern "C" fn host_request_process(_host: *const ClapHost) {}

unsafe extern "C" fn host_request_callback(host: *const ClapHost) {
    if host.is_null() {
        return;
    }
    // SAFETY: `host.host_data` points to `ClapHostStateInner`.
    let inner_ptr = unsafe { (*host).host_data }.cast::<ClapHostStateInner>();
    if !inner_ptr.is_null() {
        // SAFETY: `inner_ptr` is valid for the instance lifetime.
        unsafe {
            (*inner_ptr)
                .callback_requested
                .store(true, Ordering::Release)
        };
    }
}

unsafe extern "C" fn host_latency_changed(host: *const ClapHost) {
    if host.is_null() {
        return;
    }
    // SAFETY: `host.host_data` points to `ClapHostStateInner`.
    let inner_ptr = unsafe { (*host).host_data }.cast::<ClapHostStateInner>();
    if inner_ptr.is_null() {
        return;
    }
    // SAFETY: `inner_ptr` is valid for the instance lifetime.
    let inner = unsafe { &*inner_ptr };
    if !inner.in_activate_transition.load(Ordering::Acquire) {
        inner.restart_requested.store(true, Ordering::Release);
    }
}

unsafe extern "C" fn host_gui_resize_hints_changed(_host: *const ClapHost) {}

unsafe extern "C" fn host_gui_request_resize(
    _host: *const ClapHost,
    width: u32,
    height: u32,
) -> bool {
    width > 0 && height > 0
}

unsafe extern "C" fn host_gui_closed(_host: *const ClapHost, _was_destroyed: bool) {}

unsafe extern "C" fn host_gui_request_show(_host: *const ClapHost) -> bool {
    true
}

unsafe extern "C" fn host_gui_request_hide(_host: *const ClapHost) -> bool {
    true
}

unsafe extern "C" fn host_state_mark_dirty(host: *const ClapHost) {
    if host.is_null() {
        return;
    }
    // SAFETY: `host.host_data` points to `ClapHostStateInner`.
    let inner_ptr = unsafe { (*host).host_data }.cast::<ClapHostStateInner>();
    if !inner_ptr.is_null() {
        // SAFETY: `inner_ptr` is valid for the instance lifetime.
        unsafe { (*inner_ptr).dirty_marked.store(true, Ordering::Release) };
    }
}

unsafe extern "C" fn host_params_rescan(host: *const ClapHost, flags: u32) {
    if host.is_null() {
        return;
    }
    // SAFETY: `host.host_data` points to `ClapHostStateInner`.
    let inner_ptr = unsafe { (*host).host_data }.cast::<ClapHostStateInner>();
    if !inner_ptr.is_null() {
        // SAFETY: `inner_ptr` is valid for the instance lifetime.
        unsafe { (*inner_ptr).rescan_flags.fetch_or(flags, Ordering::AcqRel) };
    }
}

unsafe extern "C" fn host_params_clear(host: *const ClapHost, param_id: u32, flags: u32) {
    if host.is_null() {
        return;
    }
    // SAFETY: `host.host_data` points to `ClapHostStateInner`.
    let inner_ptr = unsafe { (*host).host_data }.cast::<ClapHostStateInner>();
    if !inner_ptr.is_null() {
        // SAFETY: `inner_ptr` is valid for the instance lifetime.
        let _ = unsafe { (*inner_ptr).param_clears.try_push(param_id, flags) };
    }
}

unsafe extern "C" fn host_params_request_flush(host: *const ClapHost) {
    if host.is_null() {
        return;
    }
    // SAFETY: `host.host_data` points to `ClapHostStateInner`.
    let inner_ptr = unsafe { (*host).host_data }.cast::<ClapHostStateInner>();
    if !inner_ptr.is_null() {
        // SAFETY: `inner_ptr` is valid for the instance lifetime.
        unsafe { (*inner_ptr).flush_requested.store(true, Ordering::Release) };
    }
}

struct OStreamCtx {
    bytes: Vec<u8>,
}

unsafe extern "C" fn ostream_write(
    stream: *const ClapOStream,
    buffer: *const c_void,
    size: u64,
) -> i64 {
    if stream.is_null() || buffer.is_null() {
        return -1;
    }
    // SAFETY: `stream.ctx` points to `OStreamCtx` during `state.save`.
    let ctx = unsafe { (*stream).ctx }.cast::<OStreamCtx>();
    if ctx.is_null() {
        return -1;
    }
    let Ok(len) = usize::try_from(size) else {
        return -1;
    };
    // SAFETY: Plugin provides `buffer` readable for `len` bytes.
    let slice = unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), len) };
    // SAFETY: `ctx` is uniquely borrowed during synchronous `state.save`.
    unsafe { (*ctx).bytes.extend_from_slice(slice) };
    size as i64
}

struct IStreamCtx<'a> {
    bytes: &'a [u8],
    offset: usize,
}

unsafe extern "C" fn istream_read(
    stream: *const ClapIStream,
    buffer: *mut c_void,
    size: u64,
) -> i64 {
    if stream.is_null() || buffer.is_null() {
        return -1;
    }
    // SAFETY: `stream.ctx` points to `IStreamCtx` during `state.load`.
    let ctx = unsafe { (*stream).ctx }.cast::<IStreamCtx<'_>>();
    if ctx.is_null() {
        return -1;
    }
    // SAFETY: `ctx` is uniquely borrowed during synchronous `state.load`.
    let reader = unsafe { &mut *ctx };
    let remaining = reader.bytes.len().saturating_sub(reader.offset);
    let to_read = usize::try_from(size).unwrap_or(remaining).min(remaining);
    if to_read > 0 {
        // SAFETY: `buffer` is writable for `to_read` bytes per CLAP stream contract.
        unsafe {
            std::ptr::copy_nonoverlapping(
                reader.bytes.as_ptr().add(reader.offset),
                buffer.cast::<u8>(),
                to_read,
            );
        }
        reader.offset += to_read;
    }
    to_read as i64
}

unsafe extern "C" fn output_events_try_push(
    list: *const ClapOutputEvents,
    event: *const ClapEventHeader,
) -> bool {
    if list.is_null() || event.is_null() {
        return false;
    }
    // SAFETY: `event` is non-null and points to a valid `ClapEventHeader`.
    let header = unsafe { *event };
    if header.space_id != CLAP_CORE_EVENT_SPACE_ID {
        return true;
    }
    // SAFETY: `list` is non-null; `ctx` may be null if caller only inspects core output without ring.
    let ring_ptr = unsafe { (*list).ctx }.cast::<ClapUiEventRing>();
    if ring_ptr.is_null() {
        return true;
    }
    // SAFETY: `ring_ptr` points to `ClapHostStateInner::ui_events` which outlives `process`/`flush`.
    let ring = unsafe { &*ring_ptr };
    match header.r#type {
        CLAP_EVENT_PARAM_VALUE => {
            if (header.size as usize) < size_of::<ClapEventParamValue>() {
                return false;
            }
            // SAFETY: Header size validated >= `ClapEventParamValue` above.
            let pv = unsafe { std::ptr::read_unaligned(event.cast::<ClapEventParamValue>()) };
            if !pv.value.is_finite() {
                return false;
            }
            ring.try_push(ClapUiParamEvent::ParamValue {
                sample_offset: pv.header.time,
                flags: pv.header.flags,
                param_id: pv.param_id,
                cookie: pv.cookie as usize,
                note_id: pv.note_id,
                port_index: pv.port_index,
                channel: pv.channel,
                key: pv.key,
                value: pv.value,
            })
        }
        CLAP_EVENT_PARAM_GESTURE_BEGIN => {
            if (header.size as usize) < size_of::<ClapEventParamGesture>() {
                return false;
            }
            // SAFETY: Header size validated >= `ClapEventParamGesture` above.
            let gesture =
                unsafe { std::ptr::read_unaligned(event.cast::<ClapEventParamGesture>()) };
            ring.try_push(ClapUiParamEvent::BeginGesture {
                sample_offset: gesture.header.time,
                param_id: gesture.param_id,
                flags: gesture.header.flags,
            })
        }
        CLAP_EVENT_PARAM_GESTURE_END => {
            if (header.size as usize) < size_of::<ClapEventParamGesture>() {
                return false;
            }
            // SAFETY: Header size validated >= `ClapEventParamGesture` above.
            let gesture =
                unsafe { std::ptr::read_unaligned(event.cast::<ClapEventParamGesture>()) };
            ring.try_push(ClapUiParamEvent::EndGesture {
                sample_offset: gesture.header.time,
                param_id: gesture.param_id,
                flags: gesture.header.flags,
            })
        }
        _ => true,
    }
}

pub struct ClapPluginInstance {
    _library: Arc<ClapLibrary>,
    host_inner: *mut ClapHostStateInner,
    plugin: *const ClapPlugin,
    lifecycle: LifecycleMachine,
    editor: EditorSurface,
    gui_created: bool,
    latency_frames: u32,
    sample_rate: u32,
    max_frames: u32,
    in_ptrs: Vec<*mut f32>,
    out_ptrs: Vec<*mut f32>,
    silence_scratch: Vec<f32>,
    event_list: ClapEventList,
}

// SAFETY: PluginInstance requires &mut self for all calls; host and plugin pointers stay pinned.
unsafe impl Send for ClapPluginInstance {}

impl ClapPluginInstance {
    pub fn instantiate_from_library(
        library: Arc<ClapLibrary>,
        desc: &PluginDescriptor,
        rate: u32,
        max_frames: u32,
    ) -> Result<Self, PluginError> {
        if rate == 0 || max_frames == 0 {
            return Err(PluginError::ActivationFailed {
                rate,
                min_frames: 1,
                max_frames,
                reason: "invalid sample rate or max_frames".to_owned(),
            });
        }
        let factory = library.factory()?;
        // SAFETY: `factory` is validated non-null by `library.factory()`.
        let create_fn = unsafe { (*factory).create_plugin }
            .ok_or(PluginError::SymbolMissing("factory.create_plugin"))?;
        let c_id = CString::new(desc.stable_id.as_str())
            .map_err(|_| PluginError::InvalidFormat("plugin id contains NUL".to_owned()))?;
        let host_inner = ClapHostStateInner::new_pinned();
        // SAFETY: `host_inner` was created by `Box::into_raw` and remains valid until Drop.
        let host_ptr = unsafe { &(*host_inner).host as *const ClapHost };

        // SAFETY: `factory`, `host_ptr`, and `c_id` are valid for `create_plugin`.
        let plugin = unsafe { create_fn(factory, host_ptr, c_id.as_ptr()) };
        if plugin.is_null() {
            // SAFETY: Reclaim `host_inner` before returning error.
            unsafe { drop(Box::from_raw(host_inner)) };
            return Err(PluginError::InitFailed(format!(
                "create_plugin returned null for {}",
                desc.stable_id
            )));
        }

        let mut lifecycle = LifecycleMachine::new();
        lifecycle.mark_loaded()?;

        // SAFETY: `plugin` is non-null.
        let plugin_ref = unsafe { &*plugin };
        let Some(init_fn) = plugin_ref.init else {
            if let Some(destroy_fn) = plugin_ref.destroy {
                // SAFETY: Destroy created plugin when required `init` symbol is missing.
                unsafe { destroy_fn(plugin) };
            }
            // SAFETY: Reclaim `host_inner` when required `init` symbol is missing.
            unsafe { drop(Box::from_raw(host_inner)) };
            return Err(PluginError::SymbolMissing("plugin.init"));
        };
        // SAFETY: Calling `plugin.init(plugin)` once in Loaded state.
        let init_ok = unsafe { init_fn(plugin) };
        if let Err(err) = lifecycle.on_plugin_init(init_ok) {
            if let Some(destroy_fn) = plugin_ref.destroy {
                // SAFETY: CLAP rule requires calling `plugin.destroy()` when `plugin.init()` returns false.
                unsafe { destroy_fn(plugin) };
            }
            // SAFETY: Reclaim `host_inner` after destroying plugin.
            unsafe { drop(Box::from_raw(host_inner)) };
            return Err(err);
        }

        let Some(activate_fn) = plugin_ref.activate else {
            if let Some(destroy_fn) = plugin_ref.destroy {
                // SAFETY: Destroy initialized plugin before returning missing symbol error.
                unsafe { destroy_fn(plugin) };
            }
            // SAFETY: Reclaim `host_inner` after destroying plugin.
            unsafe { drop(Box::from_raw(host_inner)) };
            return Err(PluginError::SymbolMissing("plugin.activate"));
        };
        // SAFETY: `host_inner` is valid.
        unsafe {
            (*host_inner)
                .in_activate_transition
                .store(true, Ordering::Release);
        }
        // SAFETY: Calling `plugin.activate` in Initialized state with validated rate and frame bounds.
        let activated = unsafe { activate_fn(plugin, f64::from(rate), 1, max_frames) };
        if !activated {
            // SAFETY: Clear activate transition flag before cleanup.
            unsafe {
                (*host_inner)
                    .in_activate_transition
                    .store(false, Ordering::Release);
            }
            if let Some(destroy_fn) = plugin_ref.destroy {
                // SAFETY: Plugin failed activation before start; destroy cleans plugin allocations.
                unsafe { destroy_fn(plugin) };
            }
            // SAFETY: Reclaim `host_inner` after destroying plugin.
            unsafe { drop(Box::from_raw(host_inner)) };
            return Err(PluginError::ActivationFailed {
                rate,
                min_frames: 1,
                max_frames,
                reason: "clap_plugin::activate returned false".to_owned(),
            });
        }
        if let Err(err) = lifecycle.activate(rate, 1, max_frames) {
            if let Some(deactivate_fn) = plugin_ref.deactivate {
                // SAFETY: Deactivating plugin before destroy on invalid activation parameters.
                unsafe { deactivate_fn(plugin) };
            }
            if let Some(destroy_fn) = plugin_ref.destroy {
                // SAFETY: Destroying plugin on failure.
                unsafe { destroy_fn(plugin) };
            }
            // SAFETY: Reclaim `host_inner`.
            unsafe { drop(Box::from_raw(host_inner)) };
            return Err(err);
        }

        let latency_frames = Self::query_latency(plugin);
        // SAFETY: Exiting activate transition after querying latency.
        unsafe {
            (*host_inner)
                .in_activate_transition
                .store(false, Ordering::Release);
        }

        let Some(start_fn) = plugin_ref.start_processing else {
            if let Some(deactivate_fn) = plugin_ref.deactivate {
                // SAFETY: Deactivating plugin before destroy when start_processing is missing.
                unsafe { deactivate_fn(plugin) };
            }
            if let Some(destroy_fn) = plugin_ref.destroy {
                // SAFETY: Destroying plugin on missing symbol.
                unsafe { destroy_fn(plugin) };
            }
            // SAFETY: Reclaim `host_inner`.
            unsafe { drop(Box::from_raw(host_inner)) };
            return Err(PluginError::SymbolMissing("plugin.start_processing"));
        };
        // SAFETY: Calling `plugin.start_processing` in Activated state.
        let started = unsafe { start_fn(plugin) };
        if let Err(err) = lifecycle.on_start_processing(started) {
            if let Some(deactivate_fn) = plugin_ref.deactivate {
                // SAFETY: Deactivating plugin before destroy after failed start_processing.
                unsafe { deactivate_fn(plugin) };
            }
            if let Some(destroy_fn) = plugin_ref.destroy {
                // SAFETY: Destroying plugin on instantiation failure.
                unsafe { destroy_fn(plugin) };
            }
            // SAFETY: Reclaim `host_inner`.
            unsafe { drop(Box::from_raw(host_inner)) };
            return Err(err);
        }

        let channels = usize::from(desc.audio_inputs.max(desc.audio_outputs).max(2));
        Ok(Self {
            _library: library,
            host_inner,
            plugin,
            lifecycle,
            editor: EditorSurface::new(),
            gui_created: false,
            latency_frames,
            sample_rate: rate,
            max_frames,
            in_ptrs: vec![std::ptr::null_mut(); channels],
            out_ptrs: vec![std::ptr::null_mut(); channels],
            silence_scratch: vec![0.0; max_frames as usize],
            event_list: ClapEventList::with_capacity(64),
        })
    }

    fn query_latency(plugin: *const ClapPlugin) -> u32 {
        let Some(ext) = Self::get_extension::<ClapPluginLatency>(plugin, CLAP_EXT_LATENCY) else {
            return 0;
        };
        // SAFETY: `ext` is a valid ClapPluginLatency pointer when non-null.
        let Some(get_fn) = (unsafe { (*ext).get }) else {
            return 0;
        };
        // SAFETY: `plugin` is activated and `get_fn` is valid.
        unsafe { get_fn(plugin) }
    }

    fn get_extension<T>(plugin: *const ClapPlugin, ext_id: &[u8]) -> Option<*const T> {
        if plugin.is_null() {
            return None;
        }
        // SAFETY: `plugin` is valid for the instance lifetime.
        let get_ext = unsafe { (*plugin).get_extension }?;
        // SAFETY: `ext_id` is NUL-terminated static bytes.
        let raw = unsafe { get_ext(plugin, ext_id.as_ptr().cast::<c_char>()) };
        if raw.is_null() {
            None
        } else {
            Some(raw.cast::<T>())
        }
    }

    #[must_use]
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    #[must_use]
    pub const fn max_frames(&self) -> u32 {
        self.max_frames
    }

    #[must_use]
    pub const fn lifecycle(&self) -> &LifecycleMachine {
        &self.lifecycle
    }

    #[must_use]
    pub const fn editor_surface(&self) -> &EditorSurface {
        &self.editor
    }

    #[must_use]
    pub fn restart_requested(&self) -> bool {
        // SAFETY: `host_inner` stays alive until Drop.
        let host_flag = unsafe { (*self.host_inner).restart_requested.load(Ordering::Acquire) };
        host_flag || self.lifecycle.pending_restart()
    }

    #[must_use]
    pub fn flush_requested(&self) -> bool {
        // SAFETY: `host_inner` stays alive until Drop.
        unsafe { (*self.host_inner).flush_requested.load(Ordering::Acquire) }
    }

    pub fn take_flush_requested(&self) -> bool {
        // SAFETY: `host_inner` stays alive until Drop.
        unsafe {
            (*self.host_inner)
                .flush_requested
                .swap(false, Ordering::AcqRel)
        }
    }

    pub fn take_param_rescan_flags(&self) -> u32 {
        // SAFETY: `host_inner` stays alive until Drop.
        unsafe { (*self.host_inner).rescan_flags.swap(0, Ordering::AcqRel) }
    }

    pub fn pop_param_clear(&self) -> Option<(u32, u32)> {
        // SAFETY: `host_inner` stays alive until Drop.
        unsafe { (*self.host_inner).param_clears.try_pop() }
    }

    pub fn drain_param_clears(&self) -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        while let Some(item) = self.pop_param_clear() {
            out.push(item);
        }
        out
    }

    pub fn take_callback_requested(&self) -> bool {
        // SAFETY: `host_inner` stays alive until Drop.
        unsafe {
            (*self.host_inner)
                .callback_requested
                .swap(false, Ordering::AcqRel)
        }
    }

    pub fn take_state_dirty(&self) -> bool {
        // SAFETY: `host_inner` stays alive until Drop.
        unsafe {
            (*self.host_inner)
                .dirty_marked
                .swap(false, Ordering::AcqRel)
        }
    }

    pub fn pop_ui_param_event(&self) -> Option<ClapUiParamEvent> {
        // SAFETY: `host_inner` stays alive until Drop.
        unsafe { (*self.host_inner).ui_events.try_pop() }
    }

    pub fn drain_ui_param_events(&self) -> Vec<ClapUiParamEvent> {
        let mut out = Vec::new();
        while let Some(ev) = self.pop_ui_param_event() {
            out.push(ev);
        }
        out
    }

    #[must_use]
    pub fn dropped_ui_param_events(&self) -> u64 {
        // SAFETY: `host_inner` stays alive until Drop.
        unsafe { (*self.host_inner).ui_events.dropped() }
    }

    #[must_use]
    pub fn enumerate_param_details(&self) -> Vec<ClapEnumeratedParam> {
        let Some(params_ext) =
            Self::get_extension::<ClapPluginParams>(self.plugin, CLAP_EXT_PARAMS)
        else {
            return Vec::new();
        };
        // SAFETY: `params_ext` is non-null and valid for the plugin lifetime.
        let (Some(count_fn), Some(get_info_fn)) = (unsafe { (*params_ext).count }, unsafe {
            (*params_ext).get_info
        }) else {
            return Vec::new();
        };
        // SAFETY: `self.plugin` is initialized/activated.
        let count = unsafe { count_fn(self.plugin) };
        let mut out = Vec::with_capacity(count as usize);
        for index in 0..count {
            // SAFETY: `ClapParamInfo` is a `#[repr(C)]` POD struct zero-initialized before FFI write.
            let mut raw: ClapParamInfo = unsafe { std::mem::zeroed() };
            // SAFETY: `raw` is valid writable storage and `index < count`.
            if !unsafe { get_info_fn(self.plugin, index, &mut raw) } {
                continue;
            }
            let name = fixed_c_char_array_to_string(&raw.name);
            let module = fixed_c_char_array_to_string(&raw.module);
            let flags = ClapParamFlags::from_raw(raw.flags);
            let info = PluginParamInfo {
                id: raw.id,
                name,
                min: raw.min_value,
                max: raw.max_value,
                default: raw.default_value,
                is_modulatable: flags.is_modulatable(),
                cookie: raw.cookie as usize,
            };
            out.push(ClapEnumeratedParam {
                info,
                module,
                flags,
                is_stepped: flags.is_stepped(),
                is_automatable: flags.is_automatable(),
                is_modulatable: flags.is_modulatable(),
                is_hidden: flags.is_hidden(),
                is_readonly: flags.is_readonly(),
                is_bypass: flags.is_bypass(),
                is_periodic: flags.is_periodic(),
                is_enum: flags.is_enum(),
                requires_process: flags.requires_process(),
            });
        }
        out
    }

    #[must_use]
    pub fn enumerate_params(&self) -> Vec<PluginParamInfo> {
        self.enumerate_param_details()
            .into_iter()
            .map(|p| p.info)
            .collect()
    }

    #[must_use]
    pub fn get_param_value(&self, param_id: u32) -> Option<f64> {
        let params_ext = Self::get_extension::<ClapPluginParams>(self.plugin, CLAP_EXT_PARAMS)?;
        // SAFETY: `params_ext` is non-null.
        let get_value_fn = unsafe { (*params_ext).get_value }?;
        let mut out_value = 0.0_f64;
        // SAFETY: `out_value` is valid writable storage.
        let ok = unsafe { get_value_fn(self.plugin, param_id, &mut out_value) };
        if ok && out_value.is_finite() {
            Some(out_value)
        } else {
            None
        }
    }

    #[must_use]
    pub fn format_param_value(&self, param_id: u32, value: f64) -> Option<String> {
        let params_ext = Self::get_extension::<ClapPluginParams>(self.plugin, CLAP_EXT_PARAMS)?;
        // SAFETY: `params_ext` is non-null.
        let value_to_text_fn = unsafe { (*params_ext).value_to_text }?;
        let mut buf = [0 as c_char; 256];
        // SAFETY: `buf` is a writable 256-byte C char buffer.
        let ok = unsafe {
            value_to_text_fn(
                self.plugin,
                param_id,
                value,
                buf.as_mut_ptr(),
                buf.len() as u32,
            )
        };
        if ok {
            Some(fixed_c_char_array_to_string(&buf))
        } else {
            None
        }
    }

    #[must_use]
    pub fn parse_param_value(&self, param_id: u32, text: &str) -> Option<f64> {
        let params_ext = Self::get_extension::<ClapPluginParams>(self.plugin, CLAP_EXT_PARAMS)?;
        // SAFETY: `params_ext` is non-null.
        let text_to_value_fn = unsafe { (*params_ext).text_to_value }?;
        let c_text = CString::new(text).ok()?;
        let mut out_value = 0.0_f64;
        // SAFETY: `c_text` is NUL-terminated and `out_value` is writable.
        let ok =
            unsafe { text_to_value_fn(self.plugin, param_id, c_text.as_ptr(), &mut out_value) };
        if ok && out_value.is_finite() {
            Some(out_value)
        } else {
            None
        }
    }

    pub fn stop_processing(&mut self) -> Result<(), PluginError> {
        if self.lifecycle.state() != crate::lifecycle::PluginLifecycleState::Processing {
            return Err(PluginError::InvalidState {
                expected: "Processing",
                actual: format!("{:?}", self.lifecycle.state()),
            });
        }
        // SAFETY: `self.plugin` is valid for the instance lifetime.
        if let Some(stop_fn) = unsafe { (*self.plugin).stop_processing } {
            // SAFETY: Calling `plugin.stop_processing` while in `Processing` state.
            unsafe { stop_fn(self.plugin) };
        }
        self.lifecycle.stop_processing()
    }

    pub fn start_processing(&mut self) -> Result<(), PluginError> {
        if !matches!(
            self.lifecycle.state(),
            crate::lifecycle::PluginLifecycleState::Activated { .. }
        ) {
            return Err(PluginError::InvalidState {
                expected: "Activated",
                actual: format!("{:?}", self.lifecycle.state()),
            });
        }
        // SAFETY: `self.plugin` is valid for the instance lifetime.
        let start_fn = unsafe { (*self.plugin).start_processing }
            .ok_or(PluginError::SymbolMissing("plugin.start_processing"))?;
        // SAFETY: Calling `plugin.start_processing` while in `Activated` state.
        let started = unsafe { start_fn(self.plugin) };
        self.lifecycle.on_start_processing(started)
    }

    pub fn notify_latency_changed_from_plugin(&mut self) -> LatencyNotifyOutcome {
        // SAFETY: `host_inner` is valid for the instance lifetime.
        let in_activate = unsafe {
            (*self.host_inner)
                .in_activate_transition
                .load(Ordering::Acquire)
        };
        let outcome = self.lifecycle.on_latency_changed(in_activate);
        if outcome == LatencyNotifyOutcome::RequestRestart {
            // SAFETY: `host_inner` stays alive until Drop.
            unsafe {
                (*self.host_inner)
                    .restart_requested
                    .store(true, Ordering::Release);
            }
        }
        outcome
    }

    pub fn request_param_flush(
        &mut self,
        on_audio_thread: bool,
    ) -> Result<FlushOutcome, PluginError> {
        self.flush_params(&[], &[], on_audio_thread)
    }

    pub fn flush_params(
        &mut self,
        events: &[Event],
        param_mods: &[ParamModEvent],
        on_audio_thread: bool,
    ) -> Result<FlushOutcome, PluginError> {
        let outcome = self.lifecycle.request_flush(on_audio_thread)?;
        if outcome == FlushOutcome::ExecuteImmediate {
            // SAFETY: `host_inner` stays alive until Drop.
            unsafe {
                (*self.host_inner)
                    .flush_requested
                    .store(false, Ordering::Release);
            }
            if let Some(params_ext) =
                Self::get_extension::<ClapPluginParams>(self.plugin, CLAP_EXT_PARAMS)
            {
                // SAFETY: `params_ext` is non-null.
                if let Some(flush_fn) = unsafe { (*params_ext).flush } {
                    self.event_list.refill_from_host_events(events, param_mods);
                    let in_events = self.event_list.as_input_events();
                    // SAFETY: `host_inner` stays alive until Drop; `ui_events` is lock-free SPSC.
                    let ui_ring_ptr = unsafe { std::ptr::addr_of!((*self.host_inner).ui_events) }
                        .cast_mut()
                        .cast::<c_void>();
                    let out_events = ClapOutputEvents {
                        ctx: ui_ring_ptr,
                        try_push: Some(output_events_try_push),
                    };
                    // SAFETY: Invoking `params.flush` on main thread outside Processing state.
                    unsafe { flush_fn(self.plugin, &in_events, &out_events) };
                }
            }
        }
        Ok(outcome)
    }

    pub fn service_requested_param_flush(
        &mut self,
        on_audio_thread: bool,
        events: &[Event],
        param_mods: &[ParamModEvent],
    ) -> Result<Option<FlushOutcome>, PluginError> {
        if self.flush_requested() || self.lifecycle.pending_flush() {
            let outcome = self.flush_params(events, param_mods, on_audio_thread)?;
            Ok(Some(outcome))
        } else {
            Ok(None)
        }
    }

    pub fn on_dpi_changed(&mut self, new_scale: f32) -> Result<bool, PluginError> {
        let should_set_scale = self.editor.on_dpi_changed(new_scale)?;
        if should_set_scale && self.gui_created {
            if let Some(gui) = Self::get_extension::<ClapPluginGui>(self.plugin, CLAP_EXT_GUI) {
                // SAFETY: `gui` is valid for the plugin lifetime.
                if let Some(set_scale) = unsafe { (*gui).set_scale } {
                    // SAFETY: Called on control/UI thread for non-Cocoa surfaces.
                    unsafe {
                        set_scale(self.plugin, f64::from(new_scale));
                    }
                }
            }
        }
        Ok(should_set_scale)
    }
}

impl PluginInstance for ClapPluginInstance {
    fn latency_frames(&self) -> u32 {
        self.latency_frames
    }

    fn process(
        &mut self,
        audio_in: &[&[f32]],
        audio_out: &mut [&mut [f32]],
        events: &[Event],
        param_mods: &[ParamModEvent],
    ) -> Result<(), PluginError> {
        if self.lifecycle.state() != crate::lifecycle::PluginLifecycleState::Processing {
            return Err(PluginError::InvalidState {
                expected: "Processing",
                actual: format!("{:?}", self.lifecycle.state()),
            });
        }
        let frames = audio_out
            .first()
            .map(|ch| ch.len())
            .or_else(|| audio_in.first().map(|ch| ch.len()))
            .unwrap_or(0);
        if frames > self.max_frames as usize {
            return Err(PluginError::InvalidBufferLayout(format!(
                "frame count {frames} exceeds activated max_frames {}",
                self.max_frames
            )));
        }
        for ch in audio_out.iter() {
            if ch.len() != frames {
                return Err(PluginError::InvalidBufferLayout(
                    "mismatched output channel frame counts".to_owned(),
                ));
            }
        }
        for ch in audio_in.iter() {
            if ch.len() != frames {
                return Err(PluginError::InvalidBufferLayout(
                    "mismatched input channel frame counts".to_owned(),
                ));
            }
        }
        if frames == 0 {
            return Ok(());
        }

        if self.in_ptrs.len() < audio_in.len() {
            self.in_ptrs.resize(audio_in.len(), std::ptr::null_mut());
        }
        if self.out_ptrs.len() < audio_out.len() {
            self.out_ptrs.resize(audio_out.len(), std::ptr::null_mut());
        }
        if self.silence_scratch.len() < frames {
            self.silence_scratch.resize(frames, 0.0);
        }

        for (i, ch) in audio_in.iter().enumerate() {
            self.in_ptrs[i] = ch.as_ptr().cast_mut();
        }
        for (i, ch) in audio_out.iter_mut().enumerate() {
            self.out_ptrs[i] = ch.as_mut_ptr();
        }

        let in_buf = ClapAudioBuffer {
            data32: if audio_in.is_empty() {
                std::ptr::null_mut()
            } else {
                self.in_ptrs.as_mut_ptr()
            },
            data64: std::ptr::null_mut(),
            channel_count: audio_in.len() as u32,
            latency: 0,
            constant_mask: 0,
        };
        let mut out_buf = ClapAudioBuffer {
            data32: if audio_out.is_empty() {
                std::ptr::null_mut()
            } else {
                self.out_ptrs.as_mut_ptr()
            },
            data64: std::ptr::null_mut(),
            channel_count: audio_out.len() as u32,
            latency: self.latency_frames,
            constant_mask: 0,
        };

        self.event_list.refill_from_host_events(events, param_mods);
        let in_events = self.event_list.as_input_events();
        // SAFETY: `host_inner` stays alive until Drop; `ui_events` is a lock-free SPSC ring.
        let ui_ring_ptr = unsafe { std::ptr::addr_of!((*self.host_inner).ui_events) }
            .cast_mut()
            .cast::<c_void>();
        let out_events = ClapOutputEvents {
            ctx: ui_ring_ptr,
            try_push: Some(output_events_try_push),
        };
        let clap_process = ClapProcess {
            steady_time: -1,
            frames_count: frames as u32,
            transport: std::ptr::null(),
            audio_inputs: if audio_in.is_empty() {
                std::ptr::null()
            } else {
                &in_buf
            },
            audio_outputs: if audio_out.is_empty() {
                std::ptr::null_mut()
            } else {
                &mut out_buf
            },
            audio_inputs_count: u32::from(!audio_in.is_empty()),
            audio_outputs_count: u32::from(!audio_out.is_empty()),
            in_events: &in_events,
            out_events: &out_events,
        };

        // SAFETY: `self.plugin` is valid and in Processing state.
        let process_fn = unsafe { (*self.plugin).process }
            .ok_or(PluginError::SymbolMissing("plugin.process"))?;
        let _ = self.lifecycle.consume_pending_flush();
        // SAFETY: `host_inner` stays alive until Drop.
        unsafe {
            (*self.host_inner)
                .flush_requested
                .store(false, Ordering::Release);
        }
        // SAFETY: All pointers inside `clap_process` remain valid for this synchronous call.
        let status = unsafe { process_fn(self.plugin, &clap_process) };
        if status == CLAP_PROCESS_ERROR {
            Err(PluginError::ProcessFailed(
                "clap_plugin::process returned CLAP_PROCESS_ERROR".to_owned(),
            ))
        } else {
            Ok(())
        }
    }

    fn save_opaque_state(&mut self) -> Result<Vec<u8>, PluginError> {
        let Some(state_ext) = Self::get_extension::<ClapPluginState>(self.plugin, CLAP_EXT_STATE)
        else {
            return Err(PluginError::Unsupported(
                "plugin does not implement clap.state".to_owned(),
            ));
        };
        let save_fn = {
            // SAFETY: `state_ext` is non-null and returned by the plugin's `get_extension`.
            unsafe { (*state_ext).save }
        }
        .ok_or(PluginError::SymbolMissing("clap.state.save"))?;
        let mut ctx = OStreamCtx { bytes: Vec::new() };
        let stream = ClapOStream {
            ctx: (&mut ctx as *mut OStreamCtx).cast::<c_void>(),
            write: Some(ostream_write),
        };
        // SAFETY: `self.plugin` and `stream` are valid for the duration of `save_fn`.
        let ok = unsafe { save_fn(self.plugin, &stream) };
        if ok {
            Ok(ctx.bytes)
        } else {
            Err(PluginError::StateSaveFailed(
                "clap_plugin_state::save returned false".to_owned(),
            ))
        }
    }

    fn load_opaque_state(&mut self, bytes: &[u8]) -> Result<(), PluginError> {
        let Some(state_ext) = Self::get_extension::<ClapPluginState>(self.plugin, CLAP_EXT_STATE)
        else {
            return Err(PluginError::Unsupported(
                "plugin does not implement clap.state".to_owned(),
            ));
        };
        let load_fn = {
            // SAFETY: `state_ext` is non-null and returned by the plugin's `get_extension`.
            unsafe { (*state_ext).load }
        }
        .ok_or(PluginError::SymbolMissing("clap.state.load"))?;
        let mut ctx = IStreamCtx { bytes, offset: 0 };
        let stream = ClapIStream {
            ctx: (&mut ctx as *mut IStreamCtx<'_>).cast::<c_void>(),
            read: Some(istream_read),
        };
        // SAFETY: `self.plugin` and `stream` are valid for the duration of `load_fn`.
        let ok = unsafe { load_fn(self.plugin, &stream) };
        if ok {
            Ok(())
        } else {
            Err(PluginError::StateLoadFailed(
                "clap_plugin_state::load returned false".to_owned(),
            ))
        }
    }

    fn open_editor(&mut self, parent: RawWindowHandle, scale: f32) -> Result<(), PluginError> {
        if self.gui_created {
            self.close_editor();
        }
        let Some(gui) = Self::get_extension::<ClapPluginGui>(self.plugin, CLAP_EXT_GUI) else {
            return Err(PluginError::Unsupported(
                "plugin does not implement clap.gui".to_owned(),
            ));
        };
        let plan = self.editor.open(
            parent,
            scale,
            EditorSize {
                width: 800,
                height: 600,
            },
            false,
        )?;
        let api_ptr = plan.window_api.as_ptr().cast::<c_char>();
        let is_floating = matches!(
            plan.embedding_mode,
            crate::editor::EmbeddingMode::FloatingWorkerWindow
        );
        // SAFETY: `gui` is valid for the plugin lifetime.
        let gui_ref = unsafe { &*gui };
        if let Some(create_fn) = gui_ref.create {
            // SAFETY: `api_ptr` points to static NUL-terminated bytes.
            if !unsafe { create_fn(self.plugin, api_ptr, is_floating) } {
                self.editor.close();
                return Err(PluginError::EditorError(
                    "clap_plugin_gui::create returned false".to_owned(),
                ));
            }
        }
        self.gui_created = true;

        if plan.should_call_set_scale {
            if let Some(set_scale_fn) = gui_ref.set_scale {
                // SAFETY: Calling set_scale before get_size/set_parent on physical-pixel backends.
                unsafe {
                    set_scale_fn(self.plugin, f64::from(scale));
                }
            }
        }

        let mut width = 800_u32;
        let mut height = 600_u32;
        if let Some(get_size_fn) = gui_ref.get_size {
            // SAFETY: `width` and `height` are valid writable out pointers.
            if unsafe { get_size_fn(self.plugin, &mut width, &mut height) }
                && width > 0
                && height > 0
            {
                let _ = self.editor.begin_host_resize();
                self.editor.end_host_resize(EditorSize { width, height });
            }
        }

        if !is_floating {
            if let Some(set_parent_fn) = gui_ref.set_parent {
                let handle = match parent {
                    RawWindowHandle::WindowsHwnd(hwnd) => ClapWindowHandle {
                        win32: hwnd as *mut c_void,
                    },
                    RawWindowHandle::MacOsNsView(view) => ClapWindowHandle {
                        cocoa: view as *mut c_void,
                    },
                    RawWindowHandle::LinuxX11Window(win) => ClapWindowHandle { x11: win },
                    RawWindowHandle::LinuxWaylandSurface(surf) => ClapWindowHandle {
                        ptr: surf as *mut c_void,
                    },
                    RawWindowHandle::Headless(id) => ClapWindowHandle {
                        ptr: id as *mut c_void,
                    },
                };
                let clap_win = ClapWindow {
                    api: api_ptr,
                    specific: handle,
                };
                // SAFETY: `clap_win` holds valid host window handle for the parent embedding call.
                let _ = unsafe { set_parent_fn(self.plugin, &clap_win) };
            }
        }
        if let Some(show_fn) = gui_ref.show {
            // SAFETY: Calling show after create/set_parent.
            let _ = unsafe { show_fn(self.plugin) };
        }
        Ok(())
    }

    fn close_editor(&mut self) {
        if self.gui_created {
            if let Some(gui) = Self::get_extension::<ClapPluginGui>(self.plugin, CLAP_EXT_GUI) {
                // SAFETY: `gui` is valid for the plugin lifetime.
                let gui_ref = unsafe { &*gui };
                if let Some(hide_fn) = gui_ref.hide {
                    // SAFETY: Hiding plugin GUI before destroying it.
                    let _ = unsafe { hide_fn(self.plugin) };
                }
                if let Some(destroy_fn) = gui_ref.destroy {
                    // SAFETY: Destroying GUI without stopping audio processing.
                    unsafe { destroy_fn(self.plugin) };
                }
            }
            self.gui_created = false;
        }
        self.editor.close();
    }
}

impl Drop for ClapPluginInstance {
    fn drop(&mut self) {
        self.close_editor();
        if !self.plugin.is_null() {
            // SAFETY: `self.plugin` is valid until `plugin.destroy()`.
            let plugin_ref = unsafe { &*self.plugin };
            if matches!(
                self.lifecycle.state(),
                crate::lifecycle::PluginLifecycleState::Processing
            ) {
                if let Some(stop_fn) = plugin_ref.stop_processing {
                    // SAFETY: Stopping processing prior to deactivation.
                    unsafe { stop_fn(self.plugin) };
                }
                let _ = self.lifecycle.stop_processing();
            }
            if matches!(
                self.lifecycle.state(),
                crate::lifecycle::PluginLifecycleState::Activated { .. }
            ) {
                if let Some(deactivate_fn) = plugin_ref.deactivate {
                    // SAFETY: Deactivating plugin prior to destroy.
                    unsafe { deactivate_fn(self.plugin) };
                }
                let _ = self.lifecycle.deactivate();
            }
            if let Some(destroy_fn) = plugin_ref.destroy {
                // SAFETY: Destroying CLAP plugin instance on drop.
                unsafe { destroy_fn(self.plugin) };
            }
        }
        if !self.host_inner.is_null() {
            // SAFETY: `self.host_inner` was allocated via `Box::into_raw` and plugin is destroyed.
            unsafe { drop(Box::from_raw(self.host_inner)) };
        }
    }
}

#[derive(Default)]
pub struct ClapHostBackend;

impl ClapHostBackend {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    fn collect_clap_candidates(paths: &[PathBuf]) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for root in paths {
            if !root.exists() {
                continue;
            }
            if root.extension().is_some_and(|ext| ext == "clap") {
                out.push(root.clone());
                continue;
            }
            if let Ok(entries) = std::fs::read_dir(root) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().is_some_and(|ext| ext == "clap") {
                        out.push(path);
                    }
                }
            }
        }
        out.sort();
        out
    }
}

impl PluginHostBackend for ClapHostBackend {
    fn scan(&mut self, paths: &[PathBuf]) -> Vec<PluginDescriptor> {
        let mut all = Vec::new();
        for candidate in Self::collect_clap_candidates(paths) {
            if let Ok(lib) = ClapLibrary::load(&candidate) {
                if let Ok(descs) = lib.descriptors(&candidate) {
                    all.extend(descs);
                }
            }
        }
        sort_descriptors(&mut all);
        all
    }

    fn instantiate(
        &mut self,
        desc: &PluginDescriptor,
        rate: u32,
        max_frames: u32,
    ) -> Result<Box<dyn PluginInstance>, PluginError> {
        if desc.format != PluginFormat::Clap {
            return Err(PluginError::InvalidFormat(format!(
                "ClapHostBackend expected Clap format for {}",
                desc.stable_id
            )));
        }
        let library = Arc::new(ClapLibrary::load(&desc.path)?);
        let instance =
            ClapPluginInstance::instantiate_from_library(library, desc, rate, max_frames)?;
        Ok(Box::new(instance))
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::{c_char, c_void, CStr};
    use std::mem::size_of;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering};
    use std::sync::Arc;

    use crate::clap::abi::{
        ClapEventHeader, ClapEventParamMod, ClapEventParamValue, ClapHost, ClapHostParams,
        ClapHostState, ClapIStream, ClapInputEvents, ClapOStream, ClapOutputEvents, ClapParamInfo,
        ClapPlugin, ClapPluginDescriptor, ClapPluginEntry, ClapPluginFactory, ClapPluginGui,
        ClapPluginLatency, ClapPluginParams, ClapPluginState, ClapProcess, ClapProcessStatus,
        ClapWindow, CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_IS_LIVE, CLAP_EVENT_NOTE_ON,
        CLAP_EVENT_PARAM_MOD, CLAP_EVENT_PARAM_VALUE, CLAP_EXT_GUI, CLAP_EXT_LATENCY,
        CLAP_EXT_PARAMS, CLAP_EXT_STATE, CLAP_NAME_SIZE, CLAP_PATH_SIZE, CLAP_PLUGIN_FACTORY_ID,
        CLAP_PROCESS_CONTINUE, CLAP_VERSION,
    };
    use crate::clap::loader::{
        ClapEventParamGesture, ClapLibrary, ClapPluginInstance, ClapUiParamEvent,
        CLAP_EVENT_PARAM_GESTURE_BEGIN, CLAP_EVENT_PARAM_GESTURE_END, CLAP_PARAM_CLEAR_AUTOMATION,
        CLAP_PARAM_IS_AUTOMATABLE, CLAP_PARAM_IS_MODULATABLE, CLAP_PARAM_IS_STEPPED,
        CLAP_PARAM_RESCAN_INFO, CLAP_PARAM_RESCAN_VALUES,
    };
    use crate::lifecycle::{FlushOutcome, LatencyNotifyOutcome, PluginLifecycleState};
    use crate::types::{
        Event, EventKind, ParamModEvent, PluginError, PluginInstance, PluginParamInfo,
        RawWindowHandle,
    };

    static ENTRY_INIT_RESULT: AtomicBool = AtomicBool::new(true);
    static ENTRY_DEINIT_CALLED: AtomicUsize = AtomicUsize::new(0);
    static PLUGIN_INIT_RESULT: AtomicBool = AtomicBool::new(true);
    static PLUGIN_DESTROY_CALLED: AtomicUsize = AtomicUsize::new(0);
    static PLUGIN_ACTIVATE_CALLED: AtomicUsize = AtomicUsize::new(0);
    static PLUGIN_START_RESULT: AtomicBool = AtomicBool::new(true);
    static PLUGIN_PROCESS_CALLED: AtomicUsize = AtomicUsize::new(0);
    static PLUGIN_LATENCY: AtomicU32 = AtomicU32::new(64);
    static PLUGIN_FLUSH_CALLED: AtomicUsize = AtomicUsize::new(0);
    static GUI_CREATE_CALLED: AtomicUsize = AtomicUsize::new(0);
    static GUI_DESTROY_CALLED: AtomicUsize = AtomicUsize::new(0);
    static GUI_SET_SCALE_CALLED: AtomicUsize = AtomicUsize::new(0);
    static GUI_SET_PARENT_CALLED: AtomicUsize = AtomicUsize::new(0);
    static LAST_GAIN_BITS: AtomicU32 = AtomicU32::new(0x3F80_0000);
    static LAST_EVENT_ORDER: [AtomicU32; 3] =
        [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];

    static TEST_ID: &[u8] = b"com.purloom.test.clap\0";
    static TEST_NAME: &[u8] = b"TestCLAP\0";
    static TEST_VENDOR: &[u8] = b"Purloom\0";
    static TEST_VERSION: &[u8] = b"1.2.0\0";

    struct SyncStatic<T>(T);

    // SAFETY: Test vtables hold immutable function pointers and static NUL-terminated byte literals.
    unsafe impl<T> Sync for SyncStatic<T> {}

    static TEST_DESC: SyncStatic<ClapPluginDescriptor> = SyncStatic(ClapPluginDescriptor {
        clap_version: CLAP_VERSION,
        id: TEST_ID.as_ptr().cast::<c_char>(),
        name: TEST_NAME.as_ptr().cast::<c_char>(),
        vendor: TEST_VENDOR.as_ptr().cast::<c_char>(),
        url: std::ptr::null(),
        manual_url: std::ptr::null(),
        support_url: std::ptr::null(),
        version: TEST_VERSION.as_ptr().cast::<c_char>(),
        description: std::ptr::null(),
        features: std::ptr::null(),
    });

    unsafe extern "C" fn test_entry_init(_path: *const c_char) -> bool {
        ENTRY_INIT_RESULT.load(Ordering::Acquire)
    }

    unsafe extern "C" fn test_entry_deinit() {
        ENTRY_DEINIT_CALLED.fetch_add(1, Ordering::AcqRel);
    }

    unsafe extern "C" fn test_get_factory(factory_id: *const c_char) -> *const c_void {
        if factory_id.is_null() {
            return std::ptr::null();
        }
        // SAFETY: `factory_id` is NUL-terminated.
        let req = unsafe { CStr::from_ptr(factory_id) }.to_bytes_with_nul();
        if req == CLAP_PLUGIN_FACTORY_ID {
            (&raw const TEST_FACTORY).cast::<c_void>()
        } else {
            std::ptr::null()
        }
    }

    unsafe extern "C" fn test_factory_count(_factory: *const ClapPluginFactory) -> u32 {
        1
    }

    unsafe extern "C" fn test_factory_desc(
        _factory: *const ClapPluginFactory,
        index: u32,
    ) -> *const ClapPluginDescriptor {
        if index == 0 {
            &raw const TEST_DESC.0
        } else {
            std::ptr::null()
        }
    }

    unsafe extern "C" fn test_factory_create(
        _factory: *const ClapPluginFactory,
        _host: *const ClapHost,
        plugin_id: *const c_char,
    ) -> *const ClapPlugin {
        if plugin_id.is_null() {
            return std::ptr::null();
        }
        // SAFETY: `plugin_id` is NUL-terminated.
        let req = unsafe { CStr::from_ptr(plugin_id) }.to_bytes_with_nul();
        if req == TEST_ID {
            &raw const TEST_PLUGIN.0
        } else {
            std::ptr::null()
        }
    }

    unsafe extern "C" fn test_plugin_init(_plugin: *const ClapPlugin) -> bool {
        PLUGIN_INIT_RESULT.load(Ordering::Acquire)
    }

    unsafe extern "C" fn test_plugin_destroy(_plugin: *const ClapPlugin) {
        PLUGIN_DESTROY_CALLED.fetch_add(1, Ordering::AcqRel);
    }

    unsafe extern "C" fn test_plugin_activate(
        _plugin: *const ClapPlugin,
        _rate: f64,
        _min: u32,
        _max: u32,
    ) -> bool {
        PLUGIN_ACTIVATE_CALLED.fetch_add(1, Ordering::AcqRel);
        true
    }

    unsafe extern "C" fn test_plugin_deactivate(_plugin: *const ClapPlugin) {}

    unsafe extern "C" fn test_plugin_start_processing(_plugin: *const ClapPlugin) -> bool {
        PLUGIN_START_RESULT.load(Ordering::Acquire)
    }

    unsafe extern "C" fn test_plugin_stop_processing(_plugin: *const ClapPlugin) {}

    unsafe extern "C" fn test_plugin_process(
        _plugin: *const ClapPlugin,
        process: *const ClapProcess,
    ) -> ClapProcessStatus {
        PLUGIN_PROCESS_CALLED.fetch_add(1, Ordering::AcqRel);
        // SAFETY: `process` is provided by `ClapPluginInstance::process`.
        let proc_ref = unsafe { &*process };
        if !proc_ref.in_events.is_null() {
            // SAFETY: `in_events` points to `ClapInputEvents`.
            let list = unsafe { &*proc_ref.in_events };
            if let (Some(size_fn), Some(get_fn)) = (list.size, list.get) {
                // SAFETY: Calling `ClapInputEvents::size` and `get`.
                let count = unsafe { size_fn(proc_ref.in_events) };
                for idx in 0..count.min(3) {
                    // SAFETY: `idx < count`.
                    let hdr = unsafe { get_fn(proc_ref.in_events, idx) };
                    if !hdr.is_null() {
                        // SAFETY: `hdr` points to `ClapEventHeader`.
                        let h: ClapEventHeader = unsafe { *hdr };
                        if h.space_id == CLAP_CORE_EVENT_SPACE_ID {
                            LAST_EVENT_ORDER[idx as usize]
                                .store(u32::from(h.r#type), Ordering::Release);
                        }
                    }
                }
            }
        }
        let gain = f32::from_bits(LAST_GAIN_BITS.load(Ordering::Acquire));
        if proc_ref.audio_inputs_count > 0 && proc_ref.audio_outputs_count > 0 {
            // SAFETY: Host provided valid audio input/output buffers for `frames_count`.
            let in_buf = unsafe { &*proc_ref.audio_inputs };
            // SAFETY: Host provided valid audio output buffer.
            let out_buf = unsafe { &*proc_ref.audio_outputs };
            let chans = in_buf.channel_count.min(out_buf.channel_count) as usize;
            let frames = proc_ref.frames_count as usize;
            for ch in 0..chans {
                // SAFETY: Channel pointer arrays have length >= `chans`.
                let src = unsafe { std::slice::from_raw_parts(*in_buf.data32.add(ch), frames) };
                // SAFETY: Channel pointer arrays have length >= `chans`.
                let dst =
                    unsafe { std::slice::from_raw_parts_mut(*out_buf.data32.add(ch), frames) };
                for (d, s) in dst.iter_mut().zip(src.iter()) {
                    *d = *s * gain;
                }
            }
        }
        CLAP_PROCESS_CONTINUE
    }

    unsafe extern "C" fn test_latency_get(_plugin: *const ClapPlugin) -> u32 {
        PLUGIN_LATENCY.load(Ordering::Acquire)
    }

    unsafe extern "C" fn test_state_save(
        _plugin: *const ClapPlugin,
        stream: *const ClapOStream,
    ) -> bool {
        if stream.is_null() {
            return false;
        }
        // SAFETY: `stream` is valid during `state.save`.
        let Some(write_fn) = (unsafe { (*stream).write }) else {
            return false;
        };
        let bits = LAST_GAIN_BITS.load(Ordering::Acquire).to_le_bytes();
        // SAFETY: `bits` is a valid 4-byte stack buffer.
        let written = unsafe { write_fn(stream, bits.as_ptr().cast::<c_void>(), 4) };
        written == 4
    }

    unsafe extern "C" fn test_state_load(
        _plugin: *const ClapPlugin,
        stream: *const ClapIStream,
    ) -> bool {
        if stream.is_null() {
            return false;
        }
        // SAFETY: `stream` is valid during `state.load`.
        let Some(read_fn) = (unsafe { (*stream).read }) else {
            return false;
        };
        let mut bits = [0_u8; 4];
        // SAFETY: `bits` is a valid 4-byte writable buffer.
        let read = unsafe { read_fn(stream, bits.as_mut_ptr().cast::<c_void>(), 4) };
        if read == 4 {
            LAST_GAIN_BITS.store(u32::from_le_bytes(bits), Ordering::Release);
            true
        } else {
            false
        }
    }

    unsafe extern "C" fn test_gui_create(
        _plugin: *const ClapPlugin,
        _api: *const c_char,
        _is_floating: bool,
    ) -> bool {
        GUI_CREATE_CALLED.fetch_add(1, Ordering::AcqRel);
        true
    }

    unsafe extern "C" fn test_gui_destroy(_plugin: *const ClapPlugin) {
        GUI_DESTROY_CALLED.fetch_add(1, Ordering::AcqRel);
    }

    unsafe extern "C" fn test_gui_set_scale(_plugin: *const ClapPlugin, _scale: f64) -> bool {
        GUI_SET_SCALE_CALLED.fetch_add(1, Ordering::AcqRel);
        true
    }

    unsafe extern "C" fn test_gui_get_size(
        _plugin: *const ClapPlugin,
        w: *mut u32,
        h: *mut u32,
    ) -> bool {
        if !w.is_null() && !h.is_null() {
            // SAFETY: Host provided non-null writable dimension pointers.
            unsafe {
                *w = 1024;
                *h = 768;
            }
        }
        true
    }

    unsafe extern "C" fn test_gui_set_parent(
        _plugin: *const ClapPlugin,
        _win: *const ClapWindow,
    ) -> bool {
        GUI_SET_PARENT_CALLED.fetch_add(1, Ordering::AcqRel);
        true
    }

    unsafe extern "C" fn test_gui_show(_plugin: *const ClapPlugin) -> bool {
        true
    }

    unsafe extern "C" fn test_gui_hide(_plugin: *const ClapPlugin) -> bool {
        true
    }

    unsafe extern "C" fn test_params_flush(
        _plugin: *const ClapPlugin,
        _in_events: *const ClapInputEvents,
        _out_events: *const ClapOutputEvents,
    ) {
        PLUGIN_FLUSH_CALLED.fetch_add(1, Ordering::AcqRel);
    }

    unsafe extern "C" fn test_plugin_get_extension(
        _plugin: *const ClapPlugin,
        id: *const c_char,
    ) -> *const c_void {
        if id.is_null() {
            return std::ptr::null();
        }
        // SAFETY: `id` is NUL-terminated.
        let ext = unsafe { CStr::from_ptr(id) }.to_bytes_with_nul();
        if ext == CLAP_EXT_LATENCY {
            (&raw const TEST_LATENCY_EXT).cast::<c_void>()
        } else if ext == CLAP_EXT_STATE {
            (&raw const TEST_STATE_EXT).cast::<c_void>()
        } else if ext == CLAP_EXT_GUI {
            (&raw const TEST_GUI_EXT).cast::<c_void>()
        } else if ext == CLAP_EXT_PARAMS {
            (&raw const TEST_PARAMS_EXT).cast::<c_void>()
        } else {
            std::ptr::null()
        }
    }

    static TEST_LATENCY_EXT: ClapPluginLatency = ClapPluginLatency {
        get: Some(test_latency_get),
    };
    static TEST_STATE_EXT: ClapPluginState = ClapPluginState {
        save: Some(test_state_save),
        load: Some(test_state_load),
    };
    static TEST_GUI_EXT: ClapPluginGui = ClapPluginGui {
        is_api_supported: None,
        get_preferred_api: None,
        create: Some(test_gui_create),
        destroy: Some(test_gui_destroy),
        set_scale: Some(test_gui_set_scale),
        get_size: Some(test_gui_get_size),
        can_resize: None,
        get_resize_hints: None,
        adjust_size: None,
        set_size: None,
        set_parent: Some(test_gui_set_parent),
        set_transient: None,
        suggest_title: None,
        show: Some(test_gui_show),
        hide: Some(test_gui_hide),
    };
    static TEST_PARAMS_EXT: ClapPluginParams = ClapPluginParams {
        count: None,
        get_info: None,
        get_value: None,
        value_to_text: None,
        text_to_value: None,
        flush: Some(test_params_flush),
    };
    static TEST_PLUGIN: SyncStatic<ClapPlugin> = SyncStatic(ClapPlugin {
        desc: &raw const TEST_DESC.0,
        plugin_data: std::ptr::null_mut(),
        init: Some(test_plugin_init),
        destroy: Some(test_plugin_destroy),
        activate: Some(test_plugin_activate),
        deactivate: Some(test_plugin_deactivate),
        start_processing: Some(test_plugin_start_processing),
        stop_processing: Some(test_plugin_stop_processing),
        reset: None,
        process: Some(test_plugin_process),
        get_extension: Some(test_plugin_get_extension),
        on_main_thread: None,
    });
    static TEST_FACTORY: ClapPluginFactory = ClapPluginFactory {
        get_plugin_count: Some(test_factory_count),
        get_plugin_descriptor: Some(test_factory_desc),
        create_plugin: Some(test_factory_create),
    };
    static TEST_ENTRY: ClapPluginEntry = ClapPluginEntry {
        clap_version: CLAP_VERSION,
        init: Some(test_entry_init),
        deinit: Some(test_entry_deinit),
        get_factory: Some(test_get_factory),
    };

    #[test]
    fn clap_abi_entry_and_plugin_guards_and_execution() {
        ENTRY_DEINIT_CALLED.store(0, Ordering::Release);
        ENTRY_INIT_RESULT.store(false, Ordering::Release);
        let err = ClapLibrary::from_in_memory_entry(&raw const TEST_ENTRY, Path::new("bad.clap"));
        assert!(matches!(err, Err(PluginError::InitFailed(_))));
        assert_eq!(ENTRY_DEINIT_CALLED.load(Ordering::Acquire), 0);

        ENTRY_INIT_RESULT.store(true, Ordering::Release);
        PLUGIN_INIT_RESULT.store(false, Ordering::Release);
        PLUGIN_DESTROY_CALLED.store(0, Ordering::Release);
        let lib = Arc::new(
            ClapLibrary::from_in_memory_entry(&raw const TEST_ENTRY, Path::new("ok.clap"))
                .expect("entry init"),
        );
        let descs = lib.descriptors(Path::new("ok.clap")).expect("descriptors");
        assert_eq!(descs.len(), 1);
        let res =
            ClapPluginInstance::instantiate_from_library(Arc::clone(&lib), &descs[0], 48_000, 256);
        assert!(matches!(res, Err(PluginError::InitFailed(_))));
        assert_eq!(PLUGIN_DESTROY_CALLED.load(Ordering::Acquire), 1);

        PLUGIN_INIT_RESULT.store(true, Ordering::Release);
        PLUGIN_START_RESULT.store(false, Ordering::Release);
        let res_start =
            ClapPluginInstance::instantiate_from_library(Arc::clone(&lib), &descs[0], 48_000, 256);
        assert!(matches!(res_start, Err(PluginError::StartProcessingFailed)));

        PLUGIN_START_RESULT.store(true, Ordering::Release);
        PLUGIN_ACTIVATE_CALLED.store(0, Ordering::Release);
        let err_zero_rate =
            ClapPluginInstance::instantiate_from_library(Arc::clone(&lib), &descs[0], 0, 256);
        assert!(matches!(
            err_zero_rate,
            Err(PluginError::ActivationFailed { rate: 0, .. })
        ));
        assert_eq!(PLUGIN_ACTIVATE_CALLED.load(Ordering::Acquire), 0);

        let err_zero_frames =
            ClapPluginInstance::instantiate_from_library(Arc::clone(&lib), &descs[0], 48_000, 0);
        assert!(matches!(
            err_zero_frames,
            Err(PluginError::ActivationFailed { max_frames: 0, .. })
        ));
        assert_eq!(PLUGIN_ACTIVATE_CALLED.load(Ordering::Acquire), 0);

        PLUGIN_LATENCY.store(128, Ordering::Release);
        LAST_GAIN_BITS.store(0.5_f32.to_bits(), Ordering::Release);
        GUI_CREATE_CALLED.store(0, Ordering::Release);
        GUI_DESTROY_CALLED.store(0, Ordering::Release);
        GUI_SET_SCALE_CALLED.store(0, Ordering::Release);
        GUI_SET_PARENT_CALLED.store(0, Ordering::Release);
        PLUGIN_FLUSH_CALLED.store(0, Ordering::Release);
        PLUGIN_PROCESS_CALLED.store(0, Ordering::Release);

        let mut inst =
            ClapPluginInstance::instantiate_from_library(Arc::clone(&lib), &descs[0], 48_000, 256)
                .expect("full clap instantiate");
        assert_eq!(PLUGIN_ACTIVATE_CALLED.load(Ordering::Acquire), 1);
        assert_eq!(inst.latency_frames(), 128);
        assert_eq!(inst.lifecycle().state(), PluginLifecycleState::Processing);
        assert_eq!(
            inst.notify_latency_changed_from_plugin(),
            LatencyNotifyOutcome::RequestRestart
        );
        assert!(inst.restart_requested());

        assert!(inst.request_param_flush(true).is_err());
        assert_eq!(
            inst.request_param_flush(false).expect("main thread flush"),
            FlushOutcome::ScheduledNextAudioBlock
        );
        assert!(inst.lifecycle().pending_flush());

        let in_l = [1.0_f32; 8];
        let in_r = [0.5_f32; 8];
        let mut out_l = [0.0_f32; 8];
        let mut out_r = [0.0_f32; 8];
        let events = [
            Event {
                sample_offset: 2,
                flags: 0,
                kind: EventKind::ParamValue {
                    param_id: 0,
                    cookie: 0,
                    note_id: -1,
                    port_index: 0,
                    channel: 0,
                    key: 0,
                    value: 0.5,
                },
            },
            Event {
                sample_offset: 2,
                flags: 0,
                kind: EventKind::NoteOn {
                    channel: 0,
                    key: 60,
                    note_id: 1,
                    velocity: 1.0,
                },
            },
        ];
        let mods = [ParamModEvent {
            sample_offset: 2,
            param_id: 0,
            cookie: 0,
            note_id: -1,
            port_index: 0,
            channel: 0,
            key: 0,
            amount: 0.25,
        }];
        inst.process(
            &[&in_l, &in_r],
            &mut [&mut out_l, &mut out_r],
            &events,
            &mods,
        )
        .expect("clap process");
        assert!(!inst.lifecycle().pending_flush());
        assert_eq!(out_l[0], 0.5);
        assert_eq!(out_r[0], 0.25);
        assert_eq!(
            [
                LAST_EVENT_ORDER[0].load(Ordering::Acquire),
                LAST_EVENT_ORDER[1].load(Ordering::Acquire),
                LAST_EVENT_ORDER[2].load(Ordering::Acquire),
            ],
            [
                u32::from(CLAP_EVENT_NOTE_ON),
                u32::from(CLAP_EVENT_PARAM_VALUE),
                u32::from(CLAP_EVENT_PARAM_MOD),
            ]
        );

        let before_sink = PLUGIN_PROCESS_CALLED.load(Ordering::Acquire);
        inst.process(&[&in_l, &in_r], &mut [], &[], &[])
            .expect("2-in 0-out sink process");
        assert_eq!(
            PLUGIN_PROCESS_CALLED.load(Ordering::Acquire),
            before_sink + 1
        );

        let short_in = [1.0_f32; 4];
        assert!(matches!(
            inst.process(&[&in_l, &short_in], &mut [], &[], &[]),
            Err(PluginError::InvalidBufferLayout(_))
        ));
        assert!(matches!(
            inst.process(&[&in_l, &[1.0_f32; 12]], &mut [&mut out_l], &[], &[]),
            Err(PluginError::InvalidBufferLayout(_))
        ));

        let saved = inst.save_opaque_state().expect("save state");
        LAST_GAIN_BITS.store(0.1_f32.to_bits(), Ordering::Release);
        inst.load_opaque_state(&saved).expect("load state");
        assert_eq!(f32::from_bits(LAST_GAIN_BITS.load(Ordering::Acquire)), 0.5);

        inst.open_editor(RawWindowHandle::MacOsNsView(0x1000), 2.0)
            .expect("mac editor");
        assert_eq!(GUI_SET_SCALE_CALLED.load(Ordering::Acquire), 0);
        assert_eq!(GUI_SET_PARENT_CALLED.load(Ordering::Acquire), 1);
        assert_eq!(GUI_CREATE_CALLED.load(Ordering::Acquire), 1);
        assert_eq!(GUI_DESTROY_CALLED.load(Ordering::Acquire), 0);

        inst.open_editor(RawWindowHandle::WindowsHwnd(0x2000), 2.0)
            .expect("reopen win editor without explicit close");
        assert_eq!(GUI_CREATE_CALLED.load(Ordering::Acquire), 2);
        assert_eq!(GUI_DESTROY_CALLED.load(Ordering::Acquire), 1);
        assert_eq!(GUI_SET_SCALE_CALLED.load(Ordering::Acquire), 1);
        assert_eq!(GUI_SET_PARENT_CALLED.load(Ordering::Acquire), 2);
        assert!(inst.on_dpi_changed(1.5).expect("dpi change"));
        assert_eq!(GUI_SET_SCALE_CALLED.load(Ordering::Acquire), 2);
        inst.close_editor();
        assert_eq!(GUI_DESTROY_CALLED.load(Ordering::Acquire), 2);

        drop(inst);
        drop(lib);
        assert_eq!(ENTRY_DEINIT_CALLED.load(Ordering::Acquire), 1);
    }

    #[test]
    fn clap_missing_plugin_init_calls_destroy() {
        static NO_INIT_DESTROY_CALLED: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "C" fn no_init_entry_init(_path: *const c_char) -> bool {
            true
        }
        unsafe extern "C" fn no_init_get_factory(factory_id: *const c_char) -> *const c_void {
            if factory_id.is_null() {
                return std::ptr::null();
            }
            // SAFETY: `factory_id` is NUL-terminated.
            let req = unsafe { CStr::from_ptr(factory_id) }.to_bytes_with_nul();
            if req == CLAP_PLUGIN_FACTORY_ID {
                (&raw const NO_INIT_FACTORY).cast::<c_void>()
            } else {
                std::ptr::null()
            }
        }
        unsafe extern "C" fn no_init_factory_create(
            _factory: *const ClapPluginFactory,
            _host: *const ClapHost,
            _plugin_id: *const c_char,
        ) -> *const ClapPlugin {
            &raw const NO_INIT_PLUGIN.0
        }
        unsafe extern "C" fn no_init_destroy(_plugin: *const ClapPlugin) {
            NO_INIT_DESTROY_CALLED.fetch_add(1, Ordering::AcqRel);
        }
        static NO_INIT_PLUGIN: SyncStatic<ClapPlugin> = SyncStatic(ClapPlugin {
            desc: &raw const TEST_DESC.0,
            plugin_data: std::ptr::null_mut(),
            init: None,
            destroy: Some(no_init_destroy),
            activate: None,
            deactivate: None,
            start_processing: None,
            stop_processing: None,
            reset: None,
            process: None,
            get_extension: None,
            on_main_thread: None,
        });
        static NO_INIT_FACTORY: ClapPluginFactory = ClapPluginFactory {
            get_plugin_count: Some(test_factory_count),
            get_plugin_descriptor: Some(test_factory_desc),
            create_plugin: Some(no_init_factory_create),
        };
        static NO_INIT_ENTRY: ClapPluginEntry = ClapPluginEntry {
            clap_version: CLAP_VERSION,
            init: Some(no_init_entry_init),
            deinit: None,
            get_factory: Some(no_init_get_factory),
        };

        let lib = Arc::new(
            ClapLibrary::from_in_memory_entry(&raw const NO_INIT_ENTRY, Path::new("noinit.clap"))
                .expect("entry init"),
        );
        let descs = lib.descriptors(Path::new("noinit.clap")).expect("descs");
        let res =
            ClapPluginInstance::instantiate_from_library(Arc::clone(&lib), &descs[0], 48_000, 128);
        assert!(matches!(
            res,
            Err(PluginError::SymbolMissing("plugin.init"))
        ));
        assert_eq!(NO_INIT_DESTROY_CALLED.load(Ordering::Acquire), 1);
    }

    fn write_c_bytes<const N: usize>(dst: &mut [c_char; N], src: &[u8]) {
        dst.fill(0);
        let count = src.len().min(N.saturating_sub(1));
        for (idx, byte) in src.iter().take(count).enumerate() {
            dst[idx] = *byte as c_char;
        }
    }

    #[test]
    fn clap_param_enumeration_mod_and_ui_callbacks_roundtrip() {
        static HOST_PTR: AtomicPtr<ClapHost> = AtomicPtr::new(std::ptr::null_mut());
        static PARAM0_VALUE_BITS: AtomicU64 = AtomicU64::new(0x4093_8800_0000_0000); // 1250.0_f64
        static PARAM1_VALUE_BITS: AtomicU64 = AtomicU64::new(0x4000_0000_0000_0000); // 2.0_f64
        static LAST_MOD_PARAM_ID: AtomicU32 = AtomicU32::new(0);
        static LAST_MOD_AMOUNT_BITS: AtomicU64 = AtomicU64::new(0);
        static FLUSH_MOD_SEEN: AtomicUsize = AtomicUsize::new(0);
        static EMIT_PROCESS_EDIT: AtomicBool = AtomicBool::new(false);

        static P_ID: &[u8] = b"com.purloom.params.test.clap\0";
        static P_NAME: &[u8] = b"ParamTestCLAP\0";

        static P_DESC: SyncStatic<ClapPluginDescriptor> = SyncStatic(ClapPluginDescriptor {
            clap_version: CLAP_VERSION,
            id: P_ID.as_ptr().cast::<c_char>(),
            name: P_NAME.as_ptr().cast::<c_char>(),
            vendor: TEST_VENDOR.as_ptr().cast::<c_char>(),
            url: std::ptr::null(),
            manual_url: std::ptr::null(),
            support_url: std::ptr::null(),
            version: TEST_VERSION.as_ptr().cast::<c_char>(),
            description: std::ptr::null(),
            features: std::ptr::null(),
        });

        unsafe extern "C" fn p_entry_init(_path: *const c_char) -> bool {
            true
        }
        unsafe extern "C" fn p_entry_deinit() {}
        unsafe extern "C" fn p_get_factory(factory_id: *const c_char) -> *const c_void {
            if factory_id.is_null() {
                return std::ptr::null();
            }
            // SAFETY: `factory_id` is NUL-terminated.
            let req = unsafe { CStr::from_ptr(factory_id) }.to_bytes_with_nul();
            if req == CLAP_PLUGIN_FACTORY_ID {
                (&raw const P_FACTORY).cast::<c_void>()
            } else {
                std::ptr::null()
            }
        }
        unsafe extern "C" fn p_factory_desc(
            _factory: *const ClapPluginFactory,
            index: u32,
        ) -> *const ClapPluginDescriptor {
            if index == 0 {
                &raw const P_DESC.0
            } else {
                std::ptr::null()
            }
        }
        unsafe extern "C" fn p_factory_create(
            _factory: *const ClapPluginFactory,
            host: *const ClapHost,
            _plugin_id: *const c_char,
        ) -> *const ClapPlugin {
            HOST_PTR.store(host.cast_mut(), Ordering::Release);
            &raw const P_PLUGIN.0
        }
        unsafe extern "C" fn p_init(_plugin: *const ClapPlugin) -> bool {
            true
        }
        unsafe extern "C" fn p_destroy(_plugin: *const ClapPlugin) {}
        unsafe extern "C" fn p_activate(
            _plugin: *const ClapPlugin,
            _rate: f64,
            _min: u32,
            _max: u32,
        ) -> bool {
            true
        }
        unsafe extern "C" fn p_deactivate(_plugin: *const ClapPlugin) {}
        unsafe extern "C" fn p_start(_plugin: *const ClapPlugin) -> bool {
            true
        }
        unsafe extern "C" fn p_stop(_plugin: *const ClapPlugin) {}

        unsafe extern "C" fn p_process(
            _plugin: *const ClapPlugin,
            process: *const ClapProcess,
        ) -> ClapProcessStatus {
            // SAFETY: `process` is provided by `ClapPluginInstance::process`.
            let proc_ref = unsafe { &*process };
            if !proc_ref.in_events.is_null() {
                // SAFETY: `in_events` points to `ClapInputEvents`.
                let list = unsafe { &*proc_ref.in_events };
                if let (Some(size_fn), Some(get_fn)) = (list.size, list.get) {
                    // SAFETY: Calling `size` and `get`.
                    let count = unsafe { size_fn(proc_ref.in_events) };
                    for idx in 0..count {
                        // SAFETY: `idx < count`.
                        let hdr = unsafe { get_fn(proc_ref.in_events, idx) };
                        if hdr.is_null() {
                            continue;
                        }
                        // SAFETY: `hdr` points to `ClapEventHeader`.
                        let h = unsafe { *hdr };
                        if h.space_id == CLAP_CORE_EVENT_SPACE_ID
                            && h.r#type == CLAP_EVENT_PARAM_MOD
                        {
                            // SAFETY: `CLAP_EVENT_PARAM_MOD` precedes `ClapEventParamMod`.
                            let pm = unsafe { *(hdr.cast::<ClapEventParamMod>()) };
                            LAST_MOD_PARAM_ID.store(pm.param_id, Ordering::Release);
                            LAST_MOD_AMOUNT_BITS.store(pm.amount.to_bits(), Ordering::Release);
                        }
                    }
                }
            }
            if EMIT_PROCESS_EDIT.swap(false, Ordering::AcqRel) && !proc_ref.out_events.is_null() {
                // SAFETY: `out_events` is valid during `process`.
                let out_list = unsafe { &*proc_ref.out_events };
                if let Some(try_push) = out_list.try_push {
                    let pv = ClapEventParamValue {
                        header: ClapEventHeader {
                            size: size_of::<ClapEventParamValue>() as u32,
                            time: 3,
                            space_id: CLAP_CORE_EVENT_SPACE_ID,
                            r#type: CLAP_EVENT_PARAM_VALUE,
                            flags: CLAP_EVENT_IS_LIVE,
                        },
                        param_id: 101,
                        cookie: 0x1111 as *mut c_void,
                        note_id: -1,
                        port_index: -1,
                        channel: -1,
                        key: -1,
                        value: 2400.0,
                    };
                    // SAFETY: `pv` starts with `ClapEventHeader`.
                    let _ = unsafe { try_push(proc_ref.out_events, &raw const pv.header) };
                }
            }
            CLAP_PROCESS_CONTINUE
        }

        unsafe extern "C" fn p_params_count(_plugin: *const ClapPlugin) -> u32 {
            2
        }

        unsafe extern "C" fn p_params_get_info(
            _plugin: *const ClapPlugin,
            param_index: u32,
            param_info: *mut ClapParamInfo,
        ) -> bool {
            if param_info.is_null() {
                return false;
            }
            let mut info = ClapParamInfo {
                id: 0,
                flags: 0,
                cookie: std::ptr::null_mut(),
                name: [0; CLAP_NAME_SIZE],
                module: [0; CLAP_PATH_SIZE],
                min_value: 0.0,
                max_value: 1.0,
                default_value: 0.0,
            };
            match param_index {
                0 => {
                    info.id = 101;
                    info.flags = CLAP_PARAM_IS_AUTOMATABLE | CLAP_PARAM_IS_MODULATABLE;
                    info.cookie = 0x1111 as *mut c_void;
                    write_c_bytes(&mut info.name, b"Filter Cutoff");
                    write_c_bytes(&mut info.module, b"Filter/Main");
                    info.min_value = 20.0;
                    info.max_value = 20_000.0;
                    info.default_value = 1250.0;
                }
                1 => {
                    info.id = 102;
                    info.flags = CLAP_PARAM_IS_STEPPED | CLAP_PARAM_IS_AUTOMATABLE;
                    info.cookie = 0x2222 as *mut c_void;
                    write_c_bytes(&mut info.name, b"Filter Poles");
                    write_c_bytes(&mut info.module, b"Filter/Slope");
                    info.min_value = 1.0;
                    info.max_value = 4.0;
                    info.default_value = 2.0;
                }
                _ => return false,
            }
            // SAFETY: Caller passed a valid writable `ClapParamInfo` pointer.
            unsafe { *param_info = info };
            true
        }

        unsafe extern "C" fn p_params_get_value(
            _plugin: *const ClapPlugin,
            param_id: u32,
            out_value: *mut f64,
        ) -> bool {
            if out_value.is_null() {
                return false;
            }
            let val = match param_id {
                101 => f64::from_bits(PARAM0_VALUE_BITS.load(Ordering::Acquire)),
                102 => f64::from_bits(PARAM1_VALUE_BITS.load(Ordering::Acquire)),
                _ => return false,
            };
            // SAFETY: `out_value` is valid writable storage.
            unsafe { *out_value = val };
            true
        }

        unsafe extern "C" fn p_params_value_to_text(
            _plugin: *const ClapPlugin,
            param_id: u32,
            value: f64,
            out_buffer: *mut c_char,
            out_buffer_capacity: u32,
        ) -> bool {
            if out_buffer.is_null() || out_buffer_capacity == 0 {
                return false;
            }
            let formatted = match param_id {
                101 => format!("{value:.0} Hz"),
                102 => format!("{value:.0}x"),
                _ => return false,
            };
            let bytes = formatted.as_bytes();
            let cap = out_buffer_capacity as usize;
            let count = bytes.len().min(cap.saturating_sub(1));
            // SAFETY: `out_buffer` has `cap` writable bytes.
            unsafe {
                let slice = std::slice::from_raw_parts_mut(out_buffer, cap);
                slice.fill(0);
                for (i, b) in bytes.iter().take(count).enumerate() {
                    slice[i] = *b as c_char;
                }
            }
            true
        }

        unsafe extern "C" fn p_params_text_to_value(
            _plugin: *const ClapPlugin,
            param_id: u32,
            param_value_text: *const c_char,
            out_value: *mut f64,
        ) -> bool {
            if param_value_text.is_null() || out_value.is_null() || param_id != 101 {
                return false;
            }
            // SAFETY: `param_value_text` is a NUL-terminated string.
            let text = unsafe { CStr::from_ptr(param_value_text) }.to_string_lossy();
            let trimmed = text.trim().trim_end_matches("Hz").trim();
            if let Ok(parsed) = trimmed.parse::<f64>() {
                // SAFETY: `out_value` is writable.
                unsafe { *out_value = parsed };
                true
            } else {
                false
            }
        }

        unsafe extern "C" fn p_params_flush(
            _plugin: *const ClapPlugin,
            in_events: *const ClapInputEvents,
            out_events: *const ClapOutputEvents,
        ) {
            if !in_events.is_null() {
                // SAFETY: `in_events` points to `ClapInputEvents`.
                let list = unsafe { &*in_events };
                if let (Some(size_fn), Some(get_fn)) = (list.size, list.get) {
                    // SAFETY: Calling `size` and `get`.
                    let count = unsafe { size_fn(in_events) };
                    for idx in 0..count {
                        // SAFETY: `idx < count`.
                        let hdr = unsafe { get_fn(in_events, idx) };
                        if !hdr.is_null() {
                            // SAFETY: `hdr` points to `ClapEventHeader`.
                            let h = unsafe { *hdr };
                            if h.space_id == CLAP_CORE_EVENT_SPACE_ID
                                && h.r#type == CLAP_EVENT_PARAM_MOD
                            {
                                FLUSH_MOD_SEEN.fetch_add(1, Ordering::AcqRel);
                            }
                        }
                    }
                }
            }
            if !out_events.is_null() {
                // SAFETY: `out_events` is provided by `flush_params`.
                let out_list = unsafe { &*out_events };
                if let Some(try_push) = out_list.try_push {
                    let begin = ClapEventParamGesture {
                        header: ClapEventHeader {
                            size: size_of::<ClapEventParamGesture>() as u32,
                            time: 0,
                            space_id: CLAP_CORE_EVENT_SPACE_ID,
                            r#type: CLAP_EVENT_PARAM_GESTURE_BEGIN,
                            flags: CLAP_EVENT_IS_LIVE,
                        },
                        param_id: 101,
                    };
                    let val = ClapEventParamValue {
                        header: ClapEventHeader {
                            size: size_of::<ClapEventParamValue>() as u32,
                            time: 0,
                            space_id: CLAP_CORE_EVENT_SPACE_ID,
                            r#type: CLAP_EVENT_PARAM_VALUE,
                            flags: CLAP_EVENT_IS_LIVE,
                        },
                        param_id: 101,
                        cookie: 0x1111 as *mut c_void,
                        note_id: -1,
                        port_index: -1,
                        channel: -1,
                        key: -1,
                        value: 3300.0,
                    };
                    let end = ClapEventParamGesture {
                        header: ClapEventHeader {
                            size: size_of::<ClapEventParamGesture>() as u32,
                            time: 0,
                            space_id: CLAP_CORE_EVENT_SPACE_ID,
                            r#type: CLAP_EVENT_PARAM_GESTURE_END,
                            flags: CLAP_EVENT_IS_LIVE,
                        },
                        param_id: 101,
                    };
                    // SAFETY: All three events start with `ClapEventHeader`.
                    unsafe {
                        let _ = try_push(out_events, &raw const begin.header);
                        let _ = try_push(out_events, &raw const val.header);
                        let _ = try_push(out_events, &raw const end.header);
                    }
                }
            }
        }

        unsafe extern "C" fn p_get_extension(
            _plugin: *const ClapPlugin,
            id: *const c_char,
        ) -> *const c_void {
            if id.is_null() {
                return std::ptr::null();
            }
            // SAFETY: `id` is NUL-terminated.
            let ext = unsafe { CStr::from_ptr(id) }.to_bytes_with_nul();
            if ext == CLAP_EXT_PARAMS {
                (&raw const P_PARAMS_EXT).cast::<c_void>()
            } else {
                std::ptr::null()
            }
        }

        static P_PARAMS_EXT: ClapPluginParams = ClapPluginParams {
            count: Some(p_params_count),
            get_info: Some(p_params_get_info),
            get_value: Some(p_params_get_value),
            value_to_text: Some(p_params_value_to_text),
            text_to_value: Some(p_params_text_to_value),
            flush: Some(p_params_flush),
        };
        static P_PLUGIN: SyncStatic<ClapPlugin> = SyncStatic(ClapPlugin {
            desc: &raw const P_DESC.0,
            plugin_data: std::ptr::null_mut(),
            init: Some(p_init),
            destroy: Some(p_destroy),
            activate: Some(p_activate),
            deactivate: Some(p_deactivate),
            start_processing: Some(p_start),
            stop_processing: Some(p_stop),
            reset: None,
            process: Some(p_process),
            get_extension: Some(p_get_extension),
            on_main_thread: None,
        });
        static P_FACTORY: ClapPluginFactory = ClapPluginFactory {
            get_plugin_count: Some(test_factory_count),
            get_plugin_descriptor: Some(p_factory_desc),
            create_plugin: Some(p_factory_create),
        };
        static P_ENTRY: ClapPluginEntry = ClapPluginEntry {
            clap_version: CLAP_VERSION,
            init: Some(p_entry_init),
            deinit: Some(p_entry_deinit),
            get_factory: Some(p_get_factory),
        };

        let lib = Arc::new(
            ClapLibrary::from_in_memory_entry(&raw const P_ENTRY, Path::new("params.clap"))
                .expect("entry init"),
        );
        let descs = lib.descriptors(Path::new("params.clap")).expect("descs");
        let mut inst =
            ClapPluginInstance::instantiate_from_library(Arc::clone(&lib), &descs[0], 48_000, 128)
                .expect("instantiate");

        // 1. Parameter enumeration (`PluginParamInfo` + full metadata flags & module).
        let basic = inst.enumerate_params();
        assert_eq!(
            basic,
            vec![
                PluginParamInfo {
                    id: 101,
                    name: "Filter Cutoff".to_owned(),
                    min: 20.0,
                    max: 20_000.0,
                    default: 1250.0,
                    is_modulatable: true,
                    cookie: 0x1111,
                },
                PluginParamInfo {
                    id: 102,
                    name: "Filter Poles".to_owned(),
                    min: 1.0,
                    max: 4.0,
                    default: 2.0,
                    is_modulatable: false,
                    cookie: 0x2222,
                },
            ]
        );

        let detailed = inst.enumerate_param_details();
        assert_eq!(detailed[0].module, "Filter/Main");
        assert!(!detailed[0].is_stepped);
        assert!(detailed[0].is_automatable);
        assert!(detailed[0].is_modulatable);
        assert_eq!(detailed[1].module, "Filter/Slope");
        assert!(detailed[1].is_stepped);
        assert!(detailed[1].is_automatable);
        assert!(!detailed[1].is_modulatable);
        assert_eq!(inst.get_param_value(101), Some(1250.0));
        assert_eq!(
            inst.format_param_value(101, 1250.0),
            Some("1250 Hz".to_owned())
        );
        assert_eq!(inst.parse_param_value(101, "2400 Hz"), Some(2400.0));

        // 2. `CLAP_EVENT_PARAM_MOD` + UI `out_events` edit capture in `process()`.
        EMIT_PROCESS_EDIT.store(true, Ordering::Release);
        let mod_ev = [ParamModEvent {
            sample_offset: 1,
            param_id: 101,
            cookie: 0x1111,
            note_id: -1,
            port_index: 0,
            channel: 0,
            key: 0,
            amount: 450.0,
        }];
        let in_l = [0.0_f32; 8];
        let mut out_l = [0.0_f32; 8];
        inst.process(&[&in_l], &mut [&mut out_l], &[], &mod_ev)
            .expect("process with mod");
        assert_eq!(LAST_MOD_PARAM_ID.load(Ordering::Acquire), 101);
        assert_eq!(
            f64::from_bits(LAST_MOD_AMOUNT_BITS.load(Ordering::Acquire)),
            450.0
        );
        assert_eq!(
            inst.drain_ui_param_events(),
            vec![ClapUiParamEvent::ParamValue {
                sample_offset: 3,
                flags: CLAP_EVENT_IS_LIVE,
                param_id: 101,
                cookie: 0x1111,
                note_id: -1,
                port_index: -1,
                channel: -1,
                key: -1,
                value: 2400.0,
            }]
        );

        // 3. Plugin-to-host `ClapHostParams` callbacks (`request_flush`, `rescan`, `clear`) & `mark_dirty`.
        let host = HOST_PTR.load(Ordering::Acquire);
        assert!(!host.is_null());
        // SAFETY: `host` points to `ClapHostStateInner::host` while `inst` is alive.
        unsafe {
            let get_ext = (*host).get_extension.expect("host get_extension");
            let host_params =
                get_ext(host, CLAP_EXT_PARAMS.as_ptr().cast::<c_char>()).cast::<ClapHostParams>();
            let host_state =
                get_ext(host, CLAP_EXT_STATE.as_ptr().cast::<c_char>()).cast::<ClapHostState>();
            assert!(!host_params.is_null());
            assert!(!host_state.is_null());
            ((*host_params).rescan.expect("rescan"))(
                host,
                CLAP_PARAM_RESCAN_VALUES | CLAP_PARAM_RESCAN_INFO,
            );
            ((*host_params).clear.expect("clear"))(host, 102, CLAP_PARAM_CLEAR_AUTOMATION);
            ((*host_params).request_flush.expect("request_flush"))(host);
            ((*host_state).mark_dirty.expect("mark_dirty"))(host);
        }
        assert_eq!(
            inst.take_param_rescan_flags(),
            CLAP_PARAM_RESCAN_VALUES | CLAP_PARAM_RESCAN_INFO
        );
        assert_eq!(
            inst.drain_param_clears(),
            vec![(102, CLAP_PARAM_CLEAR_AUTOMATION)]
        );
        assert!(inst.take_state_dirty());
        assert!(inst.flush_requested());

        // Transition to Activated so `service_requested_param_flush` runs `params.flush()` immediately.
        inst.stop_processing().expect("stop_processing");
        assert_eq!(
            inst.service_requested_param_flush(false, &[], &mod_ev)
                .expect("service flush"),
            Some(FlushOutcome::ExecuteImmediate)
        );
        assert!(!inst.flush_requested());
        assert_eq!(FLUSH_MOD_SEEN.load(Ordering::Acquire), 1);
        assert_eq!(
            inst.drain_ui_param_events(),
            vec![
                ClapUiParamEvent::BeginGesture {
                    sample_offset: 0,
                    param_id: 101,
                    flags: CLAP_EVENT_IS_LIVE,
                },
                ClapUiParamEvent::ParamValue {
                    sample_offset: 0,
                    flags: CLAP_EVENT_IS_LIVE,
                    param_id: 101,
                    cookie: 0x1111,
                    note_id: -1,
                    port_index: -1,
                    channel: -1,
                    key: -1,
                    value: 3300.0,
                },
                ClapUiParamEvent::EndGesture {
                    sample_offset: 0,
                    param_id: 101,
                    flags: CLAP_EVENT_IS_LIVE,
                },
            ]
        );
        inst.start_processing().expect("start_processing");
    }
}
