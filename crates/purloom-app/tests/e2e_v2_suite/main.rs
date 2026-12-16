//! 4-Tier Opaque-Box E2E Verification Suite for Purloom Studio v2 (`lotus/r2-progression`).
//!
//! Coverage across all 18 `PROJECT.md` features:
//! - Tier 1 (`tier1.rs`): 90 feature smoke tests (5 per feature F01..F18)
//! - Tier 2 (`tier2.rs`): 90 boundary & invalid-input tests (5 per feature F01..F18)
//! - Tier 3 (`tier3.rs`): 18 pairwise cross-feature combination tests
//! - Tier 4 (`tier4.rs`): 10 real-world production & 4K GPU telemetry scenarios
//!
//! All tests enforce `PURLOOM_AUDIO=null` / `Services::null` (zero audible sound per D25)
//! and clean up temporary directories on drop.

mod audio_clip_mute;
mod clip_dock;
mod clip_edges;
mod comp_phase;
mod dock_scroll;
mod dock_value;
mod harness;
mod loop_split;
mod mpe_render;
mod multi_clip;
mod phase2_loops;
mod piano_expression;
mod production_flow;
mod selection_bar_hints;
mod selection_commands;
mod tier1;
mod tier2;
mod tier3;
mod tier4;
mod time_selection;
mod wp1d_responsive_and_containers;
