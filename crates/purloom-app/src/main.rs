use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use purloom_app::lifecycle::{project_file, project_folder, resolve_input_project_file};
use purloom_app::studio::interchange::import_project_dawproject_in_folder;
use purloom_app::studio::{
    export_project_dawproject, export_project_smf, import_project_smf, interchange,
    loss_report_to_json, missing_plugin_placeholder_records, project_summary_counts,
};
use purloom_app::{
    devices_command, enumerate_output_devices, export_command, parse_export_args, play_command,
    sample_project_command, snapshot_command, window_command, write_demo, DeviceListing, ExportEnd,
    ExportJob, ExportRequest, VERSION,
};
use purloom_audio_io::{AssetStore, DEFAULT_BUDGET_BYTES};
use purloom_core::{open_project, save_new_atomic, AssetStatus, Project, SendTap, TrackKind};
use purloom_devices::ModuleRegistry;
use purloom_engine::{
    audible_errors, compile, negotiate, prepare_assets, BufferChoice, DeviceFormat, ExportRange,
    Preference,
};
use purloom_interchange::{AllPluginsUnavailable, SmfExportOptions, SmfImportOptions, PPQ};
use serde_json::{json, Value};

const USAGE: &str = "usage: purloom [demo <output-dir> | ui-snapshot <output-dir> [--project <folder>] | inspect <project> [--json] [--compile] | export <project> <out.wav> [options] [--json] | export-dawproject <project> <out.dawproject> [--json] | import-dawproject <in.dawproject> <out.purloom> [--json] | export-midi <project> <out.mid|out.ump> [--format 0|1|2|ump1|ump2] [--ppq N] [--json] | import-midi <in.mid|in.ump> <out.purloom> [--format smf|ump] [--json] | play <project> [options] | devices | devices --json | sample-project <dir> | window [<project-folder>] [--frames N] [--exit]]\nwithout arguments purloom opens the window; a project folder alone opens it too; --version prints the version";

fn main() -> ExitCode {
    purloom_engine::install_audio_panic_hook();
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => ExitCode::from(window_command(
            &Vec::<OsString>::new(),
            &mut io::stdout(),
            &mut io::stderr(),
        )),
        [folder] if opens_as_folder(folder) => ExitCode::from(window_command(
            std::slice::from_ref(folder),
            &mut io::stdout(),
            &mut io::stderr(),
        )),
        [command, rest @ ..] if command == "ui-snapshot" => {
            ExitCode::from(snapshot_command(rest, &mut io::stdout(), &mut io::stderr()))
        }
        [command, rest @ ..] if command == "window" => {
            ExitCode::from(window_command(rest, &mut io::stdout(), &mut io::stderr()))
        }
        _ => {
            let text: Option<Vec<String>> = args
                .iter()
                .map(|arg| arg.to_str().map(str::to_owned))
                .collect();
            match text {
                Some(args) => text_command(&args),
                None => {
                    eprintln!("purloom: this command takes only arguments in UTF-8");
                    ExitCode::from(2)
                }
            }
        }
    }
}

const COMMANDS: [&str; 12] = [
    "demo",
    "devices",
    "export",
    "export-dawproject",
    "export-midi",
    "import-dawproject",
    "import-midi",
    "inspect",
    "play",
    "sample-project",
    "ui-snapshot",
    "window",
];

fn opens_as_folder(argument: &OsString) -> bool {
    let named = argument
        .to_str()
        .is_some_and(|text| COMMANDS.contains(&text));
    !named && Path::new(argument).is_dir()
}

fn text_command(args: &[String]) -> ExitCode {
    match args {
        [flag] if flag == "--version" => {
            println!("Purloom Studio {VERSION}");
            ExitCode::SUCCESS
        }
        [command, dir] if command == "demo" => match write_demo(Path::new(dir)) {
            Ok(report) => {
                print!("{report}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("demo failed: {error}");
                ExitCode::FAILURE
            }
        },
        [command, rest @ ..] if command == "export" => ExitCode::from(export_cli_command(
            rest,
            &mut io::stdout(),
            &mut io::stderr(),
        )),
        [command, rest @ ..] if command == "export-dawproject" => ExitCode::from(
            export_dawproject_cli_command(rest, &mut io::stdout(), &mut io::stderr()),
        ),
        [command, rest @ ..] if command == "import-dawproject" => ExitCode::from(
            import_dawproject_cli_command(rest, &mut io::stdout(), &mut io::stderr()),
        ),
        [command, rest @ ..] if command == "export-midi" => ExitCode::from(
            export_midi_cli_command(rest, &mut io::stdout(), &mut io::stderr()),
        ),
        [command, rest @ ..] if command == "import-midi" => ExitCode::from(
            import_midi_cli_command(rest, &mut io::stdout(), &mut io::stderr()),
        ),
        [command, rest @ ..] if command == "inspect" => ExitCode::from(inspect_cli_command(
            rest,
            &mut io::stdout(),
            &mut io::stderr(),
        )),
        [command, rest @ ..] if command == "play" => {
            ExitCode::from(play_command(rest, &mut io::stdout(), &mut io::stderr()))
        }
        [command, rest @ ..] if command == "devices" => ExitCode::from(devices_cli_command(
            rest,
            &mut io::stdout(),
            &mut io::stderr(),
        )),
        [command, rest @ ..] if command == "sample-project" => ExitCode::from(
            sample_project_command(rest, &mut io::stdout(), &mut io::stderr()),
        ),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn devices_cli_command(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    match args {
        [] => devices_command(stdout),
        [flag] if flag == "--json" => {
            let value = devices_listing_to_json(&enumerate_output_devices());
            write_json_line(stdout, &value)
        }
        _ => {
            let _ = writeln!(stderr, "{USAGE}");
            2
        }
    }
}

fn devices_listing_to_json(listing: &DeviceListing) -> Value {
    match listing {
        DeviceListing::NotBuilt => json!({
            "status": "not_built",
            "devices": [],
        }),
        DeviceListing::Unavailable(reason) => json!({
            "status": "unavailable",
            "reason": reason,
            "devices": [],
        }),
        DeviceListing::Devices(devices) => {
            let entries: Vec<Value> = devices
                .iter()
                .map(|device| {
                    let (caps_ok, caps_error, negotiated_choice, negotiate_error) = match &device
                        .caps
                    {
                        Ok(caps) => match negotiate(caps, &Preference::default()) {
                            Ok(choice) => (
                                true,
                                Value::Null,
                                json!({
                                    "rate": choice.rate,
                                    "channels": choice.channels,
                                    "format": match choice.format {
                                        DeviceFormat::F32 => "f32",
                                        DeviceFormat::I32 => "i32",
                                        DeviceFormat::I16 => "i16",
                                    },
                                    "buffer": match choice.buffer {
                                        BufferChoice::Default => json!("default"),
                                        BufferChoice::Fixed(frames) => json!(frames),
                                    },
                                }),
                                Value::Null,
                            ),
                            Err(err) => (true, Value::Null, Value::Null, json!(err.to_string())),
                        },
                        Err(reason) => (false, json!(reason), Value::Null, Value::Null),
                    };
                    json!({
                        "id": device.id,
                        "description": device.description,
                        "is_default": device.is_default,
                        "default_config": device.default_config,
                        "caps_ok": caps_ok,
                        "caps_error": caps_error,
                        "negotiated_choice": negotiated_choice,
                        "negotiate_error": negotiate_error,
                    })
                })
                .collect();
            json!({
                "status": "ok",
                "count": entries.len(),
                "devices": entries,
            })
        }
    }
}

fn strip_json_export_flag(args: &[String]) -> Result<(bool, Vec<String>), String> {
    let mut json_count = 0_usize;
    let mut filtered = Vec::with_capacity(args.len());
    let mut expect_value = false;
    for arg in args {
        if expect_value {
            filtered.push(arg.clone());
            expect_value = false;
            continue;
        }
        if arg == "--json" {
            json_count += 1;
            continue;
        }
        if matches!(
            arg.as_str(),
            "--rate" | "--format" | "--dither" | "--budget"
        ) {
            expect_value = true;
        }
        filtered.push(arg.clone());
    }
    if json_count > 1 {
        return Err("--json is given twice".to_owned());
    }
    Ok((json_count == 1, filtered))
}

fn export_cli_command(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    let (json_mode, filtered) = match strip_json_export_flag(args) {
        Ok(result) => result,
        Err(message) => {
            let _ = writeln!(stderr, "{message}\n{USAGE}");
            return 2;
        }
    };
    if !json_mode {
        return export_command(args, stdout, stderr);
    }

    let mut parsed = match parse_export_args(&filtered) {
        Ok(parsed) => parsed,
        Err(message) => {
            let _ = writeln!(stderr, "{message}\n{USAGE}");
            return write_export_json_error(stdout, "usage", 2, &message);
        }
    };

    parsed.project = resolve_input_project_file(&parsed.project);
    let opened = match open_project(&parsed.project) {
        Ok(opened) => opened,
        Err(error) => {
            let message = format!("cannot open {}: {error}", parsed.project.display());
            let _ = writeln!(stderr, "export failed: {message}");
            return write_export_json_error(stdout, "open", 1, &message);
        }
    };

    let request = ExportRequest {
        output: parsed.output.clone(),
        engine_rate: opened.project.preferred_sample_rate(),
        rate: parsed.rate,
        format: parsed.format,
        dither: parsed.dither,
        range: ExportRange::Arrangement,
    };

    let mut job = match ExportJob::start_configured(
        opened.project,
        parsed.project.clone(),
        request,
        Arc::new(|| {}),
        parsed.asset_budget_bytes,
        parsed.allow_unavailable,
    ) {
        Ok(job) => job,
        Err(message) => {
            let (kind, exit_code) = if message.contains("choose another output") {
                ("usage", 2)
            } else {
                ("start", 1)
            };
            let _ = writeln!(stderr, "export failed: {message}");
            return write_export_json_error(stdout, kind, exit_code, &message);
        }
    };

    let end = job.wait().unwrap_or_else(|| {
        ExportEnd::Failed(vec!["the export stopped without a result".to_owned()])
    });
    let mut payload = end.to_json();
    let exit_code: u8 = match &end {
        ExportEnd::Finished(summary) => {
            if summary.audible_errors == 0 || parsed.allow_unavailable {
                0
            } else {
                1
            }
        }
        ExportEnd::Cancelled | ExportEnd::Failed(_) => 1,
    };
    payload["exit_code"] = json!(exit_code);
    payload["allow_unavailable"] = json!(parsed.allow_unavailable);
    if write_json_line(stdout, &payload) != 0 {
        return 1;
    }
    exit_code
}

fn write_export_json_error(stdout: &mut dyn Write, kind: &str, exit_code: u8, message: &str) -> u8 {
    let _ = write_json_line(
        stdout,
        &json!({
            "status": "error",
            "kind": kind,
            "exit_code": exit_code,
            "error": message,
        }),
    );
    exit_code
}

#[derive(Debug, PartialEq, Eq)]
struct InspectArgs {
    project: String,
    json: bool,
    compile: bool,
}

fn parse_inspect_args(args: &[String]) -> Result<InspectArgs, String> {
    let mut json = false;
    let mut compile_flag = false;
    let mut positional: Option<String> = None;

    for arg in args {
        match arg.as_str() {
            "--json" => {
                if json {
                    return Err("--json is given twice".to_owned());
                }
                json = true;
            }
            "--compile" => {
                if compile_flag {
                    return Err("--compile is given twice".to_owned());
                }
                compile_flag = true;
            }
            other if other.starts_with("--") => return Err(format!("unknown option {other}")),
            _ => {
                if positional.is_some() {
                    return Err("expected exactly one <project> argument".to_owned());
                }
                positional = Some(arg.clone());
            }
        }
    }

    let Some(project) = positional else {
        return Err("expected <project> argument".to_owned());
    };
    Ok(InspectArgs {
        project,
        json,
        compile: compile_flag,
    })
}

fn inspect_cli_command(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    let parsed = match parse_inspect_args(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            let _ = writeln!(stderr, "{message}\n{USAGE}");
            return 2;
        }
    };

    let project_file = resolve_input_project_file(Path::new(&parsed.project));
    let project_path = project_file.as_path();
    let opened = match open_project(project_path) {
        Ok(opened) => opened,
        Err(error) => {
            let message = format!("cannot open {}: {error}", project_path.display());
            if parsed.json {
                let _ = write_json_line(
                    stdout,
                    &json!({
                        "status": "error",
                        "exit_code": 1,
                        "error": message,
                    }),
                );
            }
            let _ = writeln!(stderr, "inspect failed: {message}");
            return 1;
        }
    };

    let (report, exit_code) = build_inspect_report(
        &opened.project,
        &opened.asset_statuses,
        project_path,
        parsed.compile,
    );
    if parsed.json {
        if write_json_line(stdout, &report) != 0 {
            return 1;
        }
    } else if write_inspect_human(stdout, &report).is_err() {
        return 1;
    }
    exit_code
}

fn build_inspect_report(
    project: &Project,
    asset_statuses: &std::collections::BTreeMap<purloom_core::AssetId, AssetStatus>,
    project_path: &Path,
    run_compile: bool,
) -> (Value, u8) {
    let tracks = project.tracks();
    let (topo_ok, topo_order, topo_error) = match project.topological_mix_order() {
        Ok(order) => (
            true,
            json!(order.into_iter().map(|id| id.0).collect::<Vec<_>>()),
            Value::Null,
        ),
        Err(error) => (false, Value::Null, json!(error.to_string())),
    };
    let (index_ok, index_error) = match project.check_index() {
        Ok(()) => (true, Value::Null),
        Err(error) => (false, json!(error)),
    };

    let tempo_changes: Vec<Value> = project
        .tempo_map()
        .changes()
        .map(|(tick, tempo)| {
            json!({
                "tick": tick.0,
                "milli_bpm": tempo.milli_bpm(),
                "bpm": tempo.bpm(),
            })
        })
        .collect();
    let meter_changes: Vec<Value> = project
        .meter_map()
        .entries()
        .iter()
        .map(|(tick, meter)| {
            json!({
                "tick": tick.0,
                "numerator": meter.numerator(),
                "denominator": meter.denominator(),
            })
        })
        .collect();
    let track_list: Vec<Value> = tracks
        .iter()
        .map(|track| {
            json!({
                "id": track.id.0,
                "name": track.name,
                "kind": match track.kind {
                    TrackKind::AudioOrInstrument => "audio_or_instrument",
                    TrackKind::Group => "group",
                    TrackKind::Return => "return",
                    TrackKind::Master => "master",
                },
                "parent_group": track.parent_group.map(|id| id.0),
                "mix": {
                    "gain": track.mix.gain,
                    "pan": track.mix.pan,
                    "mute": track.mix.mute,
                    "solo": track.mix.solo,
                },
                "device_count": track.devices.len(),
                "sends": track.sends.iter().map(|send| {
                    json!({
                        "target": send.target.0,
                        "gain": send.gain,
                        "tap": match send.tap {
                            SendTap::PreFader => "pre_fader",
                            SendTap::PostFader => "post_fader",
                        },
                        "enabled": send.enabled,
                    })
                }).collect::<Vec<_>>(),
            })
        })
        .collect();
    let asset_list: Vec<Value> = project
        .assets()
        .values()
        .map(|asset| {
            let status = match asset_statuses.get(&asset.id) {
                Some(AssetStatus::Ok) | None => "ok",
                Some(AssetStatus::Missing) => "missing",
                Some(AssetStatus::HashMismatch) => "hash_mismatch",
                Some(AssetStatus::Unreadable(_)) => "unreadable",
            };
            json!({
                "id": asset.id.0,
                "rel_path": asset.rel_path,
                "channels": asset.channels,
                "sample_rate": asset.sample_rate,
                "frames": asset.frames,
                "status": status,
            })
        })
        .collect();

    let mut compile_ok = true;
    let compile_json = if run_compile {
        let rate = project.preferred_sample_rate();
        let media_root = project_folder(project_path);
        let mut store = AssetStore::new(media_root.to_path_buf(), DEFAULT_BUDGET_BYTES);
        let registry = ModuleRegistry::builtin();
        match prepare_assets(project, &mut store, rate)
            .and_then(|()| compile(project, &store, &registry, rate))
        {
            Ok(compiled) => {
                let audible = audible_errors(project, &compiled.diagnostics).len();
                let diags: Vec<Value> = compiled
                    .diagnostics
                    .iter()
                    .map(|diag| {
                        json!({
                            "severity": format!("{:?}", diag.severity),
                            "subject": format!("{:?}", diag.subject),
                            "kind": format!("{:?}", diag.kind),
                        })
                    })
                    .collect();
                json!({
                    "ok": true,
                    "rate": rate,
                    "content_end": compiled.content_end,
                    "tail_frames": compiled.tail_frames,
                    "audible_errors": audible,
                    "diagnostic_count": diags.len(),
                    "diagnostics": diags,
                })
            }
            Err(error) => {
                compile_ok = false;
                json!({
                    "ok": false,
                    "rate": rate,
                    "error": error.to_string(),
                })
            }
        }
    } else {
        Value::Null
    };

    let healthy = topo_ok && index_ok && compile_ok;
    let exit_code = if healthy { 0 } else { 1 };
    let cue = project.cue_routing();
    let edge_fades = project.edge_fades();

    let report = json!({
        "status": if healthy { "ok" } else { "error" },
        "exit_code": exit_code,
        "sample_rate": project.preferred_sample_rate(),
        "tempo_changes": tempo_changes,
        "meter_changes": meter_changes,
        "loop_range": project.loop_range().map(|r| json!({"start": r.start.0, "end": r.end.0})),
        "edge_fades": {
            "length_us": edge_fades.length_us,
            "mode": format!("{:?}", edge_fades.mode),
        },
        "counts": {
            "tracks": tracks.len(),
            "assets": project.assets().len(),
            "audio_clips": project.clips().len(),
            "note_clips": project.note_clips().len(),
            "lanes": project.lanes().len(),
            "launcher_slots": project.launcher_slots().len(),
            "clip_pools": project.clip_pools().len(),
            "containers": project.containers().len(),
            "take_lanes": project.take_lanes().len(),
        },
        "topological_mix_order": {
            "ok": topo_ok,
            "order": topo_order,
            "error": topo_error,
        },
        "index_check": {
            "ok": index_ok,
            "error": index_error,
        },
        "cue_routing": {
            "output_bus": cue.output_bus.map(|id| id.0),
            "gain": cue.gain,
            "mute": cue.mute,
            "solo_exclusive": cue.solo_exclusive,
            "cued_tracks": cue.cued_tracks.iter().map(|id| id.0).collect::<Vec<_>>(),
        },
        "tracks": track_list,
        "assets": asset_list,
        "compile": compile_json,
    });
    (report, exit_code)
}

fn write_inspect_human(stdout: &mut dyn Write, report: &Value) -> io::Result<()> {
    writeln!(
        stdout,
        "project: {} Hz | tracks {} | assets {} | audio clips {} | note clips {} | lanes {}",
        report["sample_rate"],
        report["counts"]["tracks"],
        report["counts"]["assets"],
        report["counts"]["audio_clips"],
        report["counts"]["note_clips"],
        report["counts"]["lanes"],
    )?;
    writeln!(
        stdout,
        "index check: {} | routing check: {}",
        if report["index_check"]["ok"] == true {
            "ok"
        } else {
            "failed"
        },
        if report["topological_mix_order"]["ok"] == true {
            "ok"
        } else {
            "failed"
        },
    )?;
    if !report["compile"].is_null() {
        if report["compile"]["ok"] == true {
            writeln!(
                stdout,
                "compile: ok ({} Hz, content_end {}, tail_frames {}, audible_errors {})",
                report["compile"]["rate"],
                report["compile"]["content_end"],
                report["compile"]["tail_frames"],
                report["compile"]["audible_errors"],
            )?;
        } else {
            writeln!(stdout, "compile: error {}", report["compile"]["error"])?;
        }
    }
    Ok(())
}

fn write_json_line(out: &mut dyn Write, value: &Value) -> u8 {
    let written = serde_json::to_writer(&mut *out, value)
        .map_err(io::Error::other)
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush());
    u8::from(written.is_err())
}

fn resolve_output_project_file(path: &Path) -> PathBuf {
    let is_purloom = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("purloom"));
    if is_purloom {
        path.to_path_buf()
    } else {
        project_file(path)
    }
}

fn imported_project_collision(path: &Path) -> String {
    format!(
        "cannot save {}: destination exists; choose a new project",
        path.display()
    )
}

fn save_imported_project(project: &Project, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
    }
    match save_new_atomic(project, path) {
        Ok(true) => Ok(()),
        Ok(false) => Err(imported_project_collision(path)),
        Err(err) => Err(format!("cannot save {}: {err}", path.display())),
    }
}

fn write_interchange_error(
    command: &str,
    kind: &str,
    exit_code: u8,
    message: &str,
    json_mode: bool,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    let _ = writeln!(stderr, "{command} failed: {message}");
    if json_mode {
        let _ = write_json_line(
            stdout,
            &json!({
                "status": "error",
                "command": command,
                "kind": kind,
                "exit_code": exit_code,
                "error": message,
            }),
        );
    }
    exit_code
}

#[derive(Debug, PartialEq, Eq)]
struct TwoPathArgs {
    input: String,
    output: String,
    json: bool,
}

fn parse_two_path_args(args: &[String], usage_label: &str) -> Result<TwoPathArgs, String> {
    let mut json = false;
    let mut positionals: Vec<String> = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--json" => {
                if json {
                    return Err("--json is given twice".to_owned());
                }
                json = true;
            }
            other if other.starts_with("--") => return Err(format!("unknown option {other}")),
            _ => positionals.push(arg.clone()),
        }
    }
    if positionals.len() != 2 {
        return Err(format!("expected {usage_label}"));
    }
    Ok(TwoPathArgs {
        input: positionals.remove(0),
        output: positionals.remove(0),
        json,
    })
}

fn export_dawproject_cli_command(
    args: &[String],
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    let parsed = match parse_two_path_args(args, "<project> <out.dawproject>") {
        Ok(parsed) => parsed,
        Err(message) => {
            let _ = writeln!(stderr, "{message}\n{USAGE}");
            return 2;
        }
    };

    let input_file = resolve_input_project_file(Path::new(&parsed.input));
    let opened = match open_project(&input_file) {
        Ok(opened) => opened,
        Err(err) => {
            return write_interchange_error(
                "export-dawproject",
                "open",
                1,
                &format!("cannot open {}: {err}", input_file.display()),
                parsed.json,
                stdout,
                stderr,
            );
        }
    };

    let output_path = Path::new(&parsed.output);
    let media_root = project_folder(&input_file);
    let report = match export_project_dawproject(&opened.project, Some(media_root), output_path) {
        Ok(report) => report,
        Err(err) => {
            return write_interchange_error(
                "export-dawproject",
                "export",
                1,
                &err.to_string(),
                parsed.json,
                stdout,
                stderr,
            );
        }
    };

    let (tracks, note_clips, notes) = project_summary_counts(&opened.project);
    let placeholders = missing_plugin_placeholder_records(&opened.project);
    if parsed.json {
        write_json_line(
            stdout,
            &json!({
                "status": "ok",
                "command": "export-dawproject",
                "exit_code": 0,
                "input": input_file.display().to_string(),
                "output": output_path.display().to_string(),
                "tracks": tracks,
                "note_clips": note_clips,
                "notes": notes,
                "placeholder_count": placeholders.len(),
                "missing_plugin_placeholders": placeholders,
                "loss_report": loss_report_to_json(&report),
            }),
        )
    } else {
        let written = writeln!(
            stdout,
            "exported {} ({tracks} tracks, {note_clips} note clips, {notes} notes, {} loss items, {} missing-plugin placeholders)",
            output_path.display(),
            report.items.len(),
            placeholders.len(),
        );
        u8::from(written.is_err())
    }
}

fn import_dawproject_cli_command(
    args: &[String],
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    let parsed = match parse_two_path_args(args, "<in.dawproject> <out.purloom>") {
        Ok(parsed) => parsed,
        Err(message) => {
            let _ = writeln!(stderr, "{message}\n{USAGE}");
            return 2;
        }
    };

    let input_path = Path::new(&parsed.input);
    let output_file = resolve_output_project_file(Path::new(&parsed.output));
    let conflict = match fs::symlink_metadata(&output_file) {
        Ok(_) => Some(imported_project_collision(&output_file)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => Some(format!("cannot inspect {}: {err}", output_file.display())),
    };
    if let Some(message) = conflict {
        return write_interchange_error(
            "import-dawproject",
            "save",
            1,
            &message,
            parsed.json,
            stdout,
            stderr,
        );
    }
    let (project, _, report) = match import_project_dawproject_in_folder(
        input_path,
        project_folder(&output_file),
        &AllPluginsUnavailable,
    ) {
        Ok(res) => res,
        Err(err) => {
            return write_interchange_error(
                "import-dawproject",
                "import",
                1,
                &err.to_string(),
                parsed.json,
                stdout,
                stderr,
            );
        }
    };

    if let Err(message) = save_imported_project(&project, &output_file) {
        return write_interchange_error(
            "import-dawproject",
            "save",
            1,
            &message,
            parsed.json,
            stdout,
            stderr,
        );
    }

    let (tracks, note_clips, notes) = project_summary_counts(&project);
    let placeholders = missing_plugin_placeholder_records(&project);
    if parsed.json {
        write_json_line(
            stdout,
            &json!({
                "status": "ok",
                "command": "import-dawproject",
                "exit_code": 0,
                "input": input_path.display().to_string(),
                "output": output_file.display().to_string(),
                "tracks": tracks,
                "note_clips": note_clips,
                "notes": notes,
                "placeholder_count": placeholders.len(),
                "missing_plugin_placeholders": placeholders,
                "loss_report": loss_report_to_json(&report),
            }),
        )
    } else {
        let mut written = writeln!(
            stdout,
            "imported {} -> {} ({tracks} tracks, {note_clips} note clips, {notes} notes, {} loss items, {} missing-plugin placeholders)",
            input_path.display(),
            output_file.display(),
            report.items.len(),
            placeholders.len(),
        );
        if written.is_ok() {
            for line in purloom_app::studio::interchange::format_loss_report_text_lines(&report, 10)
            {
                written = writeln!(stdout, "{line}");
                if written.is_err() {
                    break;
                }
            }
        }
        u8::from(written.is_err())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MidiExportFormat {
    Smf(u16),
    UmpMidi1,
    UmpMidi2,
}

#[derive(Debug, PartialEq, Eq)]
struct ExportMidiArgs {
    project: String,
    output: String,
    format: Option<MidiExportFormat>,
    ppq: u16,
    json: bool,
}

fn parse_export_midi_args(args: &[String]) -> Result<ExportMidiArgs, String> {
    let mut json = false;
    let mut format = None;
    let mut ppq: u16 = PPQ as u16;
    let mut positionals: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => {
                if json {
                    return Err("--json is given twice".to_owned());
                }
                json = true;
            }
            "--format" => {
                i += 1;
                let Some(val) = args.get(i) else {
                    return Err("--format requires a value (0|1|2|ump1|ump2)".to_owned());
                };
                format = Some(match val.as_str() {
                    "0" | "smf0" => MidiExportFormat::Smf(0),
                    "1" | "smf1" => MidiExportFormat::Smf(1),
                    "2" | "smf2" => MidiExportFormat::Smf(2),
                    "ump1" => MidiExportFormat::UmpMidi1,
                    "ump2" | "ump" => MidiExportFormat::UmpMidi2,
                    other => {
                        return Err(format!(
                            "unsupported MIDI format '{other}' (expected 0, 1, 2, ump1, or ump2)"
                        ));
                    }
                });
            }
            "--ppq" => {
                i += 1;
                let Some(val) = args.get(i) else {
                    return Err("--ppq requires a positive integer".to_owned());
                };
                ppq = val
                    .parse::<u16>()
                    .ok()
                    .filter(|&v| v > 0 && v <= 0x7FFF)
                    .ok_or_else(|| format!("invalid --ppq value '{val}'"))?;
            }
            other if other.starts_with("--") => return Err(format!("unknown option {other}")),
            _ => positionals.push(args[i].clone()),
        }
        i += 1;
    }
    if positionals.len() != 2 {
        return Err("expected <project> <out.mid|out.ump>".to_owned());
    }
    Ok(ExportMidiArgs {
        project: positionals.remove(0),
        output: positionals.remove(0),
        format,
        ppq,
        json,
    })
}

fn export_midi_cli_command(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    let parsed = match parse_export_midi_args(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            let _ = writeln!(stderr, "{message}\n{USAGE}");
            return 2;
        }
    };

    let input_file = resolve_input_project_file(Path::new(&parsed.project));
    let opened = match open_project(&input_file) {
        Ok(opened) => opened,
        Err(err) => {
            return write_interchange_error(
                "export-midi",
                "open",
                1,
                &format!("cannot open {}: {err}", input_file.display()),
                parsed.json,
                stdout,
                stderr,
            );
        }
    };

    let output_path = Path::new(&parsed.output);
    let format = parsed.format.unwrap_or_else(|| {
        let is_ump = output_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("ump"));
        if is_ump {
            MidiExportFormat::UmpMidi2
        } else {
            MidiExportFormat::Smf(1)
        }
    });

    let (format_label, report_res) = match format {
        MidiExportFormat::Smf(smf_fmt) => (
            format!("smf{smf_fmt}"),
            export_project_smf(
                &opened.project,
                output_path,
                &SmfExportOptions {
                    format: smf_fmt,
                    target_ppq: parsed.ppq,
                },
            ),
        ),
        MidiExportFormat::UmpMidi1 => (
            "ump1".to_owned(),
            interchange::export_nonempty_project_ump(&opened.project, output_path, false),
        ),
        MidiExportFormat::UmpMidi2 => (
            "ump2".to_owned(),
            interchange::export_nonempty_project_ump(&opened.project, output_path, true),
        ),
    };

    let report = match report_res {
        Ok(report) => report,
        Err(err) => {
            return write_interchange_error(
                "export-midi",
                "export",
                1,
                &err.to_string(),
                parsed.json,
                stdout,
                stderr,
            );
        }
    };

    let (tracks, note_clips, notes) = project_summary_counts(&opened.project);
    let placeholders = missing_plugin_placeholder_records(&opened.project);
    if parsed.json {
        write_json_line(
            stdout,
            &json!({
                "status": "ok",
                "command": "export-midi",
                "exit_code": 0,
                "format": format_label,
                "ppq": parsed.ppq,
                "input": input_file.display().to_string(),
                "output": output_path.display().to_string(),
                "tracks": tracks,
                "note_clips": note_clips,
                "notes": notes,
                "placeholder_count": placeholders.len(),
                "missing_plugin_placeholders": placeholders,
                "loss_report": loss_report_to_json(&report),
            }),
        )
    } else {
        let written = writeln!(
            stdout,
            "exported MIDI ({format_label}) {} ({tracks} tracks, {note_clips} note clips, {notes} notes, {} loss items)",
            output_path.display(),
            report.items.len(),
        );
        u8::from(written.is_err())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MidiImportFormat {
    Smf,
    Ump,
}

#[derive(Debug, PartialEq, Eq)]
struct ImportMidiArgs {
    input: String,
    output: String,
    format: Option<MidiImportFormat>,
    json: bool,
}

fn parse_import_midi_args(args: &[String]) -> Result<ImportMidiArgs, String> {
    let mut json = false;
    let mut format = None;
    let mut positionals: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => {
                if json {
                    return Err("--json is given twice".to_owned());
                }
                json = true;
            }
            "--format" => {
                i += 1;
                let Some(val) = args.get(i) else {
                    return Err("--format requires a value (smf|ump)".to_owned());
                };
                format = Some(match val.as_str() {
                    "smf" | "mid" | "midi" => MidiImportFormat::Smf,
                    "ump" => MidiImportFormat::Ump,
                    other => {
                        return Err(format!(
                            "unsupported MIDI import format '{other}' (expected smf or ump)"
                        ));
                    }
                });
            }
            other if other.starts_with("--") => return Err(format!("unknown option {other}")),
            _ => positionals.push(args[i].clone()),
        }
        i += 1;
    }
    if positionals.len() != 2 {
        return Err("expected <in.mid|in.ump> <out.purloom>".to_owned());
    }
    Ok(ImportMidiArgs {
        input: positionals.remove(0),
        output: positionals.remove(0),
        format,
        json,
    })
}

fn import_midi_cli_command(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    let parsed = match parse_import_midi_args(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            let _ = writeln!(stderr, "{message}\n{USAGE}");
            return 2;
        }
    };

    let input_path = Path::new(&parsed.input);
    let format = parsed.format.unwrap_or_else(|| {
        let is_ump = input_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("ump"));
        if is_ump {
            MidiImportFormat::Ump
        } else {
            MidiImportFormat::Smf
        }
    });

    let (format_label, res) = match format {
        MidiImportFormat::Smf => (
            "smf",
            import_project_smf(input_path, &SmfImportOptions::default()),
        ),
        MidiImportFormat::Ump => ("ump", interchange::import_nonempty_project_ump(input_path)),
    };

    let (project, report) = match res {
        Ok(ok) => ok,
        Err(err) => {
            return write_interchange_error(
                "import-midi",
                "import",
                1,
                &err.to_string(),
                parsed.json,
                stdout,
                stderr,
            );
        }
    };

    let output_file = resolve_output_project_file(Path::new(&parsed.output));
    if let Err(message) = save_imported_project(&project, &output_file) {
        return write_interchange_error(
            "import-midi",
            "save",
            1,
            &message,
            parsed.json,
            stdout,
            stderr,
        );
    }

    let (tracks, note_clips, notes) = project_summary_counts(&project);
    let placeholders = missing_plugin_placeholder_records(&project);
    if parsed.json {
        write_json_line(
            stdout,
            &json!({
                "status": "ok",
                "command": "import-midi",
                "exit_code": 0,
                "format": format_label,
                "input": input_path.display().to_string(),
                "output": output_file.display().to_string(),
                "tracks": tracks,
                "note_clips": note_clips,
                "notes": notes,
                "placeholder_count": placeholders.len(),
                "missing_plugin_placeholders": placeholders,
                "loss_report": loss_report_to_json(&report),
            }),
        )
    } else {
        let mut written = writeln!(
            stdout,
            "imported MIDI ({format_label}) {} -> {} ({tracks} tracks, {note_clips} note clips, {notes} notes, {} loss items)",
            input_path.display(),
            output_file.display(),
            report.items.len(),
        );
        if written.is_ok() {
            for line in purloom_app::studio::interchange::format_loss_report_text_lines(&report, 10)
            {
                written = writeln!(stdout, "{line}");
                if written.is_err() {
                    break;
                }
            }
        }
        u8::from(written.is_err())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use purloom_app::{DeviceReport, NO_DEVICES_MESSAGE};

    #[test]
    fn parse_inspect_args_handles_flags_and_rejects_bad_inputs() {
        assert_eq!(
            parse_inspect_args(&["song.purloom".to_owned()]),
            Ok(InspectArgs {
                project: "song.purloom".to_owned(),
                json: false,
                compile: false,
            })
        );
        assert_eq!(
            parse_inspect_args(&[
                "--compile".to_owned(),
                "song.purloom".to_owned(),
                "--json".to_owned()
            ]),
            Ok(InspectArgs {
                project: "song.purloom".to_owned(),
                json: true,
                compile: true,
            })
        );
        assert!(parse_inspect_args(&[]).is_err());
        assert!(parse_inspect_args(&["a".to_owned(), "b".to_owned()]).is_err());
        assert!(
            parse_inspect_args(&["a".to_owned(), "--json".to_owned(), "--json".to_owned()])
                .is_err()
        );
        assert!(parse_inspect_args(&["a".to_owned(), "--unknown".to_owned()]).is_err());
    }

    #[test]
    fn strip_json_export_flag_preserves_flag_values() {
        let args = vec![
            "song.purloom".to_owned(),
            "out.wav".to_owned(),
            "--rate".to_owned(),
            "48000".to_owned(),
            "--json".to_owned(),
        ];
        let (has_json, filtered) = strip_json_export_flag(&args).unwrap();
        assert!(has_json);
        assert_eq!(filtered, ["song.purloom", "out.wav", "--rate", "48000"]);

        let dup = vec![
            "song.purloom".to_owned(),
            "out.wav".to_owned(),
            "--json".to_owned(),
            "--json".to_owned(),
        ];
        assert!(strip_json_export_flag(&dup).is_err());
    }

    #[test]
    fn devices_listing_to_json_covers_all_variants() {
        assert_eq!(
            devices_listing_to_json(&DeviceListing::NotBuilt)["status"],
            "not_built"
        );
        assert_eq!(
            devices_listing_to_json(&DeviceListing::Unavailable("no host".into()))["reason"],
            "no host"
        );
        let devices = devices_listing_to_json(&DeviceListing::Devices(vec![DeviceReport {
            id: "dev:0".into(),
            description: "Dummy".into(),
            is_default: true,
            default_config: Some("48000 Hz".into()),
            caps: Err("offline".into()),
        }]));
        assert_eq!(devices["status"], "ok");
        assert_eq!(devices["count"], 1);
        assert_eq!(devices["devices"][0]["caps_ok"], false);
        let _ = NO_DEVICES_MESSAGE;
    }

    #[test]
    fn build_inspect_report_produces_valid_json_with_and_without_compile() {
        let mut project = Project::new();
        project.add_track("Lead").unwrap();
        let statuses = BTreeMap::new();

        let (plain, code) =
            build_inspect_report(&project, &statuses, Path::new("song.purloom"), false);
        assert_eq!(code, 0);
        assert_eq!(plain["status"], "ok");
        assert_eq!(plain["counts"]["tracks"], 1);
        assert!(plain["compile"].is_null());

        let (compiled, code) =
            build_inspect_report(&project, &statuses, Path::new("song.purloom"), true);
        assert_eq!(code, 0);
        assert_eq!(compiled["compile"]["ok"], true);
        assert_eq!(compiled["compile"]["audible_errors"], 0);
    }
}
