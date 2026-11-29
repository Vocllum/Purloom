use crate::types::{EditorSize, HiDpiScale, PluginError, RawWindowHandle};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlatformKind {
    Windows,
    MacOs,
    LinuxX11,
    LinuxWayland,
    Headless,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoordinateSpace {
    PhysicalPixels,
    LogicalPoints,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmbeddingMode {
    Embedded,
    FloatingWorkerWindow,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EditorLifecycle {
    Closed,
    OpenEmbedded {
        parent: RawWindowHandle,
        size: EditorSize,
        scale: HiDpiScale,
    },
    OpenFloating {
        size: EditorSize,
        scale: HiDpiScale,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditorPlan {
    pub platform: PlatformKind,
    pub coordinate_space: CoordinateSpace,
    pub should_call_set_scale: bool,
    pub embedding_mode: EmbeddingMode,
    pub window_api: &'static [u8],
}

impl EditorPlan {
    #[must_use]
    pub const fn for_handle(parent: RawWindowHandle, out_of_process: bool) -> Self {
        match parent {
            RawWindowHandle::WindowsHwnd(_) => Self {
                platform: PlatformKind::Windows,
                coordinate_space: CoordinateSpace::PhysicalPixels,
                should_call_set_scale: true,
                embedding_mode: EmbeddingMode::Embedded,
                window_api: b"win32\0",
            },
            RawWindowHandle::MacOsNsView(_) => Self {
                platform: PlatformKind::MacOs,
                coordinate_space: CoordinateSpace::LogicalPoints,
                // OS/driver quirk: AppKit/CALayer handles Cocoa backing scale; calling set_scale double-scales.
                should_call_set_scale: false,
                embedding_mode: if out_of_process {
                    EmbeddingMode::FloatingWorkerWindow
                } else {
                    EmbeddingMode::Embedded
                },
                window_api: b"cocoa\0",
            },
            RawWindowHandle::LinuxX11Window(_) => Self {
                platform: PlatformKind::LinuxX11,
                coordinate_space: CoordinateSpace::PhysicalPixels,
                should_call_set_scale: true,
                embedding_mode: EmbeddingMode::Embedded,
                window_api: b"x11\0",
            },
            RawWindowHandle::LinuxWaylandSurface(_) => Self {
                platform: PlatformKind::LinuxWayland,
                coordinate_space: CoordinateSpace::PhysicalPixels,
                should_call_set_scale: true,
                embedding_mode: if out_of_process {
                    EmbeddingMode::FloatingWorkerWindow
                } else {
                    EmbeddingMode::Embedded
                },
                window_api: b"wayland\0",
            },
            RawWindowHandle::Headless(_) => Self {
                platform: PlatformKind::Headless,
                coordinate_space: CoordinateSpace::PhysicalPixels,
                should_call_set_scale: false,
                embedding_mode: EmbeddingMode::FloatingWorkerWindow,
                window_api: b"\0",
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResizeRecursionGuard {
    host_resizing: bool,
    plugin_requesting_resize: bool,
    blocked_reentrant_resizes: u64,
}

impl ResizeRecursionGuard {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            host_resizing: false,
            plugin_requesting_resize: false,
            blocked_reentrant_resizes: 0,
        }
    }

    pub fn begin_host_resize(&mut self) -> bool {
        if self.host_resizing || self.plugin_requesting_resize {
            self.blocked_reentrant_resizes = self.blocked_reentrant_resizes.saturating_add(1);
            return false;
        }
        self.host_resizing = true;
        true
    }

    pub fn end_host_resize(&mut self) {
        self.host_resizing = false;
    }

    pub fn begin_plugin_request_resize(&mut self) -> bool {
        if self.host_resizing || self.plugin_requesting_resize {
            self.blocked_reentrant_resizes = self.blocked_reentrant_resizes.saturating_add(1);
            return false;
        }
        self.plugin_requesting_resize = true;
        true
    }

    pub fn end_plugin_request_resize(&mut self) {
        self.plugin_requesting_resize = false;
    }

    #[must_use]
    pub const fn blocked_reentrant_resizes(&self) -> u64 {
        self.blocked_reentrant_resizes
    }

    #[must_use]
    pub const fn is_host_resizing(&self) -> bool {
        self.host_resizing
    }

    #[must_use]
    pub const fn is_plugin_requesting_resize(&self) -> bool {
        self.plugin_requesting_resize
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct EditorSurface {
    lifecycle: EditorLifecycle,
    plan: Option<EditorPlan>,
    resize_guard: ResizeRecursionGuard,
    scale: HiDpiScale,
    size: EditorSize,
    set_scale_calls: u64,
}

impl Default for EditorSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl EditorSurface {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            lifecycle: EditorLifecycle::Closed,
            plan: None,
            resize_guard: ResizeRecursionGuard::new(),
            scale: HiDpiScale { factor: 1.0 },
            size: EditorSize {
                width: 800,
                height: 600,
            },
            set_scale_calls: 0,
        }
    }

    #[must_use]
    pub const fn lifecycle(&self) -> EditorLifecycle {
        self.lifecycle
    }

    #[must_use]
    pub const fn plan(&self) -> Option<EditorPlan> {
        self.plan
    }

    #[must_use]
    pub const fn scale(&self) -> HiDpiScale {
        self.scale
    }

    #[must_use]
    pub const fn size(&self) -> EditorSize {
        self.size
    }

    #[must_use]
    pub const fn set_scale_calls(&self) -> u64 {
        self.set_scale_calls
    }

    #[must_use]
    pub const fn blocked_reentrant_resizes(&self) -> u64 {
        self.resize_guard.blocked_reentrant_resizes()
    }

    pub fn open(
        &mut self,
        parent: RawWindowHandle,
        scale_factor: f32,
        initial_size: EditorSize,
        out_of_process: bool,
    ) -> Result<EditorPlan, PluginError> {
        let scale = HiDpiScale::new(scale_factor)?;
        if initial_size.width == 0 || initial_size.height == 0 {
            return Err(PluginError::EditorError(
                "editor dimensions must be non-zero".to_owned(),
            ));
        }
        let plan = EditorPlan::for_handle(parent, out_of_process);
        if plan.should_call_set_scale {
            self.set_scale_calls = self.set_scale_calls.saturating_add(1);
        }
        self.scale = scale;
        self.size = initial_size;
        self.plan = Some(plan);
        self.lifecycle = match plan.embedding_mode {
            EmbeddingMode::Embedded => EditorLifecycle::OpenEmbedded {
                parent,
                size: initial_size,
                scale,
            },
            EmbeddingMode::FloatingWorkerWindow => EditorLifecycle::OpenFloating {
                size: initial_size,
                scale,
            },
        };
        Ok(plan)
    }

    pub fn on_dpi_changed(&mut self, new_scale_factor: f32) -> Result<bool, PluginError> {
        let new_scale = HiDpiScale::new(new_scale_factor)?;
        let Some(plan) = self.plan else {
            return Err(PluginError::EditorError("editor is not open".to_owned()));
        };
        self.scale = new_scale;
        match &mut self.lifecycle {
            EditorLifecycle::OpenEmbedded { scale, .. }
            | EditorLifecycle::OpenFloating { scale, .. } => *scale = new_scale,
            EditorLifecycle::Closed => {
                return Err(PluginError::EditorError("editor is closed".to_owned()));
            }
        }
        if plan.should_call_set_scale {
            self.set_scale_calls = self.set_scale_calls.saturating_add(1);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn begin_host_resize(&mut self) -> bool {
        self.resize_guard.begin_host_resize()
    }

    /// Must only be called when the matching `begin_host_resize` call returned `true`.
    pub fn end_host_resize(&mut self, applied_size: EditorSize) {
        if !self.resize_guard.is_host_resizing() {
            return;
        }
        self.size = applied_size;
        match &mut self.lifecycle {
            EditorLifecycle::OpenEmbedded { size, .. }
            | EditorLifecycle::OpenFloating { size, .. } => *size = applied_size,
            EditorLifecycle::Closed => {}
        }
        self.resize_guard.end_host_resize();
    }

    pub fn begin_plugin_request_resize(&mut self) -> bool {
        self.resize_guard.begin_plugin_request_resize()
    }

    /// Must only be called when the matching `begin_plugin_request_resize` call returned `true`.
    pub fn end_plugin_request_resize(&mut self, applied_size: EditorSize) {
        if !self.resize_guard.is_plugin_requesting_resize() {
            return;
        }
        self.size = applied_size;
        match &mut self.lifecycle {
            EditorLifecycle::OpenEmbedded { size, .. }
            | EditorLifecycle::OpenFloating { size, .. } => *size = applied_size,
            EditorLifecycle::Closed => {}
        }
        self.resize_guard.end_plugin_request_resize();
    }

    pub fn close(&mut self) {
        self.lifecycle = EditorLifecycle::Closed;
        self.plan = None;
        self.resize_guard.host_resizing = false;
        self.resize_guard.plugin_requesting_resize = false;
    }
}
