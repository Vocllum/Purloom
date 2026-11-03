mod engine;
mod offline;
mod plan;
mod processor;
mod voice;

pub use engine::{Engine, EngineConfig, EngineError};
pub use offline::render_offline;
pub use plan::{Instrument, PlanError, PlanNote, PlanTrack, RenderPlan};
pub use processor::Processor;

#[cfg(windows)]
pub mod wasapi {
    //! Windows-only WASAPI output stub.
}

#[cfg(test)]
mod tests {
    #[test]
    fn crate_name_matches_manifest() {
        assert_eq!(env!("CARGO_PKG_NAME"), "purloom-engine");
    }
}
