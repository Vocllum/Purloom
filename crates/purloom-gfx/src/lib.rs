mod backend;
mod cache;
mod damage;
mod geometry;
#[cfg(feature = "wgpu")]
pub mod gpu;
mod motion;
mod raster;
mod scene;

#[cfg(feature = "wgpu")]
pub use backend::wgpu_scaffold::{
    WgpuBackend, WgpuBackendConfig, WgpuPowerPreference, WgpuPresentMode, WgpuSurfaceState,
    WgpuUploadPlan,
};
pub use backend::{BackendStats, Compositor, CpuSkiaBackend, GfxBackend};
pub use cache::{
    CacheStats, CachedLayer, FrameLifecycle, FrameLifecycleError, FrameState, FrameTicket,
    RetainedLayerCache, RetainedLayerKey, DEFAULT_CACHE_MAX_BYTES, DEFAULT_CACHE_MAX_ENTRIES,
};
pub use damage::{
    DamagePlan, DamageRegionSet, DeviceDamage, DEFAULT_FULL_REDRAW_THRESHOLD, MAX_DAMAGE_RECTS,
};
pub use geometry::{Color, IRect, Point, Rect};
#[cfg(feature = "wgpu")]
pub use gpu::{GpuContext, GpuFrameTimings, GpuRenderer, GpuSurface};
pub use motion::{
    DampingRegime, MotionPolicy, Spring, Spring2D, SpringRect, SpringSpec, MAX_SPRING_DT,
};
pub use raster::{rasterize, Image, RasterError};
pub use scene::{
    hash_commands, hash_scene, Backdrop, Bitmap, Command, FrameScene, HighFreqOverlay, ImageFilter,
    ImageFit, LayerId, LayerKey, LineCapStyle, LineJoinStyle, Mask, OverlayScene, PathData,
    PathVerb, RetainedLayer, RibbonPoint, Scene, StrokeStyle, ZBand,
};
