use std::ffi::{c_char, c_void};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use libloading::Library;

use crate::scanner::discover_vst3_candidates;
use crate::types::{
    sort_descriptors, Event, ParamModEvent, PluginDescriptor, PluginError, PluginFormat,
    PluginHostBackend, PluginId, PluginInstance, RawWindowHandle,
};
use crate::vst3::abi::{
    tuid_from_hex, tuid_to_hex, AudioBusBuffers, AudioBusBuffersData, BusDirection, BusInfo,
    FUnknown, HostApplication, HostBStream, HostComponentHandler, HostEventList, HostHandlerState,
    HostParameterChanges, IAudioProcessor, IComponent, IConnectionPoint, IEditController,
    IPluginFactory, IPluginFactory2, IPluginFactory3, MediaType, PClassInfo, PClassInfo2,
    PFactoryInfo, ProcessContext, ProcessData, ProcessSetup, Tuid, IID_IAUDIO_PROCESSOR,
    IID_ICOMPONENT, IID_ICONNECTION_POINT, IID_IEDIT_CONTROLLER, IID_IPLUGIN_FACTORY2,
    IID_IPLUGIN_FACTORY3, K_AUDIO, K_EVENT, K_INPUT, K_MAIN, K_NOT_IMPLEMENTED, K_OUTPUT,
    K_REALTIME, K_RESULT_FALSE, K_RESULT_OK, K_SAMPLE_32, SPEAKER_ARR_STEREO,
    VST3_AUDIO_MODULE_CLASS,
};
use crate::vst3::{
    merge_vst3_param_points, restore_vst3_state, Vst3EditGuard, Vst3Endpoint, Vst3StateEnvelope,
    Vst3StateTarget,
};

type Vst3ExitFn = unsafe extern "C" fn() -> bool;
type GetPluginFactoryFn = unsafe extern "C" fn() -> *mut IPluginFactory;

#[must_use]
pub fn resolve_vst3_binary_path(path: &Path) -> PathBuf {
    resolve_vst3_binary_path_for_target(path, std::env::consts::OS, std::env::consts::ARCH)
}

#[must_use]
pub fn resolve_vst3_binary_path_for_target(
    path: &Path,
    target_os: &str,
    target_arch: &str,
) -> PathBuf {
    if !path.is_dir() {
        return path.to_path_buf();
    }
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return path.to_path_buf();
    };

    match target_os {
        "macos" => {
            let mac_dir = path.join("Contents").join("MacOS");
            let exact = mac_dir.join(stem);
            if exact.is_file() {
                return exact;
            }
            if let Some(found) = first_file_with_ext(&mac_dir, None) {
                return found;
            }
            exact
        }
        "windows" => {
            let win_arch = match target_arch {
                "aarch64" => "arm64-win",
                "x86" => "x86-win",
                _ => "x86_64-win",
            };
            let win_dir = path.join("Contents").join(win_arch);
            let exact = win_dir.join(format!("{stem}.vst3"));
            if exact.is_file() {
                return exact;
            }
            if let Some(found) = first_file_with_ext(&win_dir, Some("vst3"))
                .or_else(|| first_file_with_ext(&win_dir, Some("dll")))
            {
                return found;
            }
            exact
        }
        _ => {
            let linux_arch = format!("{target_arch}-linux");
            let linux_dir = path.join("Contents").join(linux_arch);
            let exact = linux_dir.join(format!("{stem}.so"));
            if exact.is_file() {
                return exact;
            }
            if let Some(found) = first_file_with_ext(&linux_dir, Some("so")) {
                return found;
            }
            exact
        }
    }
}

fn first_file_with_ext(dir: &Path, ext: Option<&str>) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|p| p.is_file())
        .filter(|p| match ext {
            Some(want) => p
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case(want)),
            None => true,
        })
        .collect();
    paths.sort();
    paths.into_iter().next()
}

fn fixed_ascii_to_string(buf: &[c_char]) -> String {
    // SAFETY: Reinterpreting `[c_char]` bytes as `[u8]` of identical length for UTF-8 decoding.
    let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), buf.len()) };
    let len = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..len]).trim().to_owned()
}

unsafe fn com_release(ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    let unknown = ptr.cast::<FUnknown>();
    // SAFETY: Caller passes a valid COM object whose first field is a non-null `FUnknownVtbl` pointer.
    let vtbl = unsafe { (*unknown).vtbl };
    if !vtbl.is_null() {
        // SAFETY: `ptr` is a live COM object implementing `FUnknown::release`.
        unsafe { ((*vtbl).release)(ptr) };
    }
}

unsafe fn com_query_interface(ptr: *mut c_void, iid: &Tuid) -> Option<*mut c_void> {
    if ptr.is_null() {
        return None;
    }
    let unknown = ptr.cast::<FUnknown>();
    // SAFETY: Caller passes a valid COM object whose first field is a non-null `FUnknownVtbl` pointer.
    let vtbl = unsafe { (*unknown).vtbl };
    if vtbl.is_null() {
        return None;
    }
    let mut out = std::ptr::null_mut();
    // SAFETY: `ptr` is a live COM object, `iid` is a valid 16-byte Tuid, and `out` is a valid out-pointer.
    let res = unsafe { ((*vtbl).query_interface)(ptr, iid as *const Tuid, &mut out) };
    if res == K_RESULT_OK && !out.is_null() {
        Some(out)
    } else {
        None
    }
}

#[cfg(target_os = "macos")]
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFURLCreateFromFileSystemRepresentation(
        allocator: *const c_void,
        bytes: *const u8,
        length: isize,
        is_directory: u8,
    ) -> *mut c_void;
    fn CFBundleCreate(allocator: *const c_void, url: *const c_void) -> *mut c_void;
    fn CFRelease(object: *const c_void);
}

#[cfg(target_os = "macos")]
struct MacBundle(*mut c_void);

#[cfg(target_os = "macos")]
impl MacBundle {
    fn from_binary(binary: &Path) -> Result<Self, PluginError> {
        use std::os::unix::ffi::OsStrExt;
        let invalid =
            || PluginError::LoadFailed(format!("Invalid VST3 bundle: {}", binary.display()));
        let root = binary
            .parent()
            .filter(|dir| dir.ends_with("Contents/MacOS"))
            .and_then(Path::parent)
            .and_then(Path::parent)
            .ok_or_else(invalid)?;
        let root = fs::canonicalize(root).map_err(|_| invalid())?;
        let bytes = root.as_os_str().as_bytes();
        // SAFETY: The path bytes are live for the call. The create rule gives us one URL reference.
        let url = unsafe {
            CFURLCreateFromFileSystemRepresentation(
                std::ptr::null(),
                bytes.as_ptr(),
                bytes.len() as isize,
                1,
            )
        };
        if url.is_null() {
            return Err(invalid());
        }
        // SAFETY: CFBundleCreate borrows the live URL and returns a separately owned bundle.
        let bundle = unsafe {
            let bundle = CFBundleCreate(std::ptr::null(), url);
            CFRelease(url);
            bundle
        };
        if bundle.is_null() {
            return Err(invalid());
        }
        Ok(Self(bundle))
    }
}

#[cfg(target_os = "macos")]
impl Drop for MacBundle {
    fn drop(&mut self) {
        // SAFETY: Release exactly the reference returned by CFBundleCreate.
        unsafe { CFRelease(self.0) };
    }
}

pub struct Vst3Library {
    factory: *mut IPluginFactory,
    exit_fn: Option<Vst3ExitFn>,
    _library: Option<Library>,
    #[cfg(target_os = "macos")]
    _bundle: Option<MacBundle>,
}

// SAFETY: Vst3Library owns the loaded module handle and immutable factory pointer; teardown runs once on Drop.
unsafe impl Send for Vst3Library {}

// SAFETY: Vst3Library only exposes thread-safe factory queries; module teardown runs once on final Drop.
unsafe impl Sync for Vst3Library {}

impl Vst3Library {
    pub fn load(path: &Path) -> Result<Self, PluginError> {
        let binary_path = resolve_vst3_binary_path(path);
        // SAFETY: Dynamic library loading of a user-selected VST3 module at control-thread boundary.
        let library = unsafe { Library::new(&binary_path) }
            .map_err(|err| PluginError::LoadFailed(format!("{}: {err}", binary_path.display())))?;

        #[cfg(target_os = "linux")]
        let (library, handle) = {
            use libloading::os::unix::Library as UnixLibrary;
            let handle = UnixLibrary::from(library).into_raw();
            // SAFETY: Transfer the same dlopen reference back to its sole owner before calling the plugin.
            let library = Library::from(unsafe { UnixLibrary::from_raw(handle) });
            (library, handle)
        };
        #[cfg(target_os = "macos")]
        let mut bundle = None;
        let exit_fn = Self::run_platform_module_entry(
            &library,
            &binary_path,
            #[cfg(target_os = "linux")]
            handle,
            #[cfg(target_os = "macos")]
            &mut bundle,
        )?;

        // SAFETY: VST3 modules export `GetPluginFactory` returning an owned `IPluginFactory*`.
        let get_factory_sym = unsafe { library.get::<GetPluginFactoryFn>(b"GetPluginFactory\0") };
        let Ok(get_factory) = get_factory_sym else {
            if let Some(exit) = exit_fn {
                // SAFETY: Calling matched platform exit symbol before unloading library on error.
                unsafe { exit() };
            }
            return Err(PluginError::SymbolMissing("GetPluginFactory"));
        };
        let get_factory_fn = *get_factory;
        // SAFETY: Calling `GetPluginFactory` after module initialization per VST3 ABI.
        let factory = unsafe { get_factory_fn() };
        if factory.is_null() {
            if let Some(exit) = exit_fn {
                // SAFETY: Calling matched platform exit symbol before unloading library on null factory.
                unsafe { exit() };
            }
            return Err(PluginError::InitFailed(format!(
                "GetPluginFactory returned null for {}",
                binary_path.display()
            )));
        }

        Ok(Self {
            factory,
            exit_fn,
            _library: Some(library),
            #[cfg(target_os = "macos")]
            _bundle: bundle,
        })
    }

    /// Creates a `Vst3Library` wrapping an already-created in-memory `IPluginFactory` for testing.
    ///
    /// # Safety
    /// `factory` must be a valid, owned `IPluginFactory` pointer with refcount >= 1 that stays
    /// valid until `Vst3Library` is dropped.
    pub unsafe fn from_raw_factory(factory: *mut IPluginFactory) -> Result<Self, PluginError> {
        if factory.is_null() {
            return Err(PluginError::SymbolMissing("GetPluginFactory"));
        }
        Ok(Self {
            factory,
            exit_fn: None,
            _library: None,
            #[cfg(target_os = "macos")]
            _bundle: None,
        })
    }

    #[cfg(target_os = "linux")]
    fn run_platform_module_entry(
        library: &Library,
        binary_path: &Path,
        handle: *mut c_void,
    ) -> Result<Option<Vst3ExitFn>, PluginError> {
        type ModuleEntryFn = unsafe extern "C" fn(*mut c_void) -> bool;
        // SAFETY: Looking up optional Linux VST3 `ModuleEntry` symbol in loaded library.
        if let Ok(entry_sym) = unsafe { library.get::<ModuleEntryFn>(b"ModuleEntry\0") } {
            let entry_fn = *entry_sym;
            // SAFETY: `handle` is the live dlopen handle owned by `library` until after `ModuleExit`.
            let ok = unsafe { entry_fn(handle) };
            if !ok {
                return Err(PluginError::InitFailed(format!(
                    "VST3 ModuleEntry returned false for {}",
                    binary_path.display()
                )));
            }
            // SAFETY: Looking up optional matched Linux VST3 `ModuleExit` symbol.
            let exit_fn = unsafe { library.get::<Vst3ExitFn>(b"ModuleExit\0") }
                .ok()
                .map(|sym| *sym);
            return Ok(exit_fn);
        }
        Ok(None)
    }

    #[cfg(target_os = "macos")]
    fn run_platform_module_entry(
        library: &Library,
        binary_path: &Path,
        bundle: &mut Option<MacBundle>,
    ) -> Result<Option<Vst3ExitFn>, PluginError> {
        type BundleEntryFn = unsafe extern "C" fn(*mut c_void) -> bool;
        // SAFETY: Looking up optional macOS VST3 `bundleEntry` symbol in loaded library.
        if let Ok(entry_sym) = unsafe { library.get::<BundleEntryFn>(b"bundleEntry\0") } {
            let entry_fn = *entry_sym;
            let owner = bundle.insert(MacBundle::from_binary(binary_path)?);
            // SAFETY: The CFBundleRef stays owned by the library until after `bundleExit`.
            let ok = unsafe { entry_fn(owner.0) };
            if !ok {
                return Err(PluginError::InitFailed(format!(
                    "VST3 bundleEntry returned false for {}",
                    binary_path.display()
                )));
            }
            // SAFETY: Looking up optional matched macOS VST3 `bundleExit` symbol.
            let exit_fn = unsafe { library.get::<Vst3ExitFn>(b"bundleExit\0") }
                .ok()
                .map(|sym| *sym);
            return Ok(exit_fn);
        }
        Ok(None)
    }

    #[cfg(windows)]
    fn run_platform_module_entry(
        library: &Library,
        binary_path: &Path,
    ) -> Result<Option<Vst3ExitFn>, PluginError> {
        type InitDllFn = unsafe extern "C" fn() -> bool;
        // SAFETY: Looking up optional Windows VST3 `InitDll` symbol in loaded library.
        if let Ok(entry_sym) = unsafe { library.get::<InitDllFn>(b"InitDll\0") } {
            let entry_fn = *entry_sym;
            // SAFETY: Invoking `InitDll` once after loading Windows DLL.
            let ok = unsafe { entry_fn() };
            if !ok {
                return Err(PluginError::InitFailed(format!(
                    "VST3 InitDll returned false for {}",
                    binary_path.display()
                )));
            }
            // SAFETY: Looking up optional matched Windows VST3 `ExitDll` symbol.
            let exit_fn = unsafe { library.get::<Vst3ExitFn>(b"ExitDll\0") }
                .ok()
                .map(|sym| *sym);
            return Ok(exit_fn);
        }
        Ok(None)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    fn run_platform_module_entry(
        _library: &Library,
        _binary_path: &Path,
    ) -> Result<Option<Vst3ExitFn>, PluginError> {
        Ok(None)
    }

    #[must_use]
    pub fn factory(&self) -> *mut IPluginFactory {
        self.factory
    }

    pub fn descriptors(&self, source_path: &Path) -> Result<Vec<PluginDescriptor>, PluginError> {
        if self.factory.is_null() {
            return Err(PluginError::SymbolMissing("GetPluginFactory"));
        }
        // SAFETY: `self.factory` is a valid non-null `IPluginFactory` for the lifetime of `self`.
        let vtbl = unsafe { (*self.factory).vtbl };
        if vtbl.is_null() {
            return Err(PluginError::InvalidFormat(
                "VST3 IPluginFactory has null vtable".to_owned(),
            ));
        }

        let mut factory_info = PFactoryInfo::default();
        // SAFETY: `self.factory` and `factory_info` are valid pointers per VST3 ABI.
        let factory_vendor = if unsafe {
            ((*vtbl).get_factory_info)(self.factory.cast::<c_void>(), &mut factory_info)
        } == K_RESULT_OK
        {
            fixed_ascii_to_string(&factory_info.vendor)
        } else {
            String::new()
        };

        // SAFETY: Querying optional `IPluginFactory2` interface on `self.factory`.
        let factory2 = unsafe {
            com_query_interface(self.factory.cast::<c_void>(), &IID_IPLUGIN_FACTORY2)
                .map(|p| p.cast::<IPluginFactory2>())
        };

        // SAFETY: Calling `IPluginFactory::count_classes` on valid factory.
        let count = unsafe { ((*vtbl).count_classes)(self.factory.cast::<c_void>()) };
        let mut out = Vec::new();

        for idx in 0..count.max(0) {
            let mut cid = [0_u8; 16];
            let mut category = String::new();
            let mut name = String::new();
            let mut vendor = String::new();
            let mut version = String::new();
            let mut sub_categories = String::new();

            let mut got_info = false;
            if let Some(f2) = factory2 {
                // SAFETY: `f2` is a non-null `IPluginFactory2` obtained from `query_interface`.
                let f2_vtbl = unsafe { (*f2).vtbl };
                if !f2_vtbl.is_null() {
                    let mut info2 = PClassInfo2::default();
                    // SAFETY: Calling `IPluginFactory2::get_class_info2` with bounded index.
                    if unsafe { ((*f2_vtbl).get_class_info2)(f2.cast::<c_void>(), idx, &mut info2) }
                        == K_RESULT_OK
                    {
                        cid = info2.cid;
                        category = fixed_ascii_to_string(&info2.category);
                        name = fixed_ascii_to_string(&info2.name);
                        vendor = fixed_ascii_to_string(&info2.vendor);
                        version = fixed_ascii_to_string(&info2.version);
                        sub_categories = fixed_ascii_to_string(&info2.sub_categories);
                        got_info = true;
                    }
                }
            }

            if !got_info {
                let mut info = PClassInfo::default();
                // SAFETY: Calling `IPluginFactory::get_class_info` with bounded index.
                if unsafe {
                    ((*vtbl).get_class_info)(self.factory.cast::<c_void>(), idx, &mut info)
                } == K_RESULT_OK
                {
                    cid = info.cid;
                    category = fixed_ascii_to_string(&info.category);
                    name = fixed_ascii_to_string(&info.name);
                    got_info = true;
                }
            }

            if !got_info || category != VST3_AUDIO_MODULE_CLASS {
                continue;
            }

            let stable_id = tuid_to_hex(&cid);
            let hash = blake3::hash(stable_id.as_bytes());
            let mut id_bytes = [0_u8; 8];
            id_bytes.copy_from_slice(&hash.as_bytes()[..8]);

            if vendor.is_empty() {
                vendor = if factory_vendor.is_empty() {
                    "Unknown".to_owned()
                } else {
                    factory_vendor.clone()
                };
            }
            if name.is_empty() {
                name = "Unnamed VST3".to_owned();
            }
            if version.is_empty() {
                version = "0.0.0".to_owned();
            }
            let supports_note_input = sub_categories.is_empty()
                || sub_categories.contains("Instrument")
                || sub_categories.contains("Synth")
                || sub_categories.contains("Sampler")
                || sub_categories.contains("Fx");

            out.push(PluginDescriptor {
                id: PluginId(u64::from_le_bytes(id_bytes)),
                stable_id,
                name,
                vendor,
                version,
                format: PluginFormat::Vst3,
                path: source_path.to_path_buf(),
                audio_inputs: 2,
                audio_outputs: 2,
                supports_note_input,
                supports_param_mod: true,
                has_gui: true,
                default_latency_frames: 0,
            });
        }

        if let Some(f2) = factory2 {
            // SAFETY: Releasing temporary `IPluginFactory2` reference obtained above.
            unsafe { com_release(f2.cast::<c_void>()) };
        }

        sort_descriptors(&mut out);
        Ok(out)
    }

    fn resolve_component_cid(&self, stable_id: &str) -> Result<Tuid, PluginError> {
        if let Some(cid) = tuid_from_hex(stable_id) {
            return Ok(cid);
        }
        let descs = self.descriptors(Path::new(""))?;
        let chosen = if stable_id.is_empty() {
            descs.first()
        } else {
            descs
                .iter()
                .find(|d| d.stable_id == stable_id || d.name == stable_id)
        }
        .ok_or_else(|| {
            PluginError::LoadFailed(format!("no VST3 Audio Module Class matching '{stable_id}'"))
        })?;
        tuid_from_hex(&chosen.stable_id).ok_or_else(|| {
            PluginError::InvalidFormat(format!("invalid VST3 class TUID '{}'", chosen.stable_id))
        })
    }
}

impl Drop for Vst3Library {
    fn drop(&mut self) {
        if !self.factory.is_null() {
            // SAFETY: Releasing owned `IPluginFactory` reference prior to calling module exit.
            unsafe { com_release(self.factory.cast::<c_void>()) };
            self.factory = std::ptr::null_mut();
        }
        if let Some(exit_fn) = self.exit_fn.take() {
            // SAFETY: Calling module exit symbol once while the dynamic library is still loaded.
            unsafe { exit_fn() };
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Activation {
    Inactive,
    Active,
    Processing,
}

pub struct Vst3PluginInstance {
    component: *mut IComponent,
    processor: *mut IAudioProcessor,
    controller: Option<*mut IEditController>,
    connection: Option<(*mut IConnectionPoint, *mut IConnectionPoint)>,
    component_has_state: bool,
    controller_has_state: bool,
    host_app: *mut HostApplication,
    handler: *mut HostComponentHandler,
    handler_state: Arc<HostHandlerState>,
    edit_guard: Vst3EditGuard,
    endpoint: Vst3Endpoint,
    active_buses: Vec<(MediaType, BusDirection)>,
    activation: Activation,
    max_frames: usize,
    cached_latency_frames: AtomicU32,
    in_ch_l: Vec<f32>,
    in_ch_r: Vec<f32>,
    out_ch_l: Vec<f32>,
    out_ch_r: Vec<f32>,
    in_param_changes: Box<HostParameterChanges>,
    out_param_changes: Box<HostParameterChanges>,
    in_event_list: Box<HostEventList>,
    out_event_list: Box<HostEventList>,
    process_context: ProcessContext,
    library: Arc<Vst3Library>,
}

// SAFETY: Vst3PluginInstance has unique ownership of its COM interfaces and host objects,
// and all audio/state mutations occur through `&mut self`.
unsafe impl Send for Vst3PluginInstance {}

struct RawVst3StateTarget {
    component: *mut IComponent,
    controller: Option<*mut IEditController>,
    handler_state: Arc<HostHandlerState>,
}

impl RawVst3StateTarget {
    fn required_controller(&self) -> Result<*mut IEditController, PluginError> {
        self.controller.ok_or_else(|| {
            PluginError::StateLoadFailed(
                "VST3 controller state requires an IEditController".to_owned(),
            )
        })
    }

    fn drain_into_guard(&self, guard: &mut Vst3EditGuard) {
        for (event, on_main) in self.handler_state.drain_edits() {
            let _ = guard.record_edit(event, on_main);
        }
        let flags = self.handler_state.take_restart_flags();
        if flags != 0 {
            guard.queue_restart_component(flags);
        }
    }
}

impl Vst3StateTarget for RawVst3StateTarget {
    fn set_component_state(
        &mut self,
        bytes: &[u8],
        guard: &mut Vst3EditGuard,
    ) -> Result<(), PluginError> {
        let mut stream = HostBStream::from_bytes(bytes);
        // SAFETY: `self.component` is a live `IComponent` and `stream` stays alive for the call.
        let res = unsafe {
            let vtbl = (*self.component).vtbl;
            ((*vtbl).set_state)(self.component.cast::<c_void>(), stream.as_mut_void())
        };
        self.drain_into_guard(guard);
        if res == K_RESULT_OK || (res == K_NOT_IMPLEMENTED && bytes.is_empty()) {
            Ok(())
        } else {
            Err(PluginError::StateLoadFailed(format!(
                "IComponent::setState failed with tresult={res}"
            )))
        }
    }

    fn set_controller_component_state(
        &mut self,
        bytes: &[u8],
        guard: &mut Vst3EditGuard,
    ) -> Result<(), PluginError> {
        let Some(ctrl) = self.controller else {
            return Ok(());
        };
        let mut stream = HostBStream::from_bytes(bytes);
        // SAFETY: `ctrl` is a live `IEditController` and `stream` stays alive for the call.
        let res = unsafe {
            let vtbl = (*ctrl).vtbl;
            ((*vtbl).set_component_state)(ctrl.cast::<c_void>(), stream.as_mut_void())
        };
        self.drain_into_guard(guard);
        if res == K_RESULT_OK || res == K_NOT_IMPLEMENTED {
            Ok(())
        } else {
            Err(PluginError::StateLoadFailed(format!(
                "IEditController::setComponentState failed with tresult={res}"
            )))
        }
    }

    fn set_controller_state(
        &mut self,
        bytes: &[u8],
        guard: &mut Vst3EditGuard,
    ) -> Result<(), PluginError> {
        let ctrl = self.required_controller()?;
        let mut stream = HostBStream::from_bytes(bytes);
        // SAFETY: `ctrl` is a live `IEditController` and `stream` stays alive for the call.
        let res = unsafe {
            let vtbl = (*ctrl).vtbl;
            ((*vtbl).set_state)(ctrl.cast::<c_void>(), stream.as_mut_void())
        };
        self.drain_into_guard(guard);
        if res == K_RESULT_OK {
            Ok(())
        } else {
            Err(PluginError::StateLoadFailed(format!(
                "IEditController::setState failed with tresult={res}"
            )))
        }
    }
}

impl Vst3PluginInstance {
    pub fn instantiate_from_library(
        library: Arc<Vst3Library>,
        desc: &PluginDescriptor,
        rate: u32,
        max_frames: u32,
    ) -> Result<Self, PluginError> {
        if rate == 0 || max_frames == 0 {
            return Err(PluginError::ActivationFailed {
                rate,
                min_frames: 1,
                max_frames,
                reason: "sample rate and max_frames must be non-zero".to_owned(),
            });
        }

        let comp_cid = library.resolve_component_cid(&desc.stable_id)?;
        let factory = library.factory();
        if factory.is_null() {
            return Err(PluginError::SymbolMissing("GetPluginFactory"));
        }
        // SAFETY: `factory` is valid for the lifetime of `library`.
        let factory_vtbl = unsafe { (*factory).vtbl };
        if factory_vtbl.is_null() {
            return Err(PluginError::InvalidFormat(
                "VST3 IPluginFactory vtable is null".to_owned(),
            ));
        }

        let host_app = HostApplication::new_raw();
        let handler_state = Arc::new(HostHandlerState::new());
        let handler = HostComponentHandler::new_raw(Arc::clone(&handler_state));

        // Optional IPluginFactory3::setHostContext.
        // SAFETY: Querying optional `IPluginFactory3` on live `factory`.
        let f3_opt =
            unsafe { com_query_interface(factory.cast::<c_void>(), &IID_IPLUGIN_FACTORY3) };
        if let Some(f3_raw) = f3_opt {
            let f3 = f3_raw.cast::<IPluginFactory3>();
            // SAFETY: `f3` is a valid `IPluginFactory3` and `host_app` is a valid `IHostApplication`.
            unsafe {
                let f3_vtbl = (*f3).vtbl;
                if !f3_vtbl.is_null() {
                    let _ = ((*f3_vtbl).set_host_context)(f3_raw, host_app.cast::<c_void>());
                }
                com_release(f3_raw);
            }
        }

        // Create IComponent.
        let mut comp_raw = std::ptr::null_mut();
        // SAFETY: Passing 16-byte TUID pointers cast to `FidString` per VST3 `createInstance` ABI.
        let create_res = unsafe {
            ((*factory_vtbl).create_instance)(
                factory.cast::<c_void>(),
                comp_cid.as_ptr().cast::<c_char>(),
                IID_ICOMPONENT.as_ptr().cast::<c_char>(),
                &mut comp_raw,
            )
        };
        if create_res != K_RESULT_OK || comp_raw.is_null() {
            // SAFETY: Releasing host COM objects on instantiation failure.
            unsafe {
                com_release(handler.cast::<c_void>());
                com_release(host_app.cast::<c_void>());
            }
            return Err(PluginError::InitFailed(format!(
                "IPluginFactory::createInstance failed for {} (tresult={create_res})",
                desc.stable_id
            )));
        }
        let component = comp_raw.cast::<IComponent>();

        // Initialize IComponent.
        // SAFETY: `component` is a newly created live `IComponent`.
        let init_res =
            unsafe { ((*(*component).vtbl).base.initialize)(comp_raw, host_app.cast::<c_void>()) };
        if init_res != K_RESULT_OK {
            // SAFETY: Releasing uninitialized component and host COM objects on failure.
            unsafe {
                com_release(comp_raw);
                com_release(handler.cast::<c_void>());
                com_release(host_app.cast::<c_void>());
            }
            return Err(PluginError::InitFailed(format!(
                "IComponent::initialize failed (tresult={init_res})"
            )));
        }

        // Query IAudioProcessor.
        // SAFETY: Querying `IAudioProcessor` on initialized `component`.
        let proc_raw_opt = unsafe { com_query_interface(comp_raw, &IID_IAUDIO_PROCESSOR) };
        let Some(proc_raw) = proc_raw_opt else {
            // SAFETY: Terminating and releasing initialized component on missing processor interface.
            unsafe {
                let _ = ((*(*component).vtbl).base.terminate)(comp_raw);
                com_release(comp_raw);
                com_release(handler.cast::<c_void>());
                com_release(host_app.cast::<c_void>());
            }
            return Err(PluginError::InitFailed(
                "VST3 component does not implement IAudioProcessor".to_owned(),
            ));
        };
        let processor = proc_raw.cast::<IAudioProcessor>();

        let frames = max_frames as usize;
        let mut instance = Self {
            component,
            processor,
            controller: None,
            connection: None,
            component_has_state: false,
            controller_has_state: false,
            host_app,
            handler,
            handler_state,
            edit_guard: Vst3EditGuard::new(),
            endpoint: Vst3Endpoint::new(tuid_to_hex(&comp_cid), None, false),
            active_buses: Vec::with_capacity(3),
            activation: Activation::Inactive,
            max_frames: frames,
            cached_latency_frames: AtomicU32::new(0),
            in_ch_l: vec![0.0; frames],
            in_ch_r: vec![0.0; frames],
            out_ch_l: vec![0.0; frames],
            out_ch_r: vec![0.0; frames],
            in_param_changes: HostParameterChanges::new(),
            out_param_changes: HostParameterChanges::new(),
            in_event_list: HostEventList::new(),
            out_event_list: HostEventList::new(),
            process_context: ProcessContext::new(f64::from(rate)),
            library,
        };
        instance.attach_controller()?;
        instance.activate(rate, max_frames)?;
        Ok(instance)
    }

    fn attach_controller(&mut self) -> Result<(), PluginError> {
        let comp = self.component.cast::<c_void>();
        // SAFETY: The instance owns the initialized component and its factory.
        let single = unsafe { com_query_interface(comp, &IID_IEDIT_CONTROLLER) };
        let ctrl_raw = if let Some(ctrl) = single {
            self.endpoint.single_component_effect = true;
            ctrl
        } else {
            let mut cid = [0; 16];
            // SAFETY: `cid` is a writable TUID and `comp` is a live IComponent.
            let result =
                unsafe { ((*(*self.component).vtbl).get_controller_class_id)(comp, &mut cid) };
            if result == K_RESULT_FALSE || result == K_NOT_IMPLEMENTED {
                return Ok(());
            }
            if result != K_RESULT_OK || cid == [0; 16] {
                return Err(PluginError::InitFailed(format!(
                    "IComponent::getControllerClassId failed (tresult={result})"
                )));
            }
            let mut ctrl = std::ptr::null_mut();
            let factory = self.library.factory();
            // SAFETY: The instance owns `factory`, both TUIDs and the out-pointer are live.
            let result = unsafe {
                ((*(*factory).vtbl).create_instance)(
                    factory.cast(),
                    cid.as_ptr().cast(),
                    IID_IEDIT_CONTROLLER.as_ptr().cast(),
                    &mut ctrl,
                )
            };
            if result != K_RESULT_OK || ctrl.is_null() {
                return Err(PluginError::InitFailed(format!(
                    "IPluginFactory::createInstance(IEditController) failed (tresult={result})"
                )));
            }
            // SAFETY: `ctrl` is the newly created separate controller, `host_app` remains live.
            let result = unsafe {
                ((*(*ctrl.cast::<IEditController>()).vtbl).base.initialize)(
                    ctrl,
                    self.host_app.cast(),
                )
            };
            if result != K_RESULT_OK {
                // SAFETY: Initialization failed, so only release the factory reference.
                unsafe { com_release(ctrl) };
                return Err(PluginError::InitFailed(format!(
                    "IEditController::initialize failed (tresult={result})"
                )));
            }
            self.endpoint.controller_id = Some(tuid_to_hex(&cid));
            ctrl
        };
        let ctrl = ctrl_raw.cast::<IEditController>();
        // SAFETY: Both the initialized controller and the handler remain live until teardown.
        let result =
            unsafe { ((*(*ctrl).vtbl).set_component_handler)(ctrl_raw, self.handler.cast()) };
        if result != K_RESULT_OK {
            // SAFETY: A separate controller owns its initialization, an embedded one only a query reference.
            unsafe {
                if !self.endpoint.single_component_effect {
                    ((*(*ctrl).vtbl).base.terminate)(ctrl_raw);
                }
                com_release(ctrl_raw);
            }
            return Err(PluginError::InitFailed(format!(
                "IEditController::setComponentHandler failed (tresult={result})"
            )));
        }
        self.controller = Some(ctrl);
        if self.endpoint.single_component_effect {
            self.endpoint.connect()?;
        } else {
            self.connect_pair(ctrl_raw)?;
        }

        let mut stream = HostBStream::new_empty();
        // SAFETY: The component borrows the writable stream for this call.
        let result = unsafe { ((*(*self.component).vtbl).get_state)(comp, stream.as_mut_void()) };
        if result == K_RESULT_OK && !stream.bytes().is_empty() {
            stream.rewind();
            self.edit_guard.set_restoring(true);
            // SAFETY: The controller borrows the rewound component stream for this call.
            let result =
                unsafe { ((*(*ctrl).vtbl).set_component_state)(ctrl_raw, stream.as_mut_void()) };
            for (event, on_main) in self.handler_state.drain_edits() {
                let _ = self.edit_guard.record_edit(event, on_main);
            }
            self.edit_guard.set_restoring(false);
            if result != K_RESULT_OK && result != K_NOT_IMPLEMENTED {
                return Err(PluginError::InitFailed(format!(
                    "IEditController::setComponentState failed (tresult={result})"
                )));
            }
        }
        Ok(())
    }

    fn connect_pair(&mut self, controller: *mut c_void) -> Result<(), PluginError> {
        // SAFETY: Both COM objects are initialized and owned by this instance.
        let (component_point, controller_point) = unsafe {
            (
                com_query_interface(self.component.cast(), &IID_ICONNECTION_POINT),
                com_query_interface(controller, &IID_ICONNECTION_POINT),
            )
        };
        let (Some(first), Some(second)) = (component_point, controller_point) else {
            if let Some(point) = component_point.or(controller_point) {
                // SAFETY: Release the unpaired query reference.
                unsafe { com_release(point) };
            }
            return Ok(());
        };
        let cp = first.cast::<IConnectionPoint>();
        let ctrl = second.cast::<IConnectionPoint>();
        // SAFETY: Both query references remain held throughout connection and any rollback.
        let result = unsafe {
            let forward = ((*(*cp).vtbl).connect)(first, second);
            if forward == K_RESULT_OK {
                let reverse = ((*(*ctrl).vtbl).connect)(second, first);
                if reverse != K_RESULT_OK {
                    ((*(*cp).vtbl).disconnect)(first, second);
                }
                reverse
            } else {
                forward
            }
        };
        if result != K_RESULT_OK {
            // SAFETY: Any successful connection has been undone, and both references are ours.
            unsafe {
                com_release(first);
                com_release(second);
            }
            return Err(PluginError::InitFailed(format!(
                "IConnectionPoint::connect failed (tresult={result})"
            )));
        }
        self.connection = Some((cp, ctrl));
        self.endpoint.connect()
    }

    fn activate(&mut self, rate: u32, max_frames: u32) -> Result<(), PluginError> {
        let failed = |reason| PluginError::ActivationFailed {
            rate,
            min_frames: 1,
            max_frames,
            reason,
        };
        let comp = self.component.cast::<c_void>();
        let proc = self.processor.cast::<c_void>();
        // SAFETY: Both interfaces are initialized and owned for the lifetime of the instance.
        let (component, processor) =
            unsafe { (&*(*self.component).vtbl, &*(*self.processor).vtbl) };
        // SAFETY: `proc` is a live IAudioProcessor.
        if unsafe { (processor.can_process_sample_size)(proc, K_SAMPLE_32) } != K_RESULT_OK {
            return Err(failed(
                "VST3 plugin does not support 32-bit float samples".to_owned(),
            ));
        }
        let bus_count = |media, direction| {
            // SAFETY: `comp` is a live IComponent queried with a VST3 media type and direction.
            unsafe { (component.get_bus_count)(comp, media, direction) }
        };
        let inputs = bus_count(K_AUDIO, K_INPUT);
        let outputs = bus_count(K_AUDIO, K_OUTPUT);
        if !(0..=1).contains(&inputs) || outputs != 1 {
            return Err(failed(format!(
                "Unsupported VST3 audio bus count: {inputs} inputs, {outputs} outputs"
            )));
        }
        let mut input = SPEAKER_ARR_STEREO;
        let mut output = SPEAKER_ARR_STEREO;
        // SAFETY: Each nonempty direction has exactly one writable speaker arrangement.
        let result = unsafe {
            (processor.set_bus_arrangements)(
                proc,
                if inputs == 1 {
                    &mut input
                } else {
                    std::ptr::null_mut()
                },
                inputs,
                &mut output,
                outputs,
            )
        };
        if result != K_RESULT_OK {
            return Err(failed(format!(
                "IAudioProcessor::setBusArrangements rejected stereo (tresult={result})"
            )));
        }
        for (direction, count) in [(K_INPUT, inputs), (K_OUTPUT, outputs)] {
            if bus_count(K_AUDIO, direction) != count {
                return Err(failed(
                    "VST3 bus count changed during stereo negotiation".to_owned(),
                ));
            }
            if count == 0 {
                continue;
            }
            let mut arrangement = 0;
            let mut info = BusInfo::default();
            // SAFETY: Bus 0 exists and both out-pointers refer to initialized writable storage.
            let (layout, details) = unsafe {
                (
                    (processor.get_bus_arrangement)(proc, direction, 0, &mut arrangement),
                    (component.get_bus_info)(comp, K_AUDIO, direction, 0, &mut info),
                )
            };
            if layout != K_RESULT_OK
                || arrangement != SPEAKER_ARR_STEREO
                || details != K_RESULT_OK
                || info.channel_count != 2
                || info.bus_type != K_MAIN
                || info.direction != direction
                || info.media_type != K_AUDIO
            {
                return Err(failed(format!(
                    "VST3 bus 0 in direction {direction} is not a stereo main bus"
                )));
            }
        }
        let mut setup = ProcessSetup {
            process_mode: K_REALTIME,
            symbolic_sample_size: K_SAMPLE_32,
            max_samples_per_block: max_frames as i32,
            sample_rate: f64::from(rate),
        };
        // SAFETY: `setup` remains valid throughout setupProcessing.
        let result = unsafe { (processor.setup_processing)(proc, &mut setup) };
        if result != K_RESULT_OK && result != K_NOT_IMPLEMENTED {
            return Err(failed(format!(
                "IAudioProcessor::setupProcessing failed (tresult={result})"
            )));
        }
        for (media, direction, count) in [
            (K_AUDIO, K_INPUT, inputs),
            (K_AUDIO, K_OUTPUT, outputs),
            (K_EVENT, K_INPUT, bus_count(K_EVENT, K_INPUT)),
        ] {
            if count <= 0 {
                continue;
            }
            // SAFETY: Bus 0 was reported by this initialized component.
            let result = unsafe { (component.activate_bus)(comp, media, direction, 0, 1) };
            if result != K_RESULT_OK {
                return Err(failed(format!(
                    "IComponent::activateBus({media}, {direction}, 0) failed (tresult={result})"
                )));
            }
            self.active_buses.push((media, direction));
        }
        // SAFETY: All requested buses have been activated on the initialized component.
        let result = unsafe { (component.set_active)(comp, 1) };
        if result != K_RESULT_OK {
            return Err(failed(format!(
                "IComponent::setActive(1) failed (tresult={result})"
            )));
        }
        self.activation = Activation::Active;
        // SAFETY: The component is active and its processor is set up.
        match unsafe { (processor.set_processing)(proc, 1) } {
            K_RESULT_OK => self.activation = Activation::Processing,
            K_NOT_IMPLEMENTED => {}
            _ => return Err(PluginError::StartProcessingFailed),
        }
        // SAFETY: The processor belongs to the active component.
        let latency = unsafe { (processor.get_latency_samples)(proc) };
        self.cached_latency_frames.store(latency, Ordering::Release);
        Ok(())
    }

    fn capture_state(&self) -> Result<Vst3StateEnvelope, PluginError> {
        let mut comp_stream = HostBStream::new_empty();
        // SAFETY: `self.component` is a live `IComponent` and `comp_stream` stays alive for the call.
        let comp_res = unsafe {
            ((*(*self.component).vtbl).get_state)(
                self.component.cast::<c_void>(),
                comp_stream.as_mut_void(),
            )
        };
        if comp_res != K_RESULT_OK && (comp_res != K_NOT_IMPLEMENTED || self.component_has_state) {
            return Err(PluginError::StateSaveFailed(format!(
                "IComponent::getState failed with tresult={comp_res}"
            )));
        }

        let controller_state = if let Some(ctrl) = self.controller {
            let mut ctrl_stream = HostBStream::new_empty();
            // SAFETY: `ctrl` is a live `IEditController` and `ctrl_stream` stays alive for the call.
            let ctrl_res = unsafe {
                ((*(*ctrl).vtbl).get_state)(ctrl.cast::<c_void>(), ctrl_stream.as_mut_void())
            };
            if ctrl_res == K_RESULT_OK {
                ctrl_stream.into_bytes()
            } else if ctrl_res == K_NOT_IMPLEMENTED && !self.controller_has_state {
                Vec::new()
            } else {
                return Err(PluginError::StateSaveFailed(format!(
                    "IEditController::getState failed with tresult={ctrl_res}"
                )));
            }
        } else {
            Vec::new()
        };

        Ok(Vst3StateEnvelope {
            component_state: comp_stream.into_bytes(),
            controller_state,
        })
    }

    #[must_use]
    pub const fn endpoint(&self) -> &Vst3Endpoint {
        &self.endpoint
    }

    #[must_use]
    pub const fn edit_guard(&self) -> &Vst3EditGuard {
        &self.edit_guard
    }

    fn refresh_latency_if_dirty(&self) {
        if self.handler_state.take_latency_dirty() {
            // SAFETY: `self.processor` is a live `IAudioProcessor`.
            let latency = unsafe {
                ((*(*self.processor).vtbl).get_latency_samples)(self.processor.cast::<c_void>())
            };
            self.cached_latency_frames.store(latency, Ordering::Release);
        }
    }

    pub fn sync_handler_callbacks(&mut self) {
        for (ev, on_main) in self.handler_state.drain_edits() {
            let _ = self.edit_guard.record_edit(ev, on_main);
        }
        let flags = self.handler_state.take_restart_flags();
        if flags != 0 {
            self.edit_guard.queue_restart_component(flags);
        }
        self.refresh_latency_if_dirty();
    }
}

impl Drop for Vst3PluginInstance {
    fn drop(&mut self) {
        let comp_raw = self.component.cast::<c_void>();
        let proc_raw = self.processor.cast::<c_void>();

        // SAFETY: Undo only completed setup steps while the library and both interfaces remain live.
        unsafe {
            if self.activation == Activation::Processing {
                ((*(*self.processor).vtbl).set_processing)(proc_raw, 0);
            }
            if self.activation != Activation::Inactive {
                ((*(*self.component).vtbl).set_active)(comp_raw, 0);
            }
            for &(media, direction) in self.active_buses.iter().rev() {
                ((*(*self.component).vtbl).activate_bus)(comp_raw, media, direction, 0, 0);
            }

            if let Some((cp1, cp2)) = self.connection.take() {
                let p1 = cp1.cast::<c_void>();
                let p2 = cp2.cast::<c_void>();
                let _ = ((*(*cp2).vtbl).disconnect)(p2, p1);
                let _ = ((*(*cp1).vtbl).disconnect)(p1, p2);
                com_release(p1);
                com_release(p2);
            }

            if let Some(ctrl) = self.controller.take() {
                let ctrl_raw = ctrl.cast::<c_void>();
                let _ = ((*(*ctrl).vtbl).set_component_handler)(ctrl_raw, std::ptr::null_mut());
                if !self.endpoint.single_component_effect {
                    let _ = ((*(*ctrl).vtbl).base.terminate)(ctrl_raw);
                }
                com_release(ctrl_raw);
            }

            com_release(proc_raw);
            let _ = ((*(*self.component).vtbl).base.terminate)(comp_raw);
            com_release(comp_raw);

            com_release(self.handler.cast::<c_void>());
            com_release(self.host_app.cast::<c_void>());
        }
    }
}

impl PluginInstance for Vst3PluginInstance {
    fn latency_frames(&self) -> u32 {
        self.refresh_latency_if_dirty();
        self.cached_latency_frames.load(Ordering::Acquire)
    }

    fn process(
        &mut self,
        audio_in: &[&[f32]],
        audio_out: &mut [&mut [f32]],
        events: &[Event],
        param_mods: &[ParamModEvent],
    ) -> Result<(), PluginError> {
        let frames = audio_out
            .first()
            .map(|ch| ch.len())
            .or_else(|| audio_in.first().map(|ch| ch.len()))
            .unwrap_or(0);
        if frames == 0 {
            return Ok(());
        }
        if frames > self.max_frames {
            return Err(PluginError::InvalidBufferLayout(format!(
                "frames {frames} exceeds activated max_frames {}",
                self.max_frames
            )));
        }

        for frame in 0..frames {
            self.in_ch_l[frame] = audio_in
                .first()
                .and_then(|ch| ch.get(frame).copied())
                .unwrap_or(0.0);
            self.in_ch_r[frame] = audio_in
                .get(1)
                .or_else(|| audio_in.first())
                .and_then(|ch| ch.get(frame).copied())
                .unwrap_or(0.0);
        }
        self.out_ch_l[..frames].fill(0.0);
        self.out_ch_r[..frames].fill(0.0);

        let merged_params = merge_vst3_param_points(events, param_mods);
        self.in_param_changes.refill_from_points(&merged_params);
        self.out_param_changes.clear();
        let has_events = self.active_buses.contains(&(K_EVENT, K_INPUT));
        if has_events {
            self.in_event_list.refill_from_host_events(events);
        }
        self.out_event_list.clear();

        let mut in_ptrs = [self.in_ch_l.as_mut_ptr(), self.in_ch_r.as_mut_ptr()];
        let mut out_ptrs = [self.out_ch_l.as_mut_ptr(), self.out_ch_r.as_mut_ptr()];

        let mut in_bus = AudioBusBuffers {
            num_channels: 2,
            silence_flags: 0,
            data: AudioBusBuffersData {
                channel_buffers32: in_ptrs.as_mut_ptr(),
            },
        };
        let mut out_bus = AudioBusBuffers {
            num_channels: 2,
            silence_flags: 0,
            data: AudioBusBuffersData {
                channel_buffers32: out_ptrs.as_mut_ptr(),
            },
        };

        let has_in = self.active_buses.contains(&(K_AUDIO, K_INPUT));
        let mut data = ProcessData {
            process_mode: K_REALTIME,
            symbolic_sample_size: K_SAMPLE_32,
            num_samples: frames as i32,
            num_inputs: i32::from(has_in),
            num_outputs: 1,
            inputs: if has_in {
                &mut in_bus as *mut AudioBusBuffers
            } else {
                std::ptr::null_mut()
            },
            outputs: &mut out_bus,
            input_parameter_changes: self.in_param_changes.as_mut_void(),
            output_parameter_changes: self.out_param_changes.as_mut_void(),
            input_events: if has_events {
                self.in_event_list.as_mut_void()
            } else {
                std::ptr::null_mut()
            },
            output_events: self.out_event_list.as_mut_void(),
            process_context: &mut self.process_context as *mut ProcessContext,
        };

        // SAFETY: All pointers in `data` point to live buffers/COM objects for the duration of `process`.
        let res = unsafe {
            ((*(*self.processor).vtbl).process)(self.processor.cast::<c_void>(), &mut data)
        };
        self.process_context.project_time_samples = self
            .process_context
            .project_time_samples
            .saturating_add(frames as i64);
        self.sync_handler_callbacks();

        if res != K_RESULT_OK {
            return Err(PluginError::ProcessFailed(format!(
                "IAudioProcessor::process failed with tresult={res}"
            )));
        }

        if let Some(ch_l) = audio_out.first_mut() {
            let n = frames.min(ch_l.len());
            ch_l[..n].copy_from_slice(&self.out_ch_l[..n]);
        }
        if let Some(ch_r) = audio_out.get_mut(1) {
            let n = frames.min(ch_r.len());
            ch_r[..n].copy_from_slice(&self.out_ch_r[..n]);
        }
        Ok(())
    }

    fn save_opaque_state(&mut self) -> Result<Vec<u8>, PluginError> {
        let envelope = self.capture_state()?;
        self.component_has_state = !envelope.component_state.is_empty();
        self.controller_has_state = !envelope.controller_state.is_empty();
        Ok(envelope.encode())
    }

    fn load_opaque_state(&mut self, bytes: &[u8]) -> Result<(), PluginError> {
        let envelope = Vst3StateEnvelope::decode(bytes)?;
        let mut target = RawVst3StateTarget {
            component: self.component,
            controller: self.controller,
            handler_state: Arc::clone(&self.handler_state),
        };
        if !envelope.controller_state.is_empty() {
            target.required_controller()?;
        }
        if self.in_event_list.has_held_notes() {
            let release = Event {
                sample_offset: 0,
                flags: 0,
                kind: crate::types::EventKind::AllNotesOff,
            };
            // A zero-frame flush may ignore note events. Discard the release sample without advancing transport.
            let context = self.process_context;
            let result = self.process(&[], &mut [&mut [0.0; 1]], &[release], &[]);
            self.process_context = context;
            result.map_err(|error| PluginError::StateLoadFailed(error.to_string()))?;
        }
        let previous = self.controller.map(|_| self.capture_state());
        if let Err(error) = restore_vst3_state(&mut target, &mut self.edit_guard, &envelope) {
            if let Some(previous) = previous {
                let rollback = previous.and_then(|saved| {
                    restore_vst3_state(&mut target, &mut self.edit_guard, &saved)
                });
                if let Err(failure) = rollback {
                    return Err(PluginError::StateLoadFailed(format!(
                        "{error}. Could not restore previous VST3 state: {failure}"
                    )));
                }
            }
            return Err(error);
        }
        self.component_has_state = !envelope.component_state.is_empty();
        self.controller_has_state = !envelope.controller_state.is_empty();
        // SAFETY: Querying latency after state restoration in case DSP latency changed.
        let latency = unsafe {
            ((*(*self.processor).vtbl).get_latency_samples)(self.processor.cast::<c_void>())
        };
        self.cached_latency_frames.store(latency, Ordering::Release);
        Ok(())
    }

    fn open_editor(&mut self, _parent: RawWindowHandle, _scale: f32) -> Result<(), PluginError> {
        Err(PluginError::Unsupported(
            "VST3 IPlugView editor embedding is not configured on this headless host".to_owned(),
        ))
    }

    fn close_editor(&mut self) {}
}

#[derive(Default)]
pub struct Vst3HostBackend;

impl Vst3HostBackend {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl PluginHostBackend for Vst3HostBackend {
    fn scan(&mut self, paths: &[PathBuf]) -> Vec<PluginDescriptor> {
        let candidates = discover_vst3_candidates(paths);
        let mut out = Vec::new();
        for candidate in candidates {
            if let Ok(library) = Vst3Library::load(&candidate) {
                if let Ok(descs) = library.descriptors(&candidate) {
                    out.extend(descs);
                }
            }
        }
        sort_descriptors(&mut out);
        out
    }

    fn instantiate(
        &mut self,
        desc: &PluginDescriptor,
        rate: u32,
        max_frames: u32,
    ) -> Result<Box<dyn PluginInstance>, PluginError> {
        if desc.format != PluginFormat::Vst3 {
            return Err(PluginError::InvalidFormat(format!(
                "Vst3HostBackend cannot instantiate {:?} plugin {}",
                desc.format, desc.stable_id
            )));
        }
        let library = Arc::new(Vst3Library::load(&desc.path)?);
        let instance =
            Vst3PluginInstance::instantiate_from_library(library, desc, rate, max_frames)?;
        Ok(Box::new(instance))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vst3::abi::{
        tuid_from_u32s, BusInfo, FUnknownVtbl, IAudioProcessorVtbl, IBStream, IComponentHandler,
        IComponentVtbl, IEditControllerVtbl, IPluginBaseVtbl, IPluginFactoryVtbl, ParameterInfo,
        RoutingInfo, TBool, TResult, IID_FUNKNOWN, IID_IPLUGIN_BASE, IID_IPLUGIN_FACTORY,
        K_IB_SEEK_CUR, K_IB_SEEK_END, K_IB_SEEK_SET, K_INVALID_ARGUMENT, K_LATENCY_CHANGED,
        K_NO_INTERFACE,
    };

    #[cfg(windows)]
    macro_rules! test_vst3_cb {
        (fn $name:ident ($($arg:ident : $ty:ty),* $(,)?) -> $ret:ty $body:block) => {
            unsafe extern "system" fn $name($($arg: $ty),*) -> $ret $body
        };
    }

    #[cfg(not(windows))]
    macro_rules! test_vst3_cb {
        (fn $name:ident ($($arg:ident : $ty:ty),* $(,)?) -> $ret:ty $body:block) => {
            unsafe extern "C" fn $name($($arg: $ty),*) -> $ret $body
        };
    }

    const SINGLE_COMP_CID: Tuid = tuid_from_u32s(0x53494E47, 0x4C45434F, 0x4D503030, 0x30303031);

    #[repr(C)]
    struct SingleComponentMock {
        comp_vtbl: *const IComponentVtbl,
        proc_vtbl: *const IAudioProcessorVtbl,
        ctrl_vtbl: *const IEditControllerVtbl,
        ref_count: AtomicU32,
        latency: AtomicU32,
        handler: *mut IComponentHandler,
    }

    impl SingleComponentMock {
        fn new_raw() -> *mut Self {
            Box::into_raw(Box::new(Self {
                comp_vtbl: &SINGLE_COMP_VTBL,
                proc_vtbl: &SINGLE_PROC_VTBL,
                ctrl_vtbl: &SINGLE_CTRL_VTBL,
                ref_count: AtomicU32::new(1),
                latency: AtomicU32::new(16),
                handler: std::ptr::null_mut(),
            }))
        }

        unsafe fn from_proc(this: *mut c_void) -> *mut Self {
            let offset = std::mem::offset_of!(Self, proc_vtbl);
            // SAFETY: `this` points to `SingleComponentMock::proc_vtbl`.
            unsafe { this.cast::<u8>().sub(offset).cast::<Self>() }
        }

        unsafe fn from_ctrl(this: *mut c_void) -> *mut Self {
            let offset = std::mem::offset_of!(Self, ctrl_vtbl);
            // SAFETY: `this` points to `SingleComponentMock::ctrl_vtbl`.
            unsafe { this.cast::<u8>().sub(offset).cast::<Self>() }
        }
    }

    unsafe fn single_qi_inner(
        self_ptr: *mut SingleComponentMock,
        iid: *const Tuid,
        obj: *mut *mut c_void,
    ) -> TResult {
        if iid.is_null() || obj.is_null() {
            return K_INVALID_ARGUMENT;
        }
        // SAFETY: `iid` is verified non-null.
        let want = unsafe { *iid };
        if want == IID_FUNKNOWN || want == IID_IPLUGIN_BASE || want == IID_ICOMPONENT {
            // SAFETY: `self_ptr` is a live `SingleComponentMock`.
            unsafe { (*self_ptr).ref_count.fetch_add(1, Ordering::Relaxed) };
            // SAFETY: `obj` is verified non-null.
            unsafe { *obj = self_ptr.cast::<c_void>() };
            K_RESULT_OK
        } else if want == IID_IAUDIO_PROCESSOR {
            // SAFETY: `self_ptr` is a live `SingleComponentMock`.
            unsafe { (*self_ptr).ref_count.fetch_add(1, Ordering::Relaxed) };
            // SAFETY: `obj` is verified non-null.
            unsafe { *obj = std::ptr::addr_of_mut!((*self_ptr).proc_vtbl).cast::<c_void>() };
            K_RESULT_OK
        } else if want == IID_IEDIT_CONTROLLER {
            // SAFETY: `self_ptr` is a live `SingleComponentMock`.
            unsafe { (*self_ptr).ref_count.fetch_add(1, Ordering::Relaxed) };
            // SAFETY: `obj` is verified non-null.
            unsafe { *obj = std::ptr::addr_of_mut!((*self_ptr).ctrl_vtbl).cast::<c_void>() };
            K_RESULT_OK
        } else {
            // SAFETY: `obj` is verified non-null.
            unsafe { *obj = std::ptr::null_mut() };
            K_NO_INTERFACE
        }
    }

    unsafe fn single_release_inner(self_ptr: *mut SingleComponentMock) -> u32 {
        // SAFETY: `self_ptr` is a live heap-allocated `SingleComponentMock`.
        let prev = unsafe { (*self_ptr).ref_count.fetch_sub(1, Ordering::AcqRel) };
        if prev == 1 {
            // SAFETY: Releasing handler reference if still held before freeing mock.
            unsafe {
                let h = (*self_ptr).handler;
                if !h.is_null() {
                    com_release(h.cast::<c_void>());
                }
                drop(Box::from_raw(self_ptr));
            }
            0
        } else {
            prev - 1
        }
    }

    test_vst3_cb!(
        fn single_comp_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
            // SAFETY: `this` points to `SingleComponentMock`.
            unsafe { single_qi_inner(this.cast::<SingleComponentMock>(), iid, obj) }
        }
    );
    test_vst3_cb!(
        fn single_comp_add_ref(this: *mut c_void) -> u32 {
            // SAFETY: `this` points to `SingleComponentMock`.
            unsafe {
                (*this.cast::<SingleComponentMock>())
                    .ref_count
                    .fetch_add(1, Ordering::Relaxed)
                    + 1
            }
        }
    );
    test_vst3_cb!(
        fn single_comp_release(this: *mut c_void) -> u32 {
            // SAFETY: `this` points to `SingleComponentMock`.
            unsafe { single_release_inner(this.cast::<SingleComponentMock>()) }
        }
    );
    test_vst3_cb!(
        fn single_ok_ctx(_this: *mut c_void, _ctx: *mut c_void) -> TResult {
            K_RESULT_OK
        }
    );
    test_vst3_cb!(
        fn single_ok(_this: *mut c_void) -> TResult {
            K_RESULT_OK
        }
    );
    test_vst3_cb!(
        fn single_get_ctrl_cid(_this: *mut c_void, _cid: *mut Tuid) -> TResult {
            K_NOT_IMPLEMENTED
        }
    );
    test_vst3_cb!(
        fn single_set_io(_this: *mut c_void, _mode: i32) -> TResult {
            K_RESULT_OK
        }
    );
    test_vst3_cb!(
        fn single_bus_count(_this: *mut c_void, media: i32, dir: i32) -> i32 {
            i32::from(media == K_AUDIO && (dir == K_INPUT || dir == K_OUTPUT))
        }
    );
    test_vst3_cb!(
        fn single_bus_info(
            _this: *mut c_void,
            media: i32,
            direction: i32,
            _i: i32,
            bus: *mut BusInfo,
        ) -> TResult {
            // SAFETY: The host supplies a writable BusInfo for bus 0.
            unsafe {
                *bus = BusInfo {
                    media_type: media,
                    direction,
                    channel_count: 2,
                    ..BusInfo::default()
                }
            };
            K_RESULT_OK
        }
    );
    test_vst3_cb!(
        fn single_routing(
            _this: *mut c_void,
            _i: *mut RoutingInfo,
            _o: *mut RoutingInfo,
        ) -> TResult {
            K_NOT_IMPLEMENTED
        }
    );
    test_vst3_cb!(
        fn single_activate_bus(
            _this: *mut c_void,
            _m: i32,
            _d: i32,
            _i: i32,
            _s: TBool,
        ) -> TResult {
            K_RESULT_OK
        }
    );
    test_vst3_cb!(
        fn single_set_active(_this: *mut c_void, _s: TBool) -> TResult {
            K_RESULT_OK
        }
    );
    test_vst3_cb!(
        fn single_set_state(_this: *mut c_void, _s: *mut c_void) -> TResult {
            K_RESULT_OK
        }
    );
    test_vst3_cb!(
        fn single_get_state(_this: *mut c_void, _s: *mut c_void) -> TResult {
            K_NOT_IMPLEMENTED
        }
    );

    test_vst3_cb!(
        fn single_proc_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
            // SAFETY: `this` points to `SingleComponentMock::proc_vtbl`.
            unsafe { single_qi_inner(SingleComponentMock::from_proc(this), iid, obj) }
        }
    );
    test_vst3_cb!(
        fn single_proc_add_ref(this: *mut c_void) -> u32 {
            // SAFETY: `this` points to `SingleComponentMock::proc_vtbl`.
            unsafe {
                (*SingleComponentMock::from_proc(this))
                    .ref_count
                    .fetch_add(1, Ordering::Relaxed)
                    + 1
            }
        }
    );
    test_vst3_cb!(
        fn single_proc_release(this: *mut c_void) -> u32 {
            // SAFETY: `this` points to `SingleComponentMock::proc_vtbl`.
            unsafe { single_release_inner(SingleComponentMock::from_proc(this)) }
        }
    );
    test_vst3_cb!(
        fn single_set_bus_arr(
            _this: *mut c_void,
            _i: *mut u64,
            _ni: i32,
            _o: *mut u64,
            _no: i32,
        ) -> TResult {
            K_RESULT_OK
        }
    );
    test_vst3_cb!(
        fn single_get_bus_arr(_this: *mut c_void, _d: i32, _i: i32, arr: *mut u64) -> TResult {
            // SAFETY: The host supplies a writable speaker arrangement for bus 0.
            unsafe { *arr = SPEAKER_ARR_STEREO };
            K_RESULT_OK
        }
    );
    test_vst3_cb!(
        fn single_can_sample(_this: *mut c_void, size: i32) -> TResult {
            if size == K_SAMPLE_32 {
                K_RESULT_OK
            } else {
                K_RESULT_FALSE
            }
        }
    );
    test_vst3_cb!(
        fn single_get_latency(this: *mut c_void) -> u32 {
            // SAFETY: `this` points to `SingleComponentMock::proc_vtbl`.
            unsafe {
                (*SingleComponentMock::from_proc(this))
                    .latency
                    .load(Ordering::Acquire)
            }
        }
    );
    test_vst3_cb!(
        fn single_setup(_this: *mut c_void, _s: *mut ProcessSetup) -> TResult {
            K_RESULT_OK
        }
    );
    test_vst3_cb!(
        fn single_set_processing(_this: *mut c_void, _s: TBool) -> TResult {
            K_RESULT_OK
        }
    );
    test_vst3_cb!(
        fn single_process(this: *mut c_void, _data: *mut ProcessData) -> TResult {
            // Simulate dynamic latency change + IComponentHandler::restartComponent(kLatencyChanged).
            // SAFETY: `this` points to `SingleComponentMock::proc_vtbl`.
            let mock = unsafe { &*SingleComponentMock::from_proc(this) };
            if mock.latency.swap(96, Ordering::AcqRel) != 96 && !mock.handler.is_null() {
                // SAFETY: Calling host `IComponentHandler::restartComponent(kLatencyChanged)`.
                unsafe {
                    ((*(*mock.handler).vtbl).restart_component)(
                        mock.handler.cast::<c_void>(),
                        K_LATENCY_CHANGED as i32,
                    );
                }
            }
            K_RESULT_OK
        }
    );
    test_vst3_cb!(
        fn single_get_tail(_this: *mut c_void) -> u32 {
            0
        }
    );

    test_vst3_cb!(
        fn single_ctrl_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
            // SAFETY: `this` points to `SingleComponentMock::ctrl_vtbl`.
            unsafe { single_qi_inner(SingleComponentMock::from_ctrl(this), iid, obj) }
        }
    );
    test_vst3_cb!(
        fn single_ctrl_add_ref(this: *mut c_void) -> u32 {
            // SAFETY: `this` points to `SingleComponentMock::ctrl_vtbl`.
            unsafe {
                (*SingleComponentMock::from_ctrl(this))
                    .ref_count
                    .fetch_add(1, Ordering::Relaxed)
                    + 1
            }
        }
    );
    test_vst3_cb!(
        fn single_ctrl_release(this: *mut c_void) -> u32 {
            // SAFETY: `this` points to `SingleComponentMock::ctrl_vtbl`.
            unsafe { single_release_inner(SingleComponentMock::from_ctrl(this)) }
        }
    );
    test_vst3_cb!(
        fn single_param_count(_this: *mut c_void) -> i32 {
            0
        }
    );
    test_vst3_cb!(
        fn single_param_info(_this: *mut c_void, _i: i32, _p: *mut ParameterInfo) -> TResult {
            K_INVALID_ARGUMENT
        }
    );
    test_vst3_cb!(
        fn single_val_to_str(
            _this: *mut c_void,
            _id: u32,
            _v: f64,
            _s: *mut [u16; 128],
        ) -> TResult {
            K_NOT_IMPLEMENTED
        }
    );
    test_vst3_cb!(
        fn single_str_to_val(
            _this: *mut c_void,
            _id: u32,
            _s: *const u16,
            _v: *mut f64,
        ) -> TResult {
            K_NOT_IMPLEMENTED
        }
    );
    test_vst3_cb!(
        fn single_norm(_this: *mut c_void, _id: u32, v: f64) -> f64 {
            v
        }
    );
    test_vst3_cb!(
        fn single_get_norm(_this: *mut c_void, _id: u32) -> f64 {
            0.0
        }
    );
    test_vst3_cb!(
        fn single_set_norm(_this: *mut c_void, _id: u32, _v: f64) -> TResult {
            K_RESULT_OK
        }
    );
    test_vst3_cb!(
        fn single_set_handler(this: *mut c_void, handler: *mut c_void) -> TResult {
            // SAFETY: `this` points to `SingleComponentMock::ctrl_vtbl`.
            let mock = unsafe { &mut *SingleComponentMock::from_ctrl(this) };
            if !mock.handler.is_null() {
                // SAFETY: Releasing previously stored handler reference.
                unsafe { com_release(mock.handler.cast::<c_void>()) };
                mock.handler = std::ptr::null_mut();
            }
            if !handler.is_null() {
                let h = handler.cast::<IComponentHandler>();
                // SAFETY: Incrementing refcount on newly attached host handler.
                unsafe { ((*(*h).vtbl).base.add_ref)(handler) };
                mock.handler = h;
            }
            K_RESULT_OK
        }
    );
    test_vst3_cb!(
        fn single_create_view(_this: *mut c_void, _name: *const c_char) -> *mut c_void {
            std::ptr::null_mut()
        }
    );

    static SINGLE_COMP_VTBL: IComponentVtbl = IComponentVtbl {
        base: IPluginBaseVtbl {
            base: FUnknownVtbl {
                query_interface: single_comp_qi,
                add_ref: single_comp_add_ref,
                release: single_comp_release,
            },
            initialize: single_ok_ctx,
            terminate: single_ok,
        },
        get_controller_class_id: single_get_ctrl_cid,
        set_io_mode: single_set_io,
        get_bus_count: single_bus_count,
        get_bus_info: single_bus_info,
        get_routing_info: single_routing,
        activate_bus: single_activate_bus,
        set_active: single_set_active,
        set_state: single_set_state,
        get_state: single_get_state,
    };

    static SINGLE_PROC_VTBL: IAudioProcessorVtbl = IAudioProcessorVtbl {
        base: FUnknownVtbl {
            query_interface: single_proc_qi,
            add_ref: single_proc_add_ref,
            release: single_proc_release,
        },
        set_bus_arrangements: single_set_bus_arr,
        get_bus_arrangement: single_get_bus_arr,
        can_process_sample_size: single_can_sample,
        get_latency_samples: single_get_latency,
        setup_processing: single_setup,
        set_processing: single_set_processing,
        process: single_process,
        get_tail_samples: single_get_tail,
    };

    static SINGLE_CTRL_VTBL: IEditControllerVtbl = IEditControllerVtbl {
        base: IPluginBaseVtbl {
            base: FUnknownVtbl {
                query_interface: single_ctrl_qi,
                add_ref: single_ctrl_add_ref,
                release: single_ctrl_release,
            },
            initialize: single_ok_ctx,
            terminate: single_ok,
        },
        set_component_state: single_set_state,
        set_state: single_set_state,
        get_state: single_get_state,
        get_parameter_count: single_param_count,
        get_parameter_info: single_param_info,
        get_param_string_by_value: single_val_to_str,
        get_param_value_by_string: single_str_to_val,
        normalized_param_to_plain: single_norm,
        plain_param_to_normalized: single_norm,
        get_param_normalized: single_get_norm,
        set_param_normalized: single_set_norm,
        set_component_handler: single_set_handler,
        create_view: single_create_view,
    };

    #[repr(C)]
    struct SingleMockFactory {
        vtbl: *const IPluginFactoryVtbl,
        ref_count: AtomicU32,
    }

    test_vst3_cb!(
        fn sf_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
            if iid.is_null() || obj.is_null() {
                return K_INVALID_ARGUMENT;
            }
            // SAFETY: `iid` is verified non-null.
            let want = unsafe { *iid };
            if want == IID_FUNKNOWN || want == IID_IPLUGIN_FACTORY {
                // SAFETY: `this` points to `SingleMockFactory`.
                unsafe {
                    (*this.cast::<SingleMockFactory>())
                        .ref_count
                        .fetch_add(1, Ordering::Relaxed)
                };
                // SAFETY: `obj` is verified non-null.
                unsafe { *obj = this };
                K_RESULT_OK
            } else {
                // SAFETY: `obj` is verified non-null.
                unsafe { *obj = std::ptr::null_mut() };
                K_NO_INTERFACE
            }
        }
    );
    test_vst3_cb!(
        fn sf_add_ref(this: *mut c_void) -> u32 {
            // SAFETY: `this` points to `SingleMockFactory`.
            unsafe {
                (*this.cast::<SingleMockFactory>())
                    .ref_count
                    .fetch_add(1, Ordering::Relaxed)
                    + 1
            }
        }
    );
    test_vst3_cb!(
        fn sf_release(this: *mut c_void) -> u32 {
            let ptr = this.cast::<SingleMockFactory>();
            // SAFETY: `ptr` points to heap-allocated `SingleMockFactory`.
            let prev = unsafe { (*ptr).ref_count.fetch_sub(1, Ordering::AcqRel) };
            if prev == 1 {
                // SAFETY: Reclaiming heap allocation when refcount reaches 0.
                unsafe { drop(Box::from_raw(ptr)) };
                0
            } else {
                prev - 1
            }
        }
    );
    test_vst3_cb!(
        fn sf_get_info(_this: *mut c_void, info: *mut PFactoryInfo) -> TResult {
            if info.is_null() {
                return K_INVALID_ARGUMENT;
            }
            let vendor = b"SingleVendor\0";
            // SAFETY: `info` is verified non-null.
            unsafe {
                for (i, &b) in vendor.iter().enumerate() {
                    (*info).vendor[i] = b as c_char;
                }
            }
            K_RESULT_OK
        }
    );
    test_vst3_cb!(
        fn sf_count(_this: *mut c_void) -> i32 {
            1
        }
    );
    test_vst3_cb!(
        fn sf_class_info(_this: *mut c_void, idx: i32, info: *mut PClassInfo) -> TResult {
            if idx != 0 || info.is_null() {
                return K_INVALID_ARGUMENT;
            }
            // SAFETY: `info` is verified non-null.
            unsafe {
                (*info).cid = SINGLE_COMP_CID;
                (*info).cardinality = 1;
                for (i, &b) in b"Audio Module Class\0".iter().enumerate() {
                    (*info).category[i] = b as c_char;
                }
                for (i, &b) in b"SingleEffect\0".iter().enumerate() {
                    (*info).name[i] = b as c_char;
                }
            }
            K_RESULT_OK
        }
    );
    test_vst3_cb!(
        fn sf_create(
            _this: *mut c_void,
            cid_ptr: *const c_char,
            iid_ptr: *const c_char,
            obj: *mut *mut c_void,
        ) -> TResult {
            if cid_ptr.is_null() || iid_ptr.is_null() || obj.is_null() {
                return K_INVALID_ARGUMENT;
            }
            // SAFETY: `cid_ptr` and `iid_ptr` point to 16-byte TUIDs.
            let cid = unsafe { *cid_ptr.cast::<Tuid>() };
            // SAFETY: `iid_ptr` points to a 16-byte TUID.
            let iid = unsafe { *iid_ptr.cast::<Tuid>() };
            if cid != SINGLE_COMP_CID {
                return K_NO_INTERFACE;
            }
            let comp = SingleComponentMock::new_raw();
            // SAFETY: Querying requested interface and dropping creator reference.
            unsafe {
                let res = single_qi_inner(comp, &iid, obj);
                single_release_inner(comp);
                res
            }
        }
    );

    static SINGLE_FAC_VTBL: IPluginFactoryVtbl = IPluginFactoryVtbl {
        base: FUnknownVtbl {
            query_interface: sf_qi,
            add_ref: sf_add_ref,
            release: sf_release,
        },
        get_factory_info: sf_get_info,
        count_classes: sf_count,
        get_class_info: sf_class_info,
        create_instance: sf_create,
    };

    #[test]
    fn single_component_vst3_and_latency_changed_restart_update() {
        let factory = Box::into_raw(Box::new(SingleMockFactory {
            vtbl: &SINGLE_FAC_VTBL,
            ref_count: AtomicU32::new(1),
        }))
        .cast::<IPluginFactory>();
        // SAFETY: `factory` is a uniquely owned valid mock `IPluginFactory` with refcount 1.
        let lib = Arc::new(unsafe { Vst3Library::from_raw_factory(factory) }.expect("raw factory"));
        let descs = lib
            .descriptors(Path::new("SingleEffect.vst3"))
            .expect("descriptors");
        assert_eq!(descs.len(), 1);
        assert_eq!(descs[0].name, "SingleEffect");
        assert_eq!(descs[0].vendor, "SingleVendor");

        let mut inst =
            Vst3PluginInstance::instantiate_from_library(lib, &descs[0], 48_000, 64).expect("inst");
        assert!(inst.endpoint().single_component_effect);
        assert!(inst.endpoint().connected);
        assert_eq!(inst.latency_frames(), 16);

        let inp = [0.0_f32; 8];
        let mut out_l = [0.0_f32; 8];
        let mut out_r = [0.0_f32; 8];
        inst.process(&[&inp, &inp], &mut [&mut out_l, &mut out_r], &[], &[])
            .expect("process");
        // Process triggered IComponentHandler::restartComponent(kLatencyChanged) -> latency updated to 96.
        assert_eq!(inst.latency_frames(), 96);
    }

    #[test]
    fn host_bstream_read_write_seek_tell_and_bundle_resolution_targets() {
        let mut stream = HostBStream::new_empty();
        let raw = stream.as_mut_void();
        let iface = raw.cast::<IBStream>();
        // SAFETY: `iface` points to live stack-owned `Box<HostBStream>`.
        unsafe {
            let vtbl = (*iface).vtbl;
            let mut written = 0_i32;
            assert_eq!(
                ((*vtbl).write)(raw, b"abcdef".as_ptr().cast::<c_void>(), 6, &mut written),
                K_RESULT_OK
            );
            assert_eq!(written, 6);

            let mut pos = -1_i64;
            assert_eq!(((*vtbl).tell)(raw, &mut pos), K_RESULT_OK);
            assert_eq!(pos, 6);

            assert_eq!(
                ((*vtbl).seek)(raw, -4, K_IB_SEEK_END, &mut pos),
                K_RESULT_OK
            );
            assert_eq!(pos, 2);

            let mut buf = [0_u8; 3];
            let mut read = 0_i32;
            assert_eq!(
                ((*vtbl).read)(raw, buf.as_mut_ptr().cast::<c_void>(), 3, &mut read),
                K_RESULT_OK
            );
            assert_eq!(read, 3);
            assert_eq!(&buf, b"cde");

            assert_eq!(
                ((*vtbl).seek)(raw, -2, K_IB_SEEK_CUR, &mut pos),
                K_RESULT_OK
            );
            assert_eq!(pos, 3);

            assert_eq!(((*vtbl).seek)(raw, 0, K_IB_SEEK_SET, &mut pos), K_RESULT_OK);
            assert_eq!(pos, 0);
        }

        let tmp = std::env::temp_dir().join(format!("purloom-vst3-resolve-{}", std::process::id()));
        let bundle = tmp.join("Demo.vst3");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&bundle).expect("create bundle dir");
        assert_eq!(
            resolve_vst3_binary_path_for_target(&bundle, "linux", "x86_64"),
            bundle.join("Contents").join("x86_64-linux").join("Demo.so")
        );
        assert_eq!(
            resolve_vst3_binary_path_for_target(&bundle, "macos", "aarch64"),
            bundle.join("Contents").join("MacOS").join("Demo")
        );
        assert_eq!(
            resolve_vst3_binary_path_for_target(&bundle, "windows", "x86_64"),
            bundle.join("Contents").join("x86_64-win").join("Demo.vst3")
        );
        let single_file = tmp.join("Standalone.vst3");
        fs::write(&single_file, b"binary").expect("write single file");
        assert_eq!(resolve_vst3_binary_path(&single_file), single_file);
        let _ = fs::remove_dir_all(&tmp);
    }
}
