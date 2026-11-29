mod brush;
mod error;
mod gesture;
mod harmony;
mod interpret;
mod motion;
mod spatial;
mod stroke;
mod tiles;
mod viewport;

pub use brush::Brush;
pub use error::CanvasError;
pub use gesture::{Gesture, GesturePoint, GestureSample};
pub use harmony::{Harmony, Scale};
pub use motion::{
    CanvasDampingRegime, CanvasMotionPolicy, InertialAxis, InertialSpringSpec, ViewportMotion,
    MAX_MOTION_DT,
};
pub use spatial::{
    CanvasItemId, IntervalEntry, IntervalIndex, MarqueeMode, QueryStats, SpatialEntry, SpatialIndex,
};
pub use stroke::{NoteEvent, Stroke, StrokeId};
pub use tiles::{
    canonical_f32_bits, canonical_f64_bits, DamageResolution, DirtyRegionTracker, TileCacheStats,
    TileCacheTracker, TileCoord, TileFramePlan, TileGrid, TileKey, VisibleTileRange,
    DEFAULT_FULL_REDRAW_THRESHOLD, DEFAULT_MAX_CACHED_TILES, DEFAULT_TILE_SIZE_PX, MAX_DIRTY_RECTS,
    MAX_TILE_SIZE_PX, MIN_TILE_SIZE_PX,
};
pub use viewport::{
    BoundsClampPolicy, CanvasPoint, CanvasRect, CanvasSize, CanvasViewport, DeviceRect, HiDpiScale,
    ViewportLimits, COORDINATE_LIMIT, MAX_CANVAS_ZOOM, MAX_HIDPI_SCALE, MIN_CANVAS_ZOOM,
    MIN_HIDPI_SCALE,
};
