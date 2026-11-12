mod chain_state;
mod compile;
mod demo;
mod export;
mod picture;
#[cfg(windows)]
mod shell;
mod sketch;
mod snapshot;
mod wav;

pub use chain_state::apply_chain_action;
pub use compile::compile;
pub use demo::{write_demo, DemoError, DemoReport};
pub use export::{export_command, parse_export_args, ExportArgs, EXPORT_USAGE};
pub use picture::paint;
#[cfg(windows)]
pub use shell::{run_window, ShellError};
pub use sketch::{demo_sketch, Layer, Sketch};
pub use snapshot::{
    render_device_chain, sample_chain, write_ui_snapshot, SNAPSHOT_HEIGHT, SNAPSHOT_WIDTH,
};
pub use wav::encode_wav;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    #[test]
    fn crate_name_matches_manifest() {
        assert_eq!(env!("CARGO_PKG_NAME"), "purloom-app");
    }
}
