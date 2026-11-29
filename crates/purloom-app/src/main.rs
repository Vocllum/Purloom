use std::ffi::OsString;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use purloom_app::lifecycle::project_folder;
use purloom_app::{
    devices_command, enumerate_output_devices, export_command, parse_export_args, play_command,
    sample_project_command, snapshot_command, window_command, write_demo, DeviceListing, ExportEnd,
    ExportJob, ExportRequest, VERSION,
};
use purloom_audio_io::{AssetStore, DEFAULT_BUDGET_BYTES};
use purloom_core::{open_project, AssetStatus, Project, SendTap, TrackKind};
use purloom_devices::ModuleRegistry;
use purloom_engine::{
    audible_errors, compile, negotiate, prepare_assets, BufferChoice, DeviceFormat, ExportRange,
    Preference,
};
use serde_json::{json, Value};

const USAGE: &str = "usage: purloom [demo <output-dir> | ui-snapshot <output-dir> [--project <folder>] | inspect <project> [--json] [--compile] | export <project> <out.wav> [options] [--json] | play <project> [options] | devices | devices --json | sample-project <dir> | window [<project-folder>] [--device-chain] [--frames N] [--exit]]\nwithout arguments purloom opens the window; a project folder alone opens it too; --version prints the version";

fn main() -> ExitCode {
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

const COMMANDS: [&str; 8] = [
    "demo",
    "devices",
    "export",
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

    let parsed = match parse_export_args(&filtered) {
        Ok(parsed) => parsed,
        Err(message) => {
            let _ = writeln!(stderr, "{message}\n{USAGE}");
            let _ = write_json_line(
                stdout,
                &json!({
                    "status": "error",
                    "kind": "usage",
                    "exit_code": 2,
                    "error": message,
                }),
            );
            return 2;
        }
    };

    let opened = match open_project(&parsed.project) {
        Ok(opened) => opened,
        Err(error) => {
            let message = format!("cannot open {}: {error}", parsed.project.display());
            let _ = writeln!(stderr, "export failed: {message}");
            let _ = write_json_line(
                stdout,
                &json!({
                    "status": "error",
                    "kind": "open",
                    "exit_code": 1,
                    "error": message,
                }),
            );
            return 1;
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
            let code = if message.contains("choose another output") {
                2
            } else {
                1
            };
            let _ = writeln!(stderr, "export failed: {message}");
            let _ = write_json_line(
                stdout,
                &json!({
                    "status": "error",
                    "kind": if code == 2 { "usage" } else { "start" },
                    "exit_code": code,
                    "error": message,
                }),
            );
            return code;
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

    let project_path = Path::new(&parsed.project);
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
