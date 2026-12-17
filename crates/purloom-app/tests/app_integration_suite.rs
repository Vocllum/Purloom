#![allow(dead_code, unused_imports, unused_variables, clippy::all)]

mod e2e_r2_support;
mod export_job_common;
mod lifecycle_support;
mod playback_sim;
mod route_support;
mod sim;
mod studio_e2e_support;
mod studio_exec_support;
mod studio_export_support;
mod studio_fuzz_support;
mod studio_support;
mod table_support;

#[path = "app_cases/a3_recording_take.rs"]
mod a3_recording_take;
#[path = "app_cases/a6_panic_stderr.rs"]
mod a6_panic_stderr;
#[path = "app_cases/a6_pump_recovery.rs"]
mod a6_pump_recovery;
#[path = "app_cases/a6_swallowed_notice.rs"]
mod a6_swallowed_notice;
#[cfg(any(windows, target_os = "macos", feature = "linux-audio"))]
#[path = "app_cases/audio_cpal.rs"]
mod audio_cpal;
#[path = "app_cases/audio_selector.rs"]
mod audio_selector;
#[path = "app_cases/audio_stream.rs"]
mod audio_stream;
#[path = "app_cases/capture_midi_live.rs"]
mod capture_midi_live;
#[path = "app_cases/crash_recovery_live.rs"]
mod crash_recovery_live;
#[path = "app_cases/demo.rs"]
mod demo;
#[path = "app_cases/devices_cli.rs"]
mod devices_cli;
#[path = "app_cases/e2e_r2_cli_lifecycle.rs"]
mod e2e_r2_cli_lifecycle;
#[path = "app_cases/e2e_r2_governance.rs"]
mod e2e_r2_governance;
#[path = "app_cases/e2e_r2_mixing_clips.rs"]
mod e2e_r2_mixing_clips;
#[path = "app_cases/e2e_r2_modular_plugin.rs"]
mod e2e_r2_modular_plugin;
#[path = "app_cases/export_cli.rs"]
mod export_cli;
#[path = "app_cases/export_job.rs"]
mod export_job;
#[path = "app_cases/export_job_hostile.rs"]
mod export_job_hostile;
#[path = "app_cases/export_notice.rs"]
mod export_notice;
#[path = "app_cases/hal_r2_audio.rs"]
mod hal_r2_audio;
#[path = "app_cases/hal_r2_midi.rs"]
mod hal_r2_midi;
#[path = "app_cases/import_loss_report.rs"]
mod import_loss_report;
#[path = "app_cases/lifecycle_batch.rs"]
mod lifecycle_batch;
#[path = "app_cases/lifecycle_guard.rs"]
mod lifecycle_guard;
#[path = "app_cases/lifecycle_import.rs"]
mod lifecycle_import;
#[path = "app_cases/lifecycle_paths.rs"]
mod lifecycle_paths;
#[path = "app_cases/lifecycle_texts.rs"]
mod lifecycle_texts;
#[path = "app_cases/lifecycle_worker.rs"]
mod lifecycle_worker;
#[path = "app_cases/live_plugin_pdc.rs"]
mod live_plugin_pdc;
#[path = "app_cases/m3_studio_ops.rs"]
mod m3_studio_ops;
#[path = "app_cases/midi_inputs.rs"]
mod midi_inputs;
#[cfg(any(windows, target_os = "macos", feature = "linux-audio"))]
#[path = "app_cases/midir_backend.rs"]
mod midir_backend;
#[path = "app_cases/play_device.rs"]
mod play_device;
#[path = "app_cases/play_project.rs"]
mod play_project;
#[path = "app_cases/playback_equals_export.rs"]
mod playback_equals_export;
#[path = "app_cases/playback_live.rs"]
mod playback_live;
#[path = "app_cases/playback_policy.rs"]
mod playback_policy;
#[path = "app_cases/playback_r2_cli.rs"]
mod playback_r2_cli;
#[path = "app_cases/playback_r2_time_map.rs"]
mod playback_r2_time_map;
#[path = "app_cases/playback_route.rs"]
mod playback_route;
#[path = "app_cases/playback_route_edges.rs"]
mod playback_route_edges;
#[path = "app_cases/playback_scale.rs"]
mod playback_scale;
#[path = "app_cases/playback_time.rs"]
mod playback_time;
#[path = "app_cases/playback_transport.rs"]
mod playback_transport;
#[path = "app_cases/q6_recording_panic_salvage.rs"]
mod q6_recording_panic_salvage;
#[path = "app_cases/r3_interchange_recovery.rs"]
mod r3_interchange_recovery;
#[path = "app_cases/r3_loom_workflow.rs"]
mod r3_loom_workflow;
#[path = "app_cases/r4_freeze_bounce.rs"]
mod r4_freeze_bounce;
#[path = "app_cases/r4_midi_auto_record.rs"]
mod r4_midi_auto_record;
#[path = "app_cases/r4_take_loop_comping.rs"]
mod r4_take_loop_comping;
#[path = "app_cases/sample_project.rs"]
mod sample_project;
#[path = "app_cases/session.rs"]
mod session;
#[path = "app_cases/session_preview.rs"]
mod session_preview;
#[path = "app_cases/studio_exec.rs"]
mod studio_exec;
#[path = "app_cases/studio_exec_hostile.rs"]
mod studio_exec_hostile;
#[path = "app_cases/studio_exec_races.rs"]
mod studio_exec_races;
#[path = "app_cases/studio_export_races.rs"]
mod studio_export_races;
#[path = "app_cases/studio_export_range.rs"]
mod studio_export_range;
#[path = "app_cases/studio_fuzz.rs"]
mod studio_fuzz;
#[path = "app_cases/studio_lifecycle.rs"]
mod studio_lifecycle;
#[path = "app_cases/studio_lifecycle_stream.rs"]
mod studio_lifecycle_stream;
#[path = "app_cases/studio_preview.rs"]
mod studio_preview;
#[path = "app_cases/studio_suite_races.rs"]
mod studio_suite_races;
#[path = "app_cases/studio_table_route.rs"]
mod studio_table_route;
#[path = "app_cases/studio_user_suites.rs"]
mod studio_user_suites;
#[path = "app_cases/table_route.rs"]
mod table_route;
#[path = "app_cases/table_route_alloc.rs"]
mod table_route_alloc;
#[path = "app_cases/table_route_edges.rs"]
mod table_route_edges;
#[path = "app_cases/table_route_gaps.rs"]
mod table_route_gaps;
#[path = "app_cases/take_audition_live.rs"]
mod take_audition_live;
#[path = "app_cases/ui_snapshot.rs"]
mod ui_snapshot;
#[path = "app_cases/waveform_wake.rs"]
mod waveform_wake;
#[path = "app_cases/window_args.rs"]
mod window_args;
