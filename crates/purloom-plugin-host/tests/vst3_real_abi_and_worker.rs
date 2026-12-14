use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use purloom_plugin_host::vst3::abi::{
    tuid_from_hex, tuid_from_u32s_unix, tuid_from_u32s_windows, tuid_to_hex, IID_FUNKNOWN,
    IID_ICOMPONENT,
};
use purloom_plugin_host::{
    default_vst3_search_paths, default_vst3_search_paths_for_target, discover_vst3_candidates,
    fingerprint_vst3_candidate, plugin_format_status, resolve_vst3_binary_path,
    BypassOnFaultPolicy, Event, EventKind, OutOfProcessWorkerProbe, ParamModEvent, PluginFormat,
    PluginFormatStatus, PluginHostBackend, PluginInstance, PluginScanCache, PluginScanner,
    PluginStatus, PluginWorkerSupervisor, ScannerConfig, SupervisorConfig, Vst3HostBackend,
    Vst3Library, Vst3StateEnvelope, WorkerGeneration, WorkerPluginSpec, WorkerSupervisorBackend,
};

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("purloom-vst3-abi-{label}-{pid}-{seq}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp test dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn worker_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_purloom-plugin-worker"))
}

const TEST_SYNTH_PLUGIN_SRC: &str = r#"
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

type TBool = u8;
type TResult = i32;
type Tuid = [u8; 16];
type ParamId = u32;
type ParamValue = f64;

const K_NO_INTERFACE: TResult = -1;
const K_RESULT_OK: TResult = 0;
const K_RESULT_FALSE: TResult = 1;
const K_INVALID_ARGUMENT: TResult = 2;
const K_NOT_IMPLEMENTED: TResult = 3;

const K_AUDIO: i32 = 0;
const K_EVENT: i32 = 1;
const K_INPUT: i32 = 0;
const K_OUTPUT: i32 = 1;
const K_MAIN: i32 = 0;
const K_SAMPLE_32: i32 = 0;
const K_NOTE_ON_EVENT: u16 = 0;
const K_NOTE_OFF_EVENT: u16 = 1;
const K_IB_SEEK_SET: i32 = 0;

const fn tuid_unix(l1: u32, l2: u32, l3: u32, l4: u32) -> Tuid {
    [
        (l1 >> 24) as u8, (l1 >> 16) as u8, (l1 >> 8) as u8, l1 as u8,
        (l2 >> 24) as u8, (l2 >> 16) as u8, (l2 >> 8) as u8, l2 as u8,
        (l3 >> 24) as u8, (l3 >> 16) as u8, (l3 >> 8) as u8, l3 as u8,
        (l4 >> 24) as u8, (l4 >> 16) as u8, (l4 >> 8) as u8, l4 as u8,
    ]
}

const IID_FUNKNOWN: Tuid = tuid_unix(0x00000000, 0x00000000, 0xC0000000, 0x00000046);
const IID_IPLUGIN_BASE: Tuid = tuid_unix(0x22888DDB, 0x156E45AE, 0x8358B348, 0x08190625);
const IID_IPLUGIN_FACTORY: Tuid = tuid_unix(0x7A4D811C, 0x52114A1F, 0xAED9D2EE, 0x0B43BF9F);
const IID_IPLUGIN_FACTORY2: Tuid = tuid_unix(0x0007B650, 0xF24B4C0B, 0xA464EDB9, 0xF00B2ABB);
const IID_IPLUGIN_FACTORY3: Tuid = tuid_unix(0x4555A2AB, 0xC1234E57, 0x9B122910, 0x36878931);
const IID_ICOMPONENT: Tuid = tuid_unix(0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802);
const IID_IAUDIO_PROCESSOR: Tuid = tuid_unix(0x42043F99, 0xB7DA453C, 0xA569E79D, 0x9AAEC33D);
const IID_IEDIT_CONTROLLER: Tuid = tuid_unix(0xDCD7BBE3, 0x7742448D, 0xA874AACC, 0x979C759E);
const IID_ICONNECTION_POINT: Tuid = tuid_unix(0x70A4156F, 0x6E6E4026, 0x989148BF, 0xAA60D8D1);

const COMP_CID: Tuid = tuid_unix(0x5055524C, 0x53594E54, 0x48434F4D, 0x50303031);
const CTRL_CID: Tuid = tuid_unix(0x5055524C, 0x53594E54, 0x48435452, 0x4C303031);

static MODULE_ACTIVE: AtomicBool = AtomicBool::new(false);

fn fault(kind: &str) -> bool {
    std::fs::read_to_string(concat!(file!(), ".fault")).ok().as_deref() == Some(kind)
}

fn trace(action: &str) {
    use std::io::Write;
    if let Ok(mut log) = std::fs::OpenOptions::new().append(true).open(concat!(file!(), ".trace")) {
        let _ = write!(log, "{action} ");
    }
}

fn write_ascii<const N: usize>(dst: &mut [c_char; N], src: &str) {
    dst.fill(0);
    let bytes = src.as_bytes();
    let len = bytes.len().min(N.saturating_sub(1));
    for i in 0..len {
        dst[i] = bytes[i] as c_char;
    }
}

fn write_utf16<const N: usize>(dst: &mut [u16; N], src: &str) {
    dst.fill(0);
    for (i, unit) in src.encode_utf16().take(N.saturating_sub(1)).enumerate() {
        dst[i] = unit;
    }
}

#[repr(C)]
struct FUnknownVtbl {
    query_interface: unsafe extern "C" fn(*mut c_void, *const Tuid, *mut *mut c_void) -> TResult,
    add_ref: unsafe extern "C" fn(*mut c_void) -> u32,
    release: unsafe extern "C" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct IPluginBaseVtbl {
    base: FUnknownVtbl,
    initialize: unsafe extern "C" fn(*mut c_void, *mut c_void) -> TResult,
    terminate: unsafe extern "C" fn(*mut c_void) -> TResult,
}

#[repr(C)]
struct PFactoryInfo {
    vendor: [c_char; 64],
    url: [c_char; 256],
    email: [c_char; 128],
    flags: i32,
}

#[repr(C)]
struct PClassInfo {
    cid: Tuid,
    cardinality: i32,
    category: [c_char; 32],
    name: [c_char; 64],
}

#[repr(C)]
struct PClassInfo2 {
    cid: Tuid,
    cardinality: i32,
    category: [c_char; 32],
    name: [c_char; 64],
    class_flags: u32,
    sub_categories: [c_char; 128],
    vendor: [c_char; 64],
    version: [c_char; 64],
    sdk_version: [c_char; 64],
}

#[repr(C)]
struct PClassInfoW {
    cid: Tuid,
    cardinality: i32,
    category: [c_char; 32],
    name: [u16; 64],
    class_flags: u32,
    sub_categories: [c_char; 128],
    vendor: [u16; 64],
    version: [u16; 64],
    sdk_version: [u16; 64],
}

#[repr(C)]
struct IPluginFactory3Vtbl {
    base: FUnknownVtbl,
    get_factory_info: unsafe extern "C" fn(*mut c_void, *mut PFactoryInfo) -> TResult,
    count_classes: unsafe extern "C" fn(*mut c_void) -> i32,
    get_class_info: unsafe extern "C" fn(*mut c_void, i32, *mut PClassInfo) -> TResult,
    create_instance: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *mut *mut c_void) -> TResult,
    get_class_info2: unsafe extern "C" fn(*mut c_void, i32, *mut PClassInfo2) -> TResult,
    get_class_info_unicode: unsafe extern "C" fn(*mut c_void, i32, *mut PClassInfoW) -> TResult,
    set_host_context: unsafe extern "C" fn(*mut c_void, *mut c_void) -> TResult,
}

#[repr(C)]
struct IBStreamVtbl {
    base: FUnknownVtbl,
    read: unsafe extern "C" fn(*mut c_void, *mut c_void, i32, *mut i32) -> TResult,
    write: unsafe extern "C" fn(*mut c_void, *const c_void, i32, *mut i32) -> TResult,
    seek: unsafe extern "C" fn(*mut c_void, i64, i32, *mut i64) -> TResult,
    tell: unsafe extern "C" fn(*mut c_void, *mut i64) -> TResult,
}

#[repr(C)]
struct IBStream {
    vtbl: *const IBStreamVtbl,
}

#[repr(C)]
struct IComponentHandlerVtbl {
    base: FUnknownVtbl,
    begin_edit: unsafe extern "C" fn(*mut c_void, ParamId) -> TResult,
    perform_edit: unsafe extern "C" fn(*mut c_void, ParamId, ParamValue) -> TResult,
    end_edit: unsafe extern "C" fn(*mut c_void, ParamId) -> TResult,
    restart_component: unsafe extern "C" fn(*mut c_void, i32) -> TResult,
}

#[repr(C)]
struct IComponentHandler {
    vtbl: *const IComponentHandlerVtbl,
}

#[repr(C)]
struct IParamValueQueueVtbl {
    base: FUnknownVtbl,
    get_parameter_id: unsafe extern "C" fn(*mut c_void) -> ParamId,
    get_point_count: unsafe extern "C" fn(*mut c_void) -> i32,
    get_point: unsafe extern "C" fn(*mut c_void, i32, *mut i32, *mut ParamValue) -> TResult,
    add_point: unsafe extern "C" fn(*mut c_void, i32, ParamValue, *mut i32) -> TResult,
}

#[repr(C)]
struct IParamValueQueue {
    vtbl: *const IParamValueQueueVtbl,
}

#[repr(C)]
struct IParameterChangesVtbl {
    base: FUnknownVtbl,
    get_parameter_count: unsafe extern "C" fn(*mut c_void) -> i32,
    get_parameter_data: unsafe extern "C" fn(*mut c_void, i32) -> *mut c_void,
    add_parameter_data: unsafe extern "C" fn(*mut c_void, *const ParamId, *mut i32) -> *mut c_void,
}

#[repr(C)]
struct IParameterChanges {
    vtbl: *const IParameterChangesVtbl,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NoteOnEvent {
    channel: i16,
    pitch: i16,
    tuning: f32,
    velocity: f32,
    length: i32,
    note_id: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NoteOffEvent {
    channel: i16,
    pitch: i16,
    velocity: f32,
    note_id: i32,
    tuning: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
union EventData {
    note_on: NoteOnEvent,
    note_off: NoteOffEvent,
    #[cfg(target_pointer_width = "64")]
    storage: [u64; 3],
    #[cfg(target_pointer_width = "32")]
    expression_value: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VstEvent {
    bus_index: i32,
    sample_offset: i32,
    ppq_position: f64,
    flags: u16,
    r#type: u16,
    data: EventData,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::offset_of!(VstEvent, data) == 24);
    assert!(std::mem::size_of::<VstEvent>() == 48);
};

#[repr(C)]
struct IEventListVtbl {
    base: FUnknownVtbl,
    get_event_count: unsafe extern "C" fn(*mut c_void) -> i32,
    get_event: unsafe extern "C" fn(*mut c_void, i32, *mut VstEvent) -> TResult,
    add_event: unsafe extern "C" fn(*mut c_void, *mut VstEvent) -> TResult,
}

#[repr(C)]
struct IEventList {
    vtbl: *const IEventListVtbl,
}

#[repr(C)]
struct RoutingInfo {
    media_type: i32,
    bus_index: i32,
    channel: i32,
}

#[repr(C)]
struct BusInfo {
    media_type: i32,
    direction: i32,
    channel_count: i32,
    name: [u16; 128],
    bus_type: i32,
    flags: u32,
}

#[repr(C)]
struct IComponentVtbl {
    base: IPluginBaseVtbl,
    get_controller_class_id: unsafe extern "C" fn(*mut c_void, *mut Tuid) -> TResult,
    set_io_mode: unsafe extern "C" fn(*mut c_void, i32) -> TResult,
    get_bus_count: unsafe extern "C" fn(*mut c_void, i32, i32) -> i32,
    get_bus_info: unsafe extern "C" fn(*mut c_void, i32, i32, i32, *mut BusInfo) -> TResult,
    get_routing_info: unsafe extern "C" fn(*mut c_void, *mut RoutingInfo, *mut RoutingInfo) -> TResult,
    activate_bus: unsafe extern "C" fn(*mut c_void, i32, i32, i32, TBool) -> TResult,
    set_active: unsafe extern "C" fn(*mut c_void, TBool) -> TResult,
    set_state: unsafe extern "C" fn(*mut c_void, *mut c_void) -> TResult,
    get_state: unsafe extern "C" fn(*mut c_void, *mut c_void) -> TResult,
}

#[repr(C)]
struct ProcessSetup {
    process_mode: i32,
    symbolic_sample_size: i32,
    max_samples_per_block: i32,
    sample_rate: f64,
}

#[repr(C)]
union AudioBusBuffersData {
    channel_buffers32: *mut *mut f32,
    channel_buffers64: *mut *mut f64,
}

#[repr(C)]
struct AudioBusBuffers {
    num_channels: i32,
    silence_flags: u64,
    data: AudioBusBuffersData,
}

#[repr(C)]
struct ProcessData {
    process_mode: i32,
    symbolic_sample_size: i32,
    num_samples: i32,
    num_inputs: i32,
    num_outputs: i32,
    inputs: *mut AudioBusBuffers,
    outputs: *mut AudioBusBuffers,
    input_parameter_changes: *mut c_void,
    output_parameter_changes: *mut c_void,
    input_events: *mut c_void,
    output_events: *mut c_void,
    process_context: *mut c_void,
}

#[repr(C)]
struct IAudioProcessorVtbl {
    base: FUnknownVtbl,
    set_bus_arrangements: unsafe extern "C" fn(*mut c_void, *mut u64, i32, *mut u64, i32) -> TResult,
    get_bus_arrangement: unsafe extern "C" fn(*mut c_void, i32, i32, *mut u64) -> TResult,
    can_process_sample_size: unsafe extern "C" fn(*mut c_void, i32) -> TResult,
    get_latency_samples: unsafe extern "C" fn(*mut c_void) -> u32,
    setup_processing: unsafe extern "C" fn(*mut c_void, *mut ProcessSetup) -> TResult,
    set_processing: unsafe extern "C" fn(*mut c_void, TBool) -> TResult,
    process: unsafe extern "C" fn(*mut c_void, *mut ProcessData) -> TResult,
    get_tail_samples: unsafe extern "C" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct ParameterInfo {
    id: ParamId,
    title: [u16; 128],
    short_title: [u16; 128],
    units: [u16; 128],
    step_count: i32,
    default_normalized_value: ParamValue,
    unit_id: i32,
    flags: i32,
}

#[repr(C)]
struct IEditControllerVtbl {
    base: IPluginBaseVtbl,
    set_component_state: unsafe extern "C" fn(*mut c_void, *mut c_void) -> TResult,
    set_state: unsafe extern "C" fn(*mut c_void, *mut c_void) -> TResult,
    get_state: unsafe extern "C" fn(*mut c_void, *mut c_void) -> TResult,
    get_parameter_count: unsafe extern "C" fn(*mut c_void) -> i32,
    get_parameter_info: unsafe extern "C" fn(*mut c_void, i32, *mut ParameterInfo) -> TResult,
    get_param_string_by_value: unsafe extern "C" fn(*mut c_void, ParamId, ParamValue, *mut [u16; 128]) -> TResult,
    get_param_value_by_string: unsafe extern "C" fn(*mut c_void, ParamId, *const u16, *mut ParamValue) -> TResult,
    normalized_param_to_plain: unsafe extern "C" fn(*mut c_void, ParamId, ParamValue) -> ParamValue,
    plain_param_to_normalized: unsafe extern "C" fn(*mut c_void, ParamId, ParamValue) -> ParamValue,
    get_param_normalized: unsafe extern "C" fn(*mut c_void, ParamId) -> ParamValue,
    set_param_normalized: unsafe extern "C" fn(*mut c_void, ParamId, ParamValue) -> TResult,
    set_component_handler: unsafe extern "C" fn(*mut c_void, *mut c_void) -> TResult,
    create_view: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
}

#[repr(C)]
struct IConnectionPointVtbl {
    base: FUnknownVtbl,
    connect: unsafe extern "C" fn(*mut c_void, *mut c_void) -> TResult,
    disconnect: unsafe extern "C" fn(*mut c_void, *mut c_void) -> TResult,
    notify: unsafe extern "C" fn(*mut c_void, *mut c_void) -> TResult,
}

// =========================================================================
// Split Component Object (IComponent + IAudioProcessor + IConnectionPoint)
// =========================================================================

#[repr(C)]
struct SynthComponent {
    comp_vtbl: *const IComponentVtbl,
    proc_vtbl: *const IAudioProcessorVtbl,
    conn_vtbl: *const IConnectionPointVtbl,
    ref_count: AtomicU32,
    gain: f32,
    note_active: bool,
    voices: Vec<NoteOnEvent>,
    instrument: bool,
    connected: bool,
    active: bool,
    processing: bool,
}

impl SynthComponent {
    fn new_boxed() -> *mut Self {
        Box::into_raw(Box::new(Self {
            comp_vtbl: &COMP_VTBL,
            proc_vtbl: &PROC_VTBL,
            conn_vtbl: &COMP_CONN_VTBL,
            ref_count: AtomicU32::new(1),
            gain: 0.5,
            note_active: false,
            voices: Vec::new(),
            instrument: fault("instrument"),
            connected: false,
            active: false,
            processing: false,
        }))
    }

    unsafe fn from_proc(this: *mut c_void) -> *mut Self {
        let offset = std::mem::offset_of!(Self, proc_vtbl);
        (this as *mut u8).sub(offset) as *mut Self
    }

    unsafe fn from_conn(this: *mut c_void) -> *mut Self {
        let offset = std::mem::offset_of!(Self, conn_vtbl);
        (this as *mut u8).sub(offset) as *mut Self
    }
}

unsafe fn comp_qi_inner(self_ptr: *mut SynthComponent, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    if iid.is_null() || obj.is_null() {
        return K_INVALID_ARGUMENT;
    }
    let want = *iid;
    if want == IID_FUNKNOWN || want == IID_IPLUGIN_BASE || want == IID_ICOMPONENT {
        (*self_ptr).ref_count.fetch_add(1, Ordering::Relaxed);
        *obj = self_ptr.cast();
        K_RESULT_OK
    } else if want == IID_IAUDIO_PROCESSOR {
        (*self_ptr).ref_count.fetch_add(1, Ordering::Relaxed);
        *obj = std::ptr::addr_of_mut!((*self_ptr).proc_vtbl).cast();
        K_RESULT_OK
    } else if want == IID_ICONNECTION_POINT && !fault("no-points") {
        (*self_ptr).ref_count.fetch_add(1, Ordering::Relaxed);
        *obj = std::ptr::addr_of_mut!((*self_ptr).conn_vtbl).cast();
        K_RESULT_OK
    } else {
        *obj = std::ptr::null_mut();
        K_NO_INTERFACE
    }
}

unsafe fn comp_add_ref_inner(self_ptr: *mut SynthComponent) -> u32 {
    (*self_ptr).ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe fn comp_release_inner(self_ptr: *mut SynthComponent) -> u32 {
    let prev = (*self_ptr).ref_count.fetch_sub(1, Ordering::AcqRel);
    if prev == 1 {
        drop(Box::from_raw(self_ptr));
        0
    } else {
        prev - 1
    }
}

unsafe extern "C" fn comp_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    comp_qi_inner(this.cast(), iid, obj)
}
unsafe extern "C" fn comp_add_ref(this: *mut c_void) -> u32 {
    comp_add_ref_inner(this.cast())
}
unsafe extern "C" fn comp_release(this: *mut c_void) -> u32 {
    comp_release_inner(this.cast())
}
unsafe extern "C" fn comp_init(_this: *mut c_void, _ctx: *mut c_void) -> TResult {
    K_RESULT_OK
}
unsafe extern "C" fn comp_term(_this: *mut c_void) -> TResult {
    trace("component");
    K_RESULT_OK
}
unsafe extern "C" fn comp_get_ctrl_cid(_this: *mut c_void, cid: *mut Tuid) -> TResult {
    if fault("no-controller") { return K_RESULT_FALSE; }
    if cid.is_null() {
        return K_INVALID_ARGUMENT;
    }
    *cid = CTRL_CID;
    K_RESULT_OK
}
unsafe extern "C" fn comp_set_io_mode(_this: *mut c_void, _mode: i32) -> TResult {
    K_RESULT_OK
}
unsafe extern "C" fn comp_get_bus_count(_this: *mut c_void, media_type: i32, dir: i32) -> i32 {
    if media_type == K_AUDIO && dir == K_OUTPUT && fault("extra-output") { return 2; }
    if media_type == K_AUDIO && dir == K_OUTPUT && fault("zero-output") { return 0; }
    if media_type == K_AUDIO && dir == K_INPUT && fault("instrument") { return 0; }
    match (media_type, dir) {
        (K_AUDIO, K_INPUT) | (K_AUDIO, K_OUTPUT) | (K_EVENT, K_INPUT) => 1,
        _ => 0,
    }
}
unsafe extern "C" fn comp_get_bus_info(
    _this: *mut c_void,
    media_type: i32,
    dir: i32,
    index: i32,
    bus: *mut BusInfo,
) -> TResult {
    if bus.is_null() || index != 0 {
        return K_INVALID_ARGUMENT;
    }
    (*bus).media_type = media_type;
    (*bus).direction = dir;
    (*bus).channel_count = if media_type == K_EVENT { 16 } else if fault("bad-channel-count") { 1 } else { 2 };
    write_utf16(&mut (*bus).name, "Main");
    (*bus).bus_type = K_MAIN;
    (*bus).flags = 1;
    K_RESULT_OK
}
unsafe extern "C" fn comp_get_routing(_this: *mut c_void, _i: *mut RoutingInfo, _o: *mut RoutingInfo) -> TResult {
    K_NOT_IMPLEMENTED
}
unsafe extern "C" fn comp_activate_bus(_this: *mut c_void, media: i32, dir: i32, _i: i32, state: TBool) -> TResult {
    if state == 0 {
        trace(if media == K_EVENT { "bus-events" } else if dir == K_INPUT { "bus-in" } else { "bus-out" });
    } else if (dir == K_OUTPUT && fault("reject-audio")) || (media == K_EVENT && fault("reject-events")) {
        return K_RESULT_FALSE;
    }
    K_RESULT_OK
}
unsafe extern "C" fn comp_set_active(this: *mut c_void, state: TBool) -> TResult {
    trace("active");
    (*this.cast::<SynthComponent>()).active = state != 0;
    K_RESULT_OK
}
unsafe extern "C" fn comp_get_state(this: *mut c_void, stream_ptr: *mut c_void) -> TResult {
    if fault("get-component-state") { return K_NOT_IMPLEMENTED; }
    if stream_ptr.is_null() {
        return K_INVALID_ARGUMENT;
    }
    let comp = &*this.cast::<SynthComponent>();
    let stream = stream_ptr.cast::<IBStream>();
    let mut payload = [0u8; 9];
    payload[0..4].copy_from_slice(b"TSYN");
    payload[4..8].copy_from_slice(&comp.gain.to_le_bytes());
    payload[8] = u8::from(comp.note_active);
    let mut written = 0i32;
    ((*(*stream).vtbl).write)(stream_ptr, payload.as_ptr().cast(), payload.len() as i32, &mut written)
}
unsafe extern "C" fn comp_set_state(this: *mut c_void, stream_ptr: *mut c_void) -> TResult {
    if fault("set-component-state") { return K_NOT_IMPLEMENTED; }
    if stream_ptr.is_null() {
        return K_INVALID_ARGUMENT;
    }
    let comp = &mut *this.cast::<SynthComponent>();
    let stream = stream_ptr.cast::<IBStream>();
    let mut payload = [0u8; 9];
    let mut read = 0i32;
    let res = ((*(*stream).vtbl).read)(stream_ptr, payload.as_mut_ptr().cast(), 9, &mut read);
    if res != K_RESULT_OK || read != 9 || &payload[0..4] != b"TSYN" {
        return K_RESULT_FALSE;
    }
    comp.gain = f32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]);
    comp.note_active = payload[8] != 0;
    comp.voices.clear();
    K_RESULT_OK
}

unsafe extern "C" fn proc_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    comp_qi_inner(SynthComponent::from_proc(this), iid, obj)
}
unsafe extern "C" fn proc_add_ref(this: *mut c_void) -> u32 {
    comp_add_ref_inner(SynthComponent::from_proc(this))
}
unsafe extern "C" fn proc_release(this: *mut c_void) -> u32 {
    comp_release_inner(SynthComponent::from_proc(this))
}
unsafe extern "C" fn proc_set_bus_arr(_this: *mut c_void, _i: *mut u64, _ni: i32, _o: *mut u64, _no: i32) -> TResult {
    if fault("reject-stereo") { return K_RESULT_FALSE; }
    if fault("instrument") && (!_i.is_null() || _ni != 0) { return K_INVALID_ARGUMENT; }
    K_RESULT_OK
}
unsafe extern "C" fn proc_get_bus_arr(_this: *mut c_void, _d: i32, _i: i32, arr: *mut u64) -> TResult {
    if !arr.is_null() {
        *arr = if fault("mono") { 1 << 19 } else { 0x3 };
    }
    K_RESULT_OK
}
unsafe extern "C" fn proc_can_sample_size(_this: *mut c_void, size: i32) -> TResult {
    if size == K_SAMPLE_32 { K_RESULT_OK } else { K_RESULT_FALSE }
}
unsafe extern "C" fn proc_get_latency(_this: *mut c_void) -> u32 {
    48
}
unsafe extern "C" fn proc_setup(_this: *mut c_void, _setup: *mut ProcessSetup) -> TResult {
    K_RESULT_OK
}
unsafe extern "C" fn proc_set_processing(this: *mut c_void, state: TBool) -> TResult {
    trace("processing");
    (*SynthComponent::from_proc(this)).processing = state != 0;
    K_RESULT_OK
}
unsafe extern "C" fn proc_process(this: *mut c_void, data_ptr: *mut ProcessData) -> TResult {
    if data_ptr.is_null() {
        return K_INVALID_ARGUMENT;
    }
    let comp = &mut *SynthComponent::from_proc(this);
    let data = &*data_ptr;
    if comp.instrument && (data.num_inputs != 0 || !data.inputs.is_null()) {
        return K_INVALID_ARGUMENT;
    }

    if !data.input_parameter_changes.is_null() {
        let changes = data.input_parameter_changes.cast::<IParameterChanges>();
        let count = ((*(*changes).vtbl).get_parameter_count)(data.input_parameter_changes);
        for idx in 0..count {
            let q_ptr = ((*(*changes).vtbl).get_parameter_data)(data.input_parameter_changes, idx);
            if q_ptr.is_null() {
                continue;
            }
            let q = q_ptr.cast::<IParamValueQueue>();
            if ((*(*q).vtbl).get_parameter_id)(q_ptr) == 0 {
                let pt_count = ((*(*q).vtbl).get_point_count)(q_ptr);
                if pt_count > 0 {
                    let mut offset = 0i32;
                    let mut val = 0.0f64;
                    if ((*(*q).vtbl).get_point)(q_ptr, pt_count - 1, &mut offset, &mut val) == K_RESULT_OK {
                        comp.gain = val as f32;
                    }
                }
            }
        }
    }

    let mut notes = Vec::new();
    if !data.input_events.is_null() {
        let evs = data.input_events.cast::<IEventList>();
        let count = ((*(*evs).vtbl).get_event_count)(data.input_events);
        for idx in 0..count {
            let mut ev = std::mem::zeroed::<VstEvent>();
            if ((*(*evs).vtbl).get_event)(data.input_events, idx, &mut ev) == K_RESULT_OK {
                notes.push(ev);
            }
        }
    }

    if data.num_outputs > 0 && !data.outputs.is_null() {
        let out_bus = &*data.outputs;
        let frames = data.num_samples.max(0) as usize;
        if out_bus.num_channels >= 2 && !out_bus.data.channel_buffers32.is_null() {
            let out_l = *out_bus.data.channel_buffers32.add(0);
            let out_r = *out_bus.data.channel_buffers32.add(1);
            let (in_l, in_r) = if data.num_inputs > 0 && !data.inputs.is_null() {
                let in_bus = &*data.inputs;
                if in_bus.num_channels >= 2 && !in_bus.data.channel_buffers32.is_null() {
                    (*in_bus.data.channel_buffers32.add(0), *in_bus.data.channel_buffers32.add(1))
                } else {
                    (std::ptr::null_mut(), std::ptr::null_mut())
                }
            } else {
                (std::ptr::null_mut(), std::ptr::null_mut())
            };

            let mut notes = notes.into_iter().peekable();
            for i in 0..frames {
                while let Some(ev) = notes.next_if(|ev| ev.sample_offset == i as i32) {
                    if ev.r#type == K_NOTE_ON_EVENT {
                        comp.voices.push(ev.data.note_on);
                    } else if ev.r#type == K_NOTE_OFF_EVENT {
                        let off = ev.data.note_off;
                        let Some(idx) = comp.voices.iter().position(|on| {
                            (on.channel, on.pitch, on.note_id) == (off.channel, off.pitch, off.note_id)
                        }) else { return K_INVALID_ARGUMENT; };
                        comp.voices.remove(idx);
                    }
                    comp.note_active = !comp.voices.is_empty();
                }
                let voice = comp.gain * comp.voices.iter().map(|on| on.velocity).sum::<f32>();
                let il = if in_l.is_null() { 0.0 } else { *in_l.add(i) };
                let ir = if in_r.is_null() { 0.0 } else { *in_r.add(i) };
                *out_l.add(i) = il * comp.gain + voice;
                *out_r.add(i) = ir * comp.gain - voice;
            }
        }
    }
    K_RESULT_OK
}
unsafe extern "C" fn proc_get_tail(_this: *mut c_void) -> u32 {
    0
}

unsafe extern "C" fn comp_conn_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    comp_qi_inner(SynthComponent::from_conn(this), iid, obj)
}
unsafe extern "C" fn comp_conn_add_ref(this: *mut c_void) -> u32 {
    comp_add_ref_inner(SynthComponent::from_conn(this))
}
unsafe extern "C" fn comp_conn_release(this: *mut c_void) -> u32 {
    comp_release_inner(SynthComponent::from_conn(this))
}
unsafe extern "C" fn comp_conn_connect(this: *mut c_void, other: *mut c_void) -> TResult {
    if fault("connect-component") { return K_RESULT_FALSE; }
    if other.is_null() { return K_INVALID_ARGUMENT; }
    (*SynthComponent::from_conn(this)).connected = true;
    K_RESULT_OK
}
unsafe extern "C" fn comp_conn_disconnect(this: *mut c_void, _other: *mut c_void) -> TResult {
    trace("disconnect-component");
    (*SynthComponent::from_conn(this)).connected = false;
    K_RESULT_OK
}
unsafe extern "C" fn comp_conn_notify(_this: *mut c_void, _msg: *mut c_void) -> TResult {
    K_RESULT_OK
}

static COMP_VTBL: IComponentVtbl = IComponentVtbl {
    base: IPluginBaseVtbl {
        base: FUnknownVtbl {
            query_interface: comp_qi,
            add_ref: comp_add_ref,
            release: comp_release,
        },
        initialize: comp_init,
        terminate: comp_term,
    },
    get_controller_class_id: comp_get_ctrl_cid,
    set_io_mode: comp_set_io_mode,
    get_bus_count: comp_get_bus_count,
    get_bus_info: comp_get_bus_info,
    get_routing_info: comp_get_routing,
    activate_bus: comp_activate_bus,
    set_active: comp_set_active,
    set_state: comp_set_state,
    get_state: comp_get_state,
};

static PROC_VTBL: IAudioProcessorVtbl = IAudioProcessorVtbl {
    base: FUnknownVtbl {
        query_interface: proc_qi,
        add_ref: proc_add_ref,
        release: proc_release,
    },
    set_bus_arrangements: proc_set_bus_arr,
    get_bus_arrangement: proc_get_bus_arr,
    can_process_sample_size: proc_can_sample_size,
    get_latency_samples: proc_get_latency,
    setup_processing: proc_setup,
    set_processing: proc_set_processing,
    process: proc_process,
    get_tail_samples: proc_get_tail,
};

static COMP_CONN_VTBL: IConnectionPointVtbl = IConnectionPointVtbl {
    base: FUnknownVtbl {
        query_interface: comp_conn_qi,
        add_ref: comp_conn_add_ref,
        release: comp_conn_release,
    },
    connect: comp_conn_connect,
    disconnect: comp_conn_disconnect,
    notify: comp_conn_notify,
};

// =========================================================================
// Split Controller Object (IEditController + IConnectionPoint)
// =========================================================================

#[repr(C)]
struct SynthController {
    ctrl_vtbl: *const IEditControllerVtbl,
    conn_vtbl: *const IConnectionPointVtbl,
    ref_count: AtomicU32,
    gain: f64,
    ctrl_tag: u32,
    handler: *mut IComponentHandler,
    connected: bool,
}

impl SynthController {
    fn new_boxed() -> *mut Self {
        Box::into_raw(Box::new(Self {
            ctrl_vtbl: &CTRL_VTBL,
            conn_vtbl: &CTRL_CONN_VTBL,
            ref_count: AtomicU32::new(1),
            gain: 0.5,
            ctrl_tag: 0xC0FFEE42,
            handler: std::ptr::null_mut(),
            connected: false,
        }))
    }

    unsafe fn from_conn(this: *mut c_void) -> *mut Self {
        let offset = std::mem::offset_of!(Self, conn_vtbl);
        (this as *mut u8).sub(offset) as *mut Self
    }
}

unsafe fn ctrl_qi_inner(self_ptr: *mut SynthController, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    if iid.is_null() || obj.is_null() {
        return K_INVALID_ARGUMENT;
    }
    let want = *iid;
    if want == IID_FUNKNOWN || want == IID_IPLUGIN_BASE || want == IID_IEDIT_CONTROLLER {
        (*self_ptr).ref_count.fetch_add(1, Ordering::Relaxed);
        *obj = self_ptr.cast();
        K_RESULT_OK
    } else if want == IID_ICONNECTION_POINT && !fault("no-points") {
        (*self_ptr).ref_count.fetch_add(1, Ordering::Relaxed);
        *obj = std::ptr::addr_of_mut!((*self_ptr).conn_vtbl).cast();
        K_RESULT_OK
    } else {
        *obj = std::ptr::null_mut();
        K_NO_INTERFACE
    }
}

unsafe fn ctrl_add_ref_inner(self_ptr: *mut SynthController) -> u32 {
    (*self_ptr).ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe fn ctrl_release_inner(self_ptr: *mut SynthController) -> u32 {
    let prev = (*self_ptr).ref_count.fetch_sub(1, Ordering::AcqRel);
    if prev == 1 {
        let h = (*self_ptr).handler;
        if !h.is_null() {
            ((*(*h).vtbl).base.release)(h.cast());
        }
        drop(Box::from_raw(self_ptr));
        0
    } else {
        prev - 1
    }
}

unsafe extern "C" fn ctrl_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    ctrl_qi_inner(this.cast(), iid, obj)
}
unsafe extern "C" fn ctrl_add_ref(this: *mut c_void) -> u32 {
    ctrl_add_ref_inner(this.cast())
}
unsafe extern "C" fn ctrl_release(this: *mut c_void) -> u32 {
    ctrl_release_inner(this.cast())
}
unsafe extern "C" fn ctrl_init(_this: *mut c_void, _ctx: *mut c_void) -> TResult {
    if fault("initialize") { K_RESULT_FALSE } else { K_RESULT_OK }
}
unsafe extern "C" fn ctrl_term(_this: *mut c_void) -> TResult {
    trace("controller");
    K_RESULT_OK
}
unsafe extern "C" fn ctrl_set_comp_state(this: *mut c_void, stream_ptr: *mut c_void) -> TResult {
    if stream_ptr.is_null() { return K_INVALID_ARGUMENT; }
    let ctrl = &mut *this.cast::<SynthController>();
    let stream = stream_ptr.cast::<IBStream>();
    let _ = ((*(*stream).vtbl).seek)(stream_ptr, 0, K_IB_SEEK_SET, std::ptr::null_mut());
    let mut payload = [0u8; 9];
    let mut read = 0i32;
    let res = ((*(*stream).vtbl).read)(stream_ptr, payload.as_mut_ptr().cast(), 9, &mut read);
    if res != K_RESULT_OK || read != 9 || &payload[0..4] != b"TSYN" {
        return K_RESULT_FALSE;
    }
    let gain = f32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]) as f64;
    ctrl.gain = gain;
    if !ctrl.handler.is_null() {
        let h = ctrl.handler;
        let _ = ((*(*h).vtbl).perform_edit)(h.cast(), 0, gain);
    }
    K_RESULT_OK
}
unsafe extern "C" fn ctrl_get_state(this: *mut c_void, stream_ptr: *mut c_void) -> TResult {
    if fault("get-controller-state") { return K_NOT_IMPLEMENTED; }
    if stream_ptr.is_null() { return K_INVALID_ARGUMENT; }
    let ctrl = &*this.cast::<SynthController>();
    let stream = stream_ptr.cast::<IBStream>();
    let mut payload = [0u8; 8];
    payload[0..4].copy_from_slice(b"TCTR");
    payload[4..8].copy_from_slice(&ctrl.ctrl_tag.to_le_bytes());
    let mut written = 0i32;
    ((*(*stream).vtbl).write)(stream_ptr, payload.as_ptr().cast(), 8, &mut written)
}
unsafe extern "C" fn ctrl_set_state(this: *mut c_void, stream_ptr: *mut c_void) -> TResult {
    if fault("set-controller-state") { return K_NOT_IMPLEMENTED; }
    if stream_ptr.is_null() { return K_INVALID_ARGUMENT; }
    let ctrl = &mut *this.cast::<SynthController>();
    let stream = stream_ptr.cast::<IBStream>();
    let mut payload = [0u8; 8];
    let mut read = 0i32;
    let res = ((*(*stream).vtbl).read)(stream_ptr, payload.as_mut_ptr().cast(), 8, &mut read);
    if res != K_RESULT_OK || read != 8 || &payload[0..4] != b"TCTR" {
        return K_RESULT_FALSE;
    }
    ctrl.ctrl_tag = u32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]);
    if fault("reject-after-write") && ctrl.ctrl_tag == 0x42ABCDEF { return K_RESULT_FALSE; }
    K_RESULT_OK
}
unsafe extern "C" fn ctrl_get_param_count(_this: *mut c_void) -> i32 { 1 }
unsafe extern "C" fn ctrl_get_param_info(_this: *mut c_void, idx: i32, info: *mut ParameterInfo) -> TResult {
    if info.is_null() || idx != 0 { return K_INVALID_ARGUMENT; }
    (*info).id = 0;
    write_utf16(&mut (*info).title, "Gain");
    write_utf16(&mut (*info).short_title, "Gain");
    write_utf16(&mut (*info).units, "");
    (*info).step_count = 0;
    (*info).default_normalized_value = 0.5;
    (*info).unit_id = 0;
    (*info).flags = 1;
    K_RESULT_OK
}
unsafe extern "C" fn ctrl_val_to_str(_this: *mut c_void, _id: ParamId, _v: ParamValue, _s: *mut [u16; 128]) -> TResult { K_NOT_IMPLEMENTED }
unsafe extern "C" fn ctrl_str_to_val(_this: *mut c_void, _id: ParamId, _s: *const u16, _v: *mut ParamValue) -> TResult { K_NOT_IMPLEMENTED }
unsafe extern "C" fn ctrl_norm_to_plain(_this: *mut c_void, _id: ParamId, v: ParamValue) -> ParamValue { v }
unsafe extern "C" fn ctrl_plain_to_norm(_this: *mut c_void, _id: ParamId, v: ParamValue) -> ParamValue { v }
unsafe extern "C" fn ctrl_get_param_norm(this: *mut c_void, id: ParamId) -> ParamValue {
    if id == 0 { (*this.cast::<SynthController>()).gain } else { 0.0 }
}
unsafe extern "C" fn ctrl_set_param_norm(this: *mut c_void, id: ParamId, v: ParamValue) -> TResult {
    if id == 0 { (*this.cast::<SynthController>()).gain = v; K_RESULT_OK } else { K_INVALID_ARGUMENT }
}
unsafe extern "C" fn ctrl_set_handler(this: *mut c_void, handler_ptr: *mut c_void) -> TResult {
    if fault("handler") && !handler_ptr.is_null() { return K_RESULT_FALSE; }
    let ctrl = &mut *this.cast::<SynthController>();
    if !ctrl.handler.is_null() {
        let old = ctrl.handler;
        ((*(*old).vtbl).base.release)(old.cast());
        ctrl.handler = std::ptr::null_mut();
    }
    if !handler_ptr.is_null() {
        let h = handler_ptr.cast::<IComponentHandler>();
        ((*(*h).vtbl).base.add_ref)(handler_ptr);
        ctrl.handler = h;
    }
    K_RESULT_OK
}
unsafe extern "C" fn ctrl_create_view(_this: *mut c_void, _name: *const c_char) -> *mut c_void {
    std::ptr::null_mut()
}

unsafe extern "C" fn ctrl_conn_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    ctrl_qi_inner(SynthController::from_conn(this), iid, obj)
}
unsafe extern "C" fn ctrl_conn_add_ref(this: *mut c_void) -> u32 {
    ctrl_add_ref_inner(SynthController::from_conn(this))
}
unsafe extern "C" fn ctrl_conn_release(this: *mut c_void) -> u32 {
    ctrl_release_inner(SynthController::from_conn(this))
}
unsafe extern "C" fn ctrl_conn_connect(this: *mut c_void, other: *mut c_void) -> TResult {
    if fault("connect-controller") { return K_RESULT_FALSE; }
    if other.is_null() { return K_INVALID_ARGUMENT; }
    (*SynthController::from_conn(this)).connected = true;
    K_RESULT_OK
}
unsafe extern "C" fn ctrl_conn_disconnect(this: *mut c_void, _other: *mut c_void) -> TResult {
    trace("disconnect-controller");
    (*SynthController::from_conn(this)).connected = false;
    K_RESULT_OK
}
unsafe extern "C" fn ctrl_conn_notify(_this: *mut c_void, _msg: *mut c_void) -> TResult {
    K_RESULT_OK
}

static CTRL_VTBL: IEditControllerVtbl = IEditControllerVtbl {
    base: IPluginBaseVtbl {
        base: FUnknownVtbl {
            query_interface: ctrl_qi,
            add_ref: ctrl_add_ref,
            release: ctrl_release,
        },
        initialize: ctrl_init,
        terminate: ctrl_term,
    },
    set_component_state: ctrl_set_comp_state,
    set_state: ctrl_set_state,
    get_state: ctrl_get_state,
    get_parameter_count: ctrl_get_param_count,
    get_parameter_info: ctrl_get_param_info,
    get_param_string_by_value: ctrl_val_to_str,
    get_param_value_by_string: ctrl_str_to_val,
    normalized_param_to_plain: ctrl_norm_to_plain,
    plain_param_to_normalized: ctrl_plain_to_norm,
    get_param_normalized: ctrl_get_param_norm,
    set_param_normalized: ctrl_set_param_norm,
    set_component_handler: ctrl_set_handler,
    create_view: ctrl_create_view,
};

static CTRL_CONN_VTBL: IConnectionPointVtbl = IConnectionPointVtbl {
    base: FUnknownVtbl {
        query_interface: ctrl_conn_qi,
        add_ref: ctrl_conn_add_ref,
        release: ctrl_conn_release,
    },
    connect: ctrl_conn_connect,
    disconnect: ctrl_conn_disconnect,
    notify: ctrl_conn_notify,
};

// =========================================================================
// IPluginFactory / IPluginFactory2 / IPluginFactory3
// =========================================================================

#[repr(C)]
struct SynthFactory {
    vtbl: *const IPluginFactory3Vtbl,
    ref_count: AtomicU32,
}

unsafe extern "C" fn fac_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    if iid.is_null() || obj.is_null() { return K_INVALID_ARGUMENT; }
    let want = *iid;
    if want == IID_FUNKNOWN
        || want == IID_IPLUGIN_FACTORY
        || want == IID_IPLUGIN_FACTORY2
        || want == IID_IPLUGIN_FACTORY3
    {
        (*this.cast::<SynthFactory>()).ref_count.fetch_add(1, Ordering::Relaxed);
        *obj = this;
        K_RESULT_OK
    } else {
        *obj = std::ptr::null_mut();
        K_NO_INTERFACE
    }
}
unsafe extern "C" fn fac_add_ref(this: *mut c_void) -> u32 {
    (*this.cast::<SynthFactory>()).ref_count.fetch_add(1, Ordering::Relaxed) + 1
}
unsafe extern "C" fn fac_release(this: *mut c_void) -> u32 {
    let prev = (*this.cast::<SynthFactory>()).ref_count.fetch_sub(1, Ordering::AcqRel);
    if prev == 1 {
        drop(Box::from_raw(this.cast::<SynthFactory>()));
        0
    } else {
        prev - 1
    }
}
unsafe extern "C" fn fac_get_info(_this: *mut c_void, info: *mut PFactoryInfo) -> TResult {
    if info.is_null() { return K_INVALID_ARGUMENT; }
    write_ascii(&mut (*info).vendor, "PurloomCleanroom");
    write_ascii(&mut (*info).url, "https://purloom.studio");
    write_ascii(&mut (*info).email, "dev@purloom.studio");
    (*info).flags = 0;
    K_RESULT_OK
}
unsafe extern "C" fn fac_count(_this: *mut c_void) -> i32 { 2 }
unsafe extern "C" fn fac_get_class_info(_this: *mut c_void, idx: i32, info: *mut PClassInfo) -> TResult {
    if info.is_null() { return K_INVALID_ARGUMENT; }
    match idx {
        0 => {
            (*info).cid = COMP_CID;
            (*info).cardinality = 0x7FFF_FFFF;
            write_ascii(&mut (*info).category, "Audio Module Class");
            write_ascii(&mut (*info).name, "TestSynth");
            K_RESULT_OK
        }
        1 => {
            (*info).cid = CTRL_CID;
            (*info).cardinality = 0x7FFF_FFFF;
            write_ascii(&mut (*info).category, "Component Controller Class");
            write_ascii(&mut (*info).name, "TestSynthController");
            K_RESULT_OK
        }
        _ => K_INVALID_ARGUMENT,
    }
}
unsafe extern "C" fn fac_get_class_info2(_this: *mut c_void, idx: i32, info: *mut PClassInfo2) -> TResult {
    if info.is_null() { return K_INVALID_ARGUMENT; }
    match idx {
        0 => {
            (*info).cid = COMP_CID;
            (*info).cardinality = 0x7FFF_FFFF;
            write_ascii(&mut (*info).category, "Audio Module Class");
            write_ascii(&mut (*info).name, "TestSynth");
            (*info).class_flags = 0;
            write_ascii(&mut (*info).sub_categories, "Instrument|Synth");
            write_ascii(&mut (*info).vendor, "PurloomCleanroom");
            write_ascii(&mut (*info).version, "1.2.3");
            write_ascii(&mut (*info).sdk_version, "VST 3.7.0");
            K_RESULT_OK
        }
        1 => {
            (*info).cid = CTRL_CID;
            (*info).cardinality = 0x7FFF_FFFF;
            write_ascii(&mut (*info).category, "Component Controller Class");
            write_ascii(&mut (*info).name, "TestSynthController");
            (*info).class_flags = 0;
            write_ascii(&mut (*info).sub_categories, "");
            write_ascii(&mut (*info).vendor, "PurloomCleanroom");
            write_ascii(&mut (*info).version, "1.2.3");
            write_ascii(&mut (*info).sdk_version, "VST 3.7.0");
            K_RESULT_OK
        }
        _ => K_INVALID_ARGUMENT,
    }
}
unsafe extern "C" fn fac_get_class_info_w(_this: *mut c_void, _idx: i32, _info: *mut PClassInfoW) -> TResult {
    K_NOT_IMPLEMENTED
}
unsafe extern "C" fn fac_set_host_ctx(_this: *mut c_void, _ctx: *mut c_void) -> TResult {
    K_RESULT_OK
}
unsafe extern "C" fn fac_create_instance(
    _this: *mut c_void,
    cid_ptr: *const c_char,
    iid_ptr: *const c_char,
    obj: *mut *mut c_void,
) -> TResult {
    if cid_ptr.is_null() || iid_ptr.is_null() || obj.is_null() {
        return K_INVALID_ARGUMENT;
    }
    let cid = *(cid_ptr as *const Tuid);
    let iid = *(iid_ptr as *const Tuid);
    if cid == COMP_CID {
        let comp = SynthComponent::new_boxed();
        let res = comp_qi_inner(comp, &iid, obj);
        comp_release_inner(comp);
        res
    } else if cid == CTRL_CID {
        if fault("create") { return K_NO_INTERFACE; }
        let ctrl = SynthController::new_boxed();
        let res = ctrl_qi_inner(ctrl, &iid, obj);
        ctrl_release_inner(ctrl);
        res
    } else {
        *obj = std::ptr::null_mut();
        K_NO_INTERFACE
    }
}

static FAC_VTBL: IPluginFactory3Vtbl = IPluginFactory3Vtbl {
    base: FUnknownVtbl {
        query_interface: fac_qi,
        add_ref: fac_add_ref,
        release: fac_release,
    },
    get_factory_info: fac_get_info,
    count_classes: fac_count,
    get_class_info: fac_get_class_info,
    create_instance: fac_create_instance,
    get_class_info2: fac_get_class_info2,
    get_class_info_unicode: fac_get_class_info_w,
    set_host_context: fac_set_host_ctx,
};

#[cfg(target_os = "linux")]
#[link(name = "dl")]
extern "C" {
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn ModuleEntry(handle: *mut c_void) -> bool {
    if handle.is_null() || dlsym(handle, c"GetPluginFactory".as_ptr()) != GetPluginFactory as *mut c_void {
        return false;
    }
    MODULE_ACTIVE.store(true, Ordering::Release);
    true
}

#[cfg(target_os = "macos")]
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFBundleGetIdentifier(bundle: *const c_void) -> *const c_void;
    fn CFStringGetCString(text: *const c_void, buf: *mut c_char, capacity: isize, encoding: u32) -> u8;
}

#[cfg(target_os = "macos")]
#[no_mangle]
pub unsafe extern "C" fn bundleEntry(bundle: *mut c_void) -> bool {
    if bundle.is_null() { return false; }
    let id = CFBundleGetIdentifier(bundle);
    let mut buf = [0 as c_char; 128];
    if id.is_null() || CFStringGetCString(id, buf.as_mut_ptr(), 128, 0x08000100) == 0 ||
        std::ffi::CStr::from_ptr(buf.as_ptr()) != c"org.purloom.TestSynth" {
        return false;
    }
    MODULE_ACTIVE.store(true, Ordering::Release);
    true
}

#[cfg_attr(target_os = "macos", export_name = "bundleExit")]
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn ModuleExit() -> bool {
    MODULE_ACTIVE.store(false, Ordering::Release);
    true
}

#[no_mangle]
pub unsafe extern "C" fn GetPluginFactory() -> *mut c_void {
    if !MODULE_ACTIVE.load(Ordering::Acquire) {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(SynthFactory {
        vtbl: &FAC_VTBL,
        ref_count: AtomicU32::new(1),
    }))
    .cast()
}
"#;

fn build_test_vst3_bundle(root: &Path) -> PathBuf {
    let src_path = root.join("test_synth_vst3.rs");
    fs::write(&src_path, TEST_SYNTH_PLUGIN_SRC).expect("write test synth vst3 source");

    let bundle_dir = root.join("TestSynth.vst3");
    let (arch_dir, binary) = if cfg!(target_os = "macos") {
        ("MacOS".to_owned(), "TestSynth")
    } else {
        (format!("{}-linux", std::env::consts::ARCH), "TestSynth.so")
    };
    let contents = bundle_dir.join("Contents");
    let bin_dir = contents.join(arch_dir);
    fs::create_dir_all(&bin_dir).expect("create vst3 bundle dirs");
    #[cfg(target_os = "macos")]
    fs::write(
        contents.join("Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>org.purloom.TestSynth</string>
<key>CFBundleExecutable</key><string>TestSynth</string>
<key>CFBundlePackageType</key><string>BNDL</string>
</dict></plist>"#,
    )
    .unwrap();
    let so_path = bin_dir.join(binary);

    let status = Command::new("rustc")
        .args([
            "--edition=2021",
            "--crate-type=cdylib",
            "-C",
            "opt-level=1",
            "-o",
        ])
        .arg(&so_path)
        .arg(&src_path)
        .status()
        .expect("invoke rustc for test vst3 cdylib");
    assert!(status.success(), "rustc failed compiling TestSynth.so");
    bundle_dir
}

#[cfg(target_os = "macos")]
#[test]
fn bundle_entry_receives_the_plugins_bundle() {
    let root = TempDirGuard::new("bundle");
    let bundle = build_test_vst3_bundle(root.path());
    let library = Vst3Library::load(&bundle).unwrap();
    assert_eq!(library.descriptors(&bundle).unwrap()[0].name, "TestSynth");
}

#[cfg(target_os = "linux")]
mod faults {
    use super::*;
    use purloom_plugin_host::{PluginError, Vst3PluginInstance};

    struct Fixture {
        root: TempDirGuard,
        bundle: PathBuf,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            let root = TempDirGuard::new(label);
            let bundle = build_test_vst3_bundle(root.path());
            Self { root, bundle }
        }

        fn instantiate(&self, fault: &str) -> Result<Vst3PluginInstance, PluginError> {
            fs::write(self.root.path().join("test_synth_vst3.rs.fault"), fault).unwrap();
            fs::write(self.root.path().join("test_synth_vst3.rs.trace"), "").unwrap();
            let library = std::sync::Arc::new(Vst3Library::load(&self.bundle)?);
            let desc = library.descriptors(&self.bundle)?.remove(0);
            Vst3PluginInstance::instantiate_from_library(library, &desc, 48_000, 64)
        }

        fn trace(&self) -> String {
            fs::read_to_string(self.root.path().join("test_synth_vst3.rs.trace")).unwrap()
        }
    }

    #[test]
    fn zero_input_instrument_keeps_note_edges_across_native_worker_and_bridge_blocks() {
        let fixture = Fixture::new("instrument-edges");
        let mut native = fixture.instantiate("instrument").unwrap();
        let latency = native.latency_frames();
        check_instrument_edges(&mut native, 0);
        drop(native);

        let desc = Vst3Library::load(&fixture.bundle)
            .unwrap()
            .descriptors(&fixture.bundle)
            .unwrap()
            .remove(0);
        assert!(desc.supports_note_input);
        let cfg = SupervisorConfig::default()
            .with_worker_binary(worker_bin())
            .with_audio_format(48_000, 64)
            .with_process_timeout(Duration::from_secs(5));
        let mut backend = WorkerSupervisorBackend::new(cfg.clone());
        let mut worker = PluginWorkerSupervisor::spawn(cfg, backend.resolve_spec(&desc).unwrap())
            .unwrap()
            .for_offline_render();
        assert_eq!(worker.latency_frames(), latency);
        check_instrument_edges(&mut worker, 0);
        worker.shutdown();

        let mut bridge = backend.instantiate(&desc, 48_000, 64).unwrap();
        assert_eq!(bridge.latency_frames(), latency + 64);
        check_instrument_edges(bridge.as_mut(), 64);
        check_bridge_overload(bridge.as_mut());
    }

    #[test]
    fn overload_reset_still_uses_the_subprocess_watchdog() {
        let desc =
            purloom_plugin_host::make_mock_descriptor(1, "hung.reset", PluginFormat::Vst3, 0);
        let config = SupervisorConfig::default()
            .with_worker_binary(worker_bin())
            .with_process_timeout(Duration::from_millis(120));
        let mut backend = WorkerSupervisorBackend::new(config)
            .with_spec_override(desc.stable_id.clone(), WorkerPluginSpec::HangMs(5_000));
        let mut bridge = backend.instantiate(&desc, 48_000, 64).unwrap();
        let panic = Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::AllSoundOff,
        };
        let start = std::time::Instant::now();
        assert!(matches!(
            bridge.process(&[], &mut [&mut [0.0; 64]], &[panic; 129], &[]),
            Err(PluginError::ProcessFailed(_))
        ));
        // No regular audio request reaches this worker: only the release can trigger the watchdog.
        while bridge.save_opaque_state().is_ok() {
            assert!(
                start.elapsed() < Duration::from_secs(4),
                "worker remained live"
            );
            thread::yield_now();
        }
        assert!(matches!(
            bridge.process(&[], &mut [&mut [0.0; 64]], &[], &[]),
            Err(PluginError::WorkerTimedOut { .. })
        ));
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "waited out the simulated hang"
        );
    }

    fn check_bridge_overload(bridge: &mut dyn PluginInstance) {
        fn wait_for_voice(bridge: &mut dyn PluginInstance, active: bool) {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                let state =
                    Vst3StateEnvelope::decode(&bridge.save_opaque_state().unwrap()).unwrap();
                if state.component_state[8] == u8::from(active) {
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "worker voice did not become active={active}"
                );
                thread::yield_now();
            }
        }

        let on = Event {
            sample_offset: 7,
            flags: 0,
            kind: EventKind::NoteOn {
                channel: 2,
                key: 67,
                note_id: 11,
                velocity: 0.25,
            },
        };
        let panic = Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::AllSoundOff,
        };
        let mut left = [0.0; 64];
        let mut right = [0.0; 64];
        bridge
            .process(&[], &mut [&mut left, &mut right], &[on], &[])
            .unwrap();
        wait_for_voice(bridge, true);

        let mut oversized = [on; 129];
        oversized[128] = Event {
            sample_offset: 63,
            ..panic
        };
        assert!(bridge
            .process(&[], &mut [&mut left, &mut right], &oversized, &[])
            .is_err());
        wait_for_voice(bridge, false);
        assert_eq!(
            [left, right],
            [[0.0; 64]; 2],
            "old voice returned on rejection"
        );

        bridge
            .process(&[], &mut [&mut left, &mut right], &[on], &[])
            .unwrap();
        wait_for_voice(bridge, true);
        assert_eq!([left, right], [[0.0; 64]; 2], "stale worker reply");
        bridge
            .process(&[], &mut [&mut left, &mut right], &[panic], &[])
            .unwrap();
        wait_for_voice(bridge, false);
        for i in 0..64 {
            let voice = if i < 7 { 0.0 } else { 0.125 };
            assert_eq!(
                [left[i], right[i]],
                [voice, -voice],
                "fresh attack frame {i}"
            );
        }
    }

    fn check_instrument_edges(instance: &mut dyn PluginInstance, bridge_delay: usize) {
        use std::time::Instant;

        let on = |note_id, velocity| EventKind::NoteOn {
            channel: 2,
            key: 67,
            note_id,
            velocity,
        };
        let off = |note_id| EventKind::NoteOff {
            channel: 2,
            key: 67,
            note_id,
            velocity: 0.0,
        };
        let notes = [
            (7, on(1, 0.5)),
            (8, off(1)),
            (8, on(2, 0.25)),
            (14, on(3, 0.5)),
            (25, off(2)),
            (63, off(3)),
            (64, on(4, 0.75)),
            (71, EventKind::AllNotesOff),
            (71, on(5, 0.125)),
            (92, off(4)),
            (127, EventKind::AllSoundOff),
            (128, on(6, 0.5)),
            (130, off(6)),
        ];
        let mut expected = vec![[0.0; 2]; bridge_delay];
        let mut start = 0;
        for (block, frames) in [8, 1, 17, 38, 64, 7, 64, 64].into_iter().enumerate() {
            let gain = if block % 2 == 0 { 0.25_f32 } else { 0.5 };
            let mut events = vec![Event {
                sample_offset: 0,
                flags: 0,
                kind: EventKind::ParamValue {
                    param_id: 0,
                    cookie: 0,
                    note_id: -1,
                    port_index: 0,
                    channel: 0,
                    key: 0,
                    value: gain.into(),
                },
            }];
            for &(frame, kind) in &notes {
                if (start..start + frames).contains(&frame) {
                    events.push(Event {
                        sample_offset: (frame - start) as u32,
                        flags: 0,
                        kind,
                    });
                }
            }
            let mut left = vec![f32::NAN; frames];
            let mut right = vec![f32::NAN; frames];
            instance
                .process(&[], &mut [&mut left, &mut right], &events, &[])
                .unwrap();
            for i in 0..frames {
                let frame = start + i;
                let velocity = match frame {
                    7 | 25..=62 | 128..=129 => 0.5,
                    8..=13 => 0.25,
                    14..=24 | 64..=70 => 0.75,
                    71..=126 => 0.125,
                    _ => 0.0,
                };
                let voice = gain * velocity;
                expected.push([voice, -voice]);
                assert_eq!(
                    [left[i], right[i]],
                    expected[frame],
                    "bridge delay {bridge_delay}, frame {frame}"
                );
            }
            start += frames;
            // A new gain in the component state acknowledges this block, independent of worker load.
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let state =
                    Vst3StateEnvelope::decode(&instance.save_opaque_state().unwrap()).unwrap();
                assert_eq!(&state.component_state[..4], b"TSYN");
                if state.component_state[4..8] == gain.to_le_bytes() {
                    let active = expected.last().unwrap()[0] != 0.0;
                    assert_eq!(state.component_state[8], u8::from(active), "block {block}");
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "worker did not acknowledge block {block}"
                );
                thread::yield_now();
            }
        }
    }

    #[test]
    fn emergency_events_release_held_notes_at_their_sample_offset() {
        let fixture = Fixture::new("notes");
        let mut synth = fixture.instantiate("").unwrap();
        let mut worker = PluginWorkerSupervisor::spawn(
            SupervisorConfig::default()
                .with_worker_binary(worker_bin())
                .with_audio_format(48_000, 64)
                .with_process_timeout(Duration::from_secs(3)),
            WorkerPluginSpec::Vst3 {
                path: fixture.bundle.clone(),
                stable_id: synth.endpoint().component_id.clone(),
            },
        )
        .unwrap();
        check_note_releases(&mut worker);
        worker.shutdown();
        check_note_releases(&mut synth);
    }

    fn check_note_releases(synth: &mut dyn PluginInstance) {
        let mut render = |events: &[Event]| {
            let mut left = [0.0; 8];
            synth
                .process(&[], &mut [&mut left, &mut [0.0; 8]], events, &[])
                .unwrap();
            left
        };
        let event = |sample_offset, kind| Event {
            sample_offset,
            flags: 0,
            kind,
        };
        let on = |key, note_id, velocity| EventKind::NoteOn {
            channel: 3,
            key,
            note_id,
            velocity,
        };
        let off = |key, note_id| EventKind::NoteOff {
            channel: 3,
            key,
            note_id,
            velocity: 0.0,
        };
        for emergency in [EventKind::AllNotesOff, EventKind::AllSoundOff] {
            let before = render(&[
                event(0, on(60, 41, 0.5)),
                event(0, on(60, 42, 0.25)),
                event(1, on(72, 43, 0.125)),
                event(2, off(60, 41)),
            ]);
            assert_eq!(before[0], 0.375);
            assert_eq!(before[1], 0.4375);
            assert_eq!(before[2..], [0.1875; 6]);
            assert_eq!(render(&[]), [0.1875; 8]);
            let after = render(&[
                event(6, on(48, 44, 0.5)),
                event(4, emergency),
                event(
                    2,
                    EventKind::Midi {
                        port_index: 0,
                        data: [0x94, 80, 127],
                    },
                ),
            ]);
            assert_eq!(
                after,
                [0.1875, 0.1875, 0.6875, 0.6875, 0.0, 0.0, 0.25, 0.25]
            );
            assert_eq!(
                render(&[event(0, off(48, 44)), event(1, emergency)]),
                [0.0; 8]
            );
        }
        for controller in [120, 123] {
            let scoped = render(&[
                event(0, on(60, 45, 0.25)),
                event(
                    1,
                    EventKind::Midi {
                        port_index: 0,
                        data: [0x94, 80, 127],
                    },
                ),
                event(
                    2,
                    EventKind::Midi {
                        port_index: 0,
                        data: [0xb4, controller, 0],
                    },
                ),
                event(
                    3,
                    EventKind::NoteChoke {
                        channel: 3,
                        key: 60,
                        note_id: 45,
                    },
                ),
                event(4, EventKind::AllNotesOff),
            ]);
            assert_eq!(scoped, [0.125, 0.625, 0.125, 0.0, 0.0, 0.0, 0.0, 0.0]);
        }
    }

    #[test]
    fn emergency_release_does_not_repeat_after_restore_or_a_late_note_off() {
        let fixture = Fixture::new("late-note");
        let mut missed = Vec::new();
        for (restore, other_channel) in [(false, false), (true, false), (false, true)] {
            let mut instance = fixture.instantiate("").unwrap();
            let silent = instance.save_opaque_state().unwrap();
            let event = |kind| Event {
                sample_offset: 0,
                flags: 0,
                kind,
            };
            let on = event(EventKind::NoteOn {
                channel: 0,
                key: 60,
                note_id: 42,
                velocity: 1.0,
            });
            let off = event(EventKind::NoteOff {
                channel: 0,
                key: 60,
                note_id: 42,
                velocity: 0.0,
            });
            let release = event(EventKind::AllNotesOff);
            let mut output = [0.0; 4];
            instance
                .process(&[], &mut [&mut output], &[on], &[])
                .unwrap();
            assert_eq!(output, [0.5; 4]);
            if restore {
                instance.load_opaque_state(&silent).unwrap();
            } else {
                instance
                    .process(&[], &mut [&mut output], &[release], &[])
                    .unwrap();
            }
            if other_channel {
                let other = event(EventKind::NoteOn {
                    channel: 1,
                    key: 60,
                    note_id: 43,
                    velocity: 0.5,
                });
                instance
                    .process(&[], &mut [&mut output], &[other], &[])
                    .unwrap();
                assert_eq!(output, [0.25; 4]);
                instance
                    .process(&[], &mut [&mut output], &[release], &[])
                    .unwrap();
            }
            let next = if restore { release } else { off };
            if instance
                .process(&[], &mut [&mut output], &[next], &[])
                .is_err()
            {
                missed.push(if restore {
                    "after restore"
                } else if other_channel {
                    "after another channel released"
                } else {
                    "late note off"
                });
            } else {
                assert_eq!(output, [0.0; 4]);
            }
        }
        assert!(missed.is_empty(), "repeated note off {missed:?}");
    }

    #[test]
    fn split_controller_failures_unwind_only_completed_steps() {
        let fixture = Fixture::new("split");
        let mut accepted = Vec::new();
        for (fault, teardown) in [
            ("create", "component "),
            ("initialize", "component "),
            ("handler", "controller component "),
            ("connect-component", "controller component "),
            (
                "connect-controller",
                "disconnect-component controller component ",
            ),
        ] {
            let result = fixture.instantiate(fault);
            if !matches!(result, Err(PluginError::InitFailed(_))) {
                accepted.push(fault);
                continue;
            }
            assert_eq!(fixture.trace(), teardown, "{fault}");
        }
        assert!(accepted.is_empty(), "missing InitFailed for {accepted:?}");
        let instance = fixture.instantiate("no-points").unwrap();
        assert!(!instance.endpoint().connected);
        drop(instance);
        let instance = fixture.instantiate("").unwrap();
        assert!(instance.endpoint().connected);
        drop(instance);
        let trace = fixture.trace();
        for action in [
            "disconnect-controller",
            "disconnect-component",
            "controller",
            "component",
        ] {
            assert_eq!(
                trace
                    .split_whitespace()
                    .filter(|part| *part == action)
                    .count(),
                1,
                "{trace}"
            );
        }
    }

    #[test]
    fn nonempty_state_must_be_restorable_and_resavable() {
        let fixture = Fixture::new("state");
        let mut first = fixture.instantiate("").unwrap();
        let mut envelope = Vst3StateEnvelope::decode(&first.save_opaque_state().unwrap()).unwrap();
        drop(first);
        envelope.component_state[4..8].copy_from_slice(&0.75_f32.to_le_bytes());
        envelope.controller_state[4..8].copy_from_slice(&0x42ABCDEF_u32.to_le_bytes());
        let saved = envelope.encode();
        let mut accepted = Vec::new();
        for fault in [
            "no-controller",
            "set-controller-state",
            "set-component-state",
            "reject-after-write",
        ] {
            let mut instance = fixture.instantiate(fault).unwrap();
            let original = instance.save_opaque_state().unwrap();
            if !matches!(
                instance.load_opaque_state(&saved),
                Err(PluginError::StateLoadFailed(_))
            ) {
                accepted.push(fault);
            }
            assert!(!instance.edit_guard().is_restoring_state());
            if instance.save_opaque_state().unwrap() != original {
                accepted.push(fault);
            }
        }
        for fault in ["get-controller-state", "get-component-state"] {
            let mut reader = fixture.instantiate(fault).unwrap();
            reader.load_opaque_state(&saved).unwrap();
            if !matches!(
                reader.save_opaque_state(),
                Err(PluginError::StateSaveFailed(_))
            ) {
                accepted.push(fault);
            }
        }
        assert!(
            accepted.is_empty(),
            "unexpected state result or mutation for {accepted:?}"
        );
        let mut reopened = fixture.instantiate("").unwrap();
        reopened.load_opaque_state(&saved).unwrap();
        assert_eq!(reopened.save_opaque_state().unwrap(), saved);
    }

    #[test]
    fn reject_incompatible_buses_before_starting_processing() {
        let fixture = Fixture::new("buses");
        let mut accepted = Vec::new();
        for fault in [
            "reject-stereo",
            "mono",
            "bad-channel-count",
            "extra-output",
            "zero-output",
            "reject-audio",
            "reject-events",
        ] {
            let result = fixture.instantiate(fault);
            if !matches!(result, Err(PluginError::ActivationFailed { .. })) {
                accepted.push(fault);
                continue;
            }
            let trace = fixture.trace();
            assert!(
                !trace.contains("processing") && !trace.contains("active"),
                "{fault}: {trace}"
            );
            let released: Vec<_> = trace
                .split_whitespace()
                .filter(|s| s.starts_with("bus-"))
                .collect();
            let expected = match fault {
                "reject-audio" => vec!["bus-in"],
                "reject-events" => vec!["bus-out", "bus-in"],
                _ => vec![],
            };
            assert_eq!(released, expected, "{fault}");
        }
        assert!(
            accepted.is_empty(),
            "missing ActivationFailed for {accepted:?}"
        );
        let mut instrument = fixture.instantiate("instrument").unwrap();
        instrument
            .process(&[], &mut [&mut [0.0; 8], &mut [0.0; 8]], &[], &[])
            .unwrap();
    }
}

#[cfg(target_pointer_width = "64")]
#[test]
fn vst3_event_matches_the_64_bit_sdk_layout() {
    use purloom_plugin_host::vst3::abi::{Vst3Event, Vst3EventData};
    use std::mem::{align_of, offset_of, size_of};

    assert_eq!(
        (
            offset_of!(Vst3Event, data),
            size_of::<Vst3Event>(),
            align_of::<Vst3EventData>()
        ),
        (24, 48, 8)
    );
}

#[test]
fn vst3_tuid_layouts_paths_discovery_and_format_status() {
    let unix_id = tuid_from_u32s_unix(0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802);
    assert_eq!(
        unix_id,
        [
            0xE8, 0x31, 0xFF, 0x31, 0xF2, 0xD5, 0x43, 0x01, 0x92, 0x8E, 0xBB, 0xEE, 0x25, 0x69,
            0x78, 0x02
        ]
    );
    let win_id = tuid_from_u32s_windows(0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802);
    assert_eq!(
        win_id,
        [
            0x31, 0xFF, 0x31, 0xE8, 0xD5, 0xF2, 0x01, 0x43, 0x92, 0x8E, 0xBB, 0xEE, 0x25, 0x69,
            0x78, 0x02
        ]
    );
    assert_eq!(
        tuid_from_hex(&tuid_to_hex(&IID_ICOMPONENT)),
        Some(IID_ICOMPONENT)
    );
    assert_ne!(IID_FUNKNOWN, IID_ICOMPONENT);

    let linux_paths = default_vst3_search_paths_for_target("linux", None, None, Some("/home/bob"));
    assert_eq!(
        linux_paths,
        vec![
            PathBuf::from("/usr/lib/vst3"),
            PathBuf::from("/usr/local/lib/vst3"),
            PathBuf::from("/home/bob/.vst3"),
        ]
    );
    let mac_paths = default_vst3_search_paths_for_target("macos", None, None, Some("/Users/bob"));
    assert_eq!(
        mac_paths,
        vec![
            PathBuf::from("/Library/Audio/Plug-Ins/VST3"),
            PathBuf::from("/Users/bob/Library/Audio/Plug-Ins/VST3"),
        ]
    );
    let win_paths = default_vst3_search_paths_for_target(
        "windows",
        Some(r"C:\Program Files\Common Files"),
        Some(r"C:\Users\Bob\AppData\Local"),
        None,
    );
    assert_eq!(
        win_paths,
        vec![
            PathBuf::from(r"C:\Program Files\Common Files").join("VST3"),
            PathBuf::from(r"C:\Users\Bob\AppData\Local")
                .join("Programs")
                .join("Common")
                .join("VST3"),
        ]
    );
    assert!(!default_vst3_search_paths().is_empty());

    assert!(matches!(
        plugin_format_status(PluginFormat::Vst3),
        PluginFormatStatus::Supported {
            out_of_process: true,
            ..
        }
    ));
}

#[cfg(target_os = "linux")]
#[test]
fn real_vst3_cdylib_scanner_in_process_and_out_of_process_worker_with_midi_ipc_and_respawn() {
    let dir = TempDirGuard::new("real-e2e");
    let plugins_dir = dir.path().join("plugins");
    fs::create_dir_all(&plugins_dir).expect("create plugins dir");

    let bundle_path = build_test_vst3_bundle(&plugins_dir);
    let resolved_so = resolve_vst3_binary_path(&bundle_path);
    assert!(
        resolved_so.is_file(),
        "resolved .so must exist: {}",
        resolved_so.display()
    );

    // Discovery stops descending at .vst3 bundle dir and fingerprints the binary cleanly.
    let discovered = discover_vst3_candidates(&[plugins_dir.clone()]);
    assert_eq!(discovered, vec![bundle_path.clone()]);
    let fp = fingerprint_vst3_candidate(&bundle_path).expect("fingerprint vst3 bundle");
    assert!(fp.size_bytes > 0);
    assert_eq!(fp.blake3_hex.len(), 64);

    // (a) Out-of-process PluginScanner discovers, probes via --probe-vst3, and caches FORMAT_VST3.
    let cache_path = dir.path().join("vst3-scan.cache");
    let scan_cfg = ScannerConfig::only_paths(vec![plugins_dir.clone()])
        .with_cache_path(&cache_path)
        .with_probe_timeout(Duration::from_secs(5));
    let probe1 =
        OutOfProcessWorkerProbe::new(Duration::from_secs(5)).with_worker_binary(worker_bin());
    let mut scanner1 = PluginScanner::with_probe(scan_cfg.clone(), probe1).expect("init scanner1");
    let rep1 = scanner1.scan().expect("scan1");
    assert_eq!(rep1.discovered_candidates, 1);
    assert_eq!(rep1.probed_count, 1);
    assert_eq!(rep1.quarantined.len(), 0);
    assert_eq!(rep1.verified.len(), 1);
    let desc = rep1.verified[0].clone();
    assert_eq!(desc.format, PluginFormat::Vst3);
    assert_eq!(desc.name, "TestSynth");
    assert_eq!(desc.vendor, "PurloomCleanroom");
    assert_eq!(desc.version, "1.2.3");
    assert_eq!(desc.path, bundle_path);

    let reloaded_cache = PluginScanCache::load(&cache_path).expect("reload vst3 cache");
    assert_eq!(reloaded_cache.len(), 1);
    let probe2 =
        OutOfProcessWorkerProbe::new(Duration::from_secs(5)).with_worker_binary(worker_bin());
    let mut scanner2 = PluginScanner::with_probe(scan_cfg, probe2).expect("init scanner2");
    let rep2 = scanner2.scan().expect("scan2");
    assert_eq!(rep2.probed_count, 0);
    assert_eq!(rep2.cache_hits_verified, 1);
    assert_eq!(rep2.verified, rep1.verified);

    // (b) In-process Vst3Library + Vst3PluginInstance + Vst3HostBackend:
    // latency=48, split IConnectionPoint, NoteOn + param automation + state + echo suppression.
    let lib = std::sync::Arc::new(Vst3Library::load(&bundle_path).expect("load Vst3Library"));
    assert_eq!(lib.descriptors(&bundle_path).expect("descs").len(), 1);
    let mut direct_inst =
        purloom_plugin_host::Vst3PluginInstance::instantiate_from_library(lib, &desc, 48_000, 128)
            .expect("instantiate direct Vst3PluginInstance");
    assert!(!direct_inst.endpoint().single_component_effect);
    assert!(direct_inst.endpoint().connected);
    assert!(
        direct_inst.edit_guard().suppressed_echo_edits() >= 1,
        "initial setComponentState echo edit must be suppressed by Vst3EditGuard"
    );
    let direct_saved = direct_inst
        .save_opaque_state()
        .expect("save direct vst3 state");
    let echoes_before_load = direct_inst.edit_guard().suppressed_echo_edits();
    direct_inst
        .load_opaque_state(&direct_saved)
        .expect("load direct vst3 state");
    assert!(
        direct_inst.edit_guard().suppressed_echo_edits() > echoes_before_load,
        "load_opaque_state echo edit must be suppressed by Vst3EditGuard"
    );
    drop(direct_inst);

    let mut in_proc_backend = Vst3HostBackend::new();
    let scanned_in_proc = in_proc_backend.scan(&[plugins_dir]);
    assert_eq!(scanned_in_proc.len(), 1);
    let mut in_proc = in_proc_backend
        .instantiate(&desc, 48_000, 128)
        .expect("in-process instantiate TestSynth");
    assert_eq!(in_proc.latency_frames(), 48);

    let silence = [0.0_f32; 16];
    let mut out_l = [0.0_f32; 16];
    let mut out_r = [0.0_f32; 16];
    let note_on_and_param = [
        Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::NoteOn {
                channel: 0,
                key: 60,
                note_id: 1,
                velocity: 0.8,
            },
        },
        Event {
            sample_offset: 0,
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
    ];
    let param_mods = [ParamModEvent {
        sample_offset: 0,
        param_id: 0,
        cookie: 0,
        note_id: -1,
        port_index: 0,
        channel: 0,
        key: 0,
        amount: 0.25,
    }];
    in_proc
        .process(
            &[&silence, &silence],
            &mut [&mut out_l, &mut out_r],
            &note_on_and_param,
            &param_mods,
        )
        .expect("in-process vst3 process");
    // gain = 0.5 + 0.25 = 0.75, velocity = 0.8 => voice = +0.6 on L, -0.6 on R
    assert!(
        (out_l[0] - 0.6).abs() < 1e-4,
        "expected 0.6, got {}",
        out_l[0]
    );
    assert!(
        (out_r[0] + 0.6).abs() < 1e-4,
        "expected -0.6, got {}",
        out_r[0]
    );

    let saved_in_proc = in_proc.save_opaque_state().expect("save in-process state");
    let env = Vst3StateEnvelope::decode(&saved_in_proc).expect("decode Vst3StateEnvelope");
    assert_eq!(&env.component_state[0..4], b"TSYN");
    assert_eq!(&env.controller_state[0..4], b"TCTR");

    // Change gain to 0.1 and turn note off, then restore saved state.
    let note_off_and_low_gain = [
        Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::NoteOff {
                channel: 0,
                key: 60,
                note_id: 1,
                velocity: 0.0,
            },
        },
        Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::ParamValue {
                param_id: 0,
                cookie: 0,
                note_id: -1,
                port_index: 0,
                channel: 0,
                key: 0,
                value: 0.1,
            },
        },
    ];
    in_proc
        .process(
            &[&silence, &silence],
            &mut [&mut out_l, &mut out_r],
            &note_off_and_low_gain,
            &[],
        )
        .expect("note off process");
    assert!(out_l[0].abs() < 1e-6);

    in_proc
        .load_opaque_state(&saved_in_proc)
        .expect("restore in-process state");
    let unit_in = [1.0_f32; 16];
    in_proc
        .process(
            &[&unit_in, &unit_in],
            &mut [&mut out_l, &mut out_r],
            &[],
            &[],
        )
        .expect("process after restore");
    // Restored gain = 0.75 (and note_active was saved true, velocity reset to 0 on restore or 0.75 pass-through)
    assert!(
        (out_l[0] - 0.75).abs() < 1e-4,
        "expected restored gain 0.75, got {}",
        out_l[0]
    );
    drop(in_proc);

    // (c1) Out-of-process WorkerSupervisorBackend (WorkerBridgeInstance) with NoteOn + ParamValue IPC.
    let sup_cfg = SupervisorConfig::default()
        .with_worker_binary(worker_bin())
        .with_audio_format(48_000, 128)
        .with_process_timeout(Duration::from_secs(3))
        .with_bypass_policy(BypassOnFaultPolicy::CleanBypass);
    let mut worker_backend = WorkerSupervisorBackend::new(sup_cfg.clone());
    let mut bridged = worker_backend
        .instantiate(&desc, 48_000, 128)
        .expect("WorkerSupervisorBackend instantiate VST3");
    assert_eq!(bridged.latency_frames(), 48 + 128);

    let worker_events = [
        Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::NoteOn {
                channel: 0,
                key: 64,
                note_id: 2,
                velocity: 0.5,
            },
        },
        Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::ParamValue {
                param_id: 0,
                cookie: 0,
                note_id: -1,
                port_index: 0,
                channel: 0,
                key: 0,
                value: 0.8,
            },
        },
    ];
    let mut observed_synth = false;
    for attempt in 0..40 {
        out_l.fill(0.0);
        out_r.fill(0.0);
        let evs: &[Event] = if attempt == 0 { &worker_events } else { &[] };
        bridged
            .process(
                &[&silence, &silence],
                &mut [&mut out_l, &mut out_r],
                evs,
                &[],
            )
            .expect("bridged vst3 process");
        // gain 0.8 * velocity 0.5 = 0.4 on L, -0.4 on R
        if (out_l[0] - 0.4).abs() < 1e-4 && (out_r[0] + 0.4).abs() < 1e-4 {
            observed_synth = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        observed_synth,
        "WorkerBridgeInstance must deliver MIDI NoteOn + ParamValue across IPC and render 0.4/-0.4; got L={} R={}",
        out_l[0],
        out_r[0]
    );
    drop(bridged);

    // (c2) Direct PluginWorkerSupervisor with Vst3StateEnvelope roundtrip across real crash + respawn!
    let mut sup = PluginWorkerSupervisor::spawn(
        sup_cfg,
        WorkerPluginSpec::Vst3 {
            path: bundle_path,
            stable_id: desc.stable_id,
        },
    )
    .expect("spawn VST3 supervisor");
    assert_eq!(sup.generation(), WorkerGeneration(1));
    assert_eq!(sup.latency_samples(), 48);
    assert_eq!(sup.query_latency().expect("query latency"), 48);

    // Send NoteOn + ParamValue (gain=0.9, velocity=0.5 => voice=0.45) via PluginInstance::process.
    let sup_events = [
        Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::NoteOn {
                channel: 0,
                key: 67,
                note_id: 3,
                velocity: 0.5,
            },
        },
        Event {
            sample_offset: 0,
            flags: 0,
            kind: EventKind::ParamValue {
                param_id: 0,
                cookie: 0,
                note_id: -1,
                port_index: 0,
                channel: 0,
                key: 0,
                value: 0.9,
            },
        },
    ];
    PluginInstance::process(
        &mut sup,
        &[&silence, &silence],
        &mut [&mut out_l, &mut out_r],
        &sup_events,
        &[],
    )
    .expect("supervisor vst3 process");
    assert!(
        (out_l[0] - 0.45).abs() < 1e-4,
        "expected 0.45, got {}",
        out_l[0]
    );
    assert!(
        (out_r[0] + 0.45).abs() < 1e-4,
        "expected -0.45, got {}",
        out_r[0]
    );

    let worker_saved = sup.save_state().expect("save worker vst3 state");
    let worker_env = Vst3StateEnvelope::decode(&worker_saved).expect("decode worker vst3 envelope");
    assert_eq!(&worker_env.component_state[0..4], b"TSYN");
    assert_eq!(&worker_env.controller_state[0..4], b"TCTR");

    // Force-kill the worker OS subprocess to simulate a real crash.
    let pid = sup.child_pid().expect("worker pid");
    let kill_status = Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status()
        .expect("kill worker pid");
    assert!(kill_status.success());
    thread::sleep(Duration::from_millis(30));

    let mut crashed_out = [0.0_f32; 8];
    let crash_in = [0.25_f32, -0.25, 0.5, -0.5, 0.25, -0.25, 0.5, -0.5];
    let crash_outcome = sup.process_stereo_block(&crash_in, &mut crashed_out, &[]);
    assert_eq!(crash_outcome.status, PluginStatus::Crashed);
    assert!(crash_outcome.bypassed);
    assert_eq!(crashed_out, crash_in);

    // Respawn: automatically increments generation and restores saved Vst3StateEnvelope!
    let gen2 = sup.respawn().expect("respawn VST3 worker");
    assert_eq!(gen2, WorkerGeneration(2));
    assert_eq!(sup.latency_samples(), 48);

    // Verify restored gain (0.9) is active on the freshly respawned VST3 worker!
    let mut recovered_l = [0.0_f32; 16];
    let mut recovered_r = [0.0_f32; 16];
    PluginInstance::process(
        &mut sup,
        &[&unit_in, &unit_in],
        &mut [&mut recovered_l, &mut recovered_r],
        &[],
        &[],
    )
    .expect("process after crash respawn");
    assert!(
        (recovered_l[0] - 0.9).abs() < 1e-4,
        "expected restored gain 0.9 after crash respawn, got {}",
        recovered_l[0]
    );
    sup.shutdown();
}
