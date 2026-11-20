use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => ExitCode::from(purloom_app::window_command(
            &Vec::<OsString>::new(),
            &mut io::stdout(),
            &mut io::stderr(),
        )),
        [folder] if opens_as_folder(folder) => ExitCode::from(purloom_app::window_command(
            std::slice::from_ref(folder),
            &mut io::stdout(),
            &mut io::stderr(),
        )),
        [command, rest @ ..] if command == "ui-snapshot" => ExitCode::from(
            purloom_app::snapshot_command(rest, &mut io::stdout(), &mut io::stderr()),
        ),
        [command, rest @ ..] if command == "window" => ExitCode::from(purloom_app::window_command(
            rest,
            &mut io::stdout(),
            &mut io::stderr(),
        )),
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

const COMMANDS: [&str; 7] = [
    "demo",
    "devices",
    "export",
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
            println!("Purloom Studio {}", purloom_app::VERSION);
            ExitCode::SUCCESS
        }
        [command, dir] if command == "demo" => match purloom_app::write_demo(Path::new(dir)) {
            Ok(report) => {
                print!("{report}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("demo failed: {error}");
                ExitCode::FAILURE
            }
        },
        [command, rest @ ..] if command == "export" => ExitCode::from(purloom_app::export_command(
            rest,
            &mut io::stdout(),
            &mut io::stderr(),
        )),
        [command, rest @ ..] if command == "play" => ExitCode::from(purloom_app::play_command(
            rest,
            &mut io::stdout(),
            &mut io::stderr(),
        )),
        [command] if command == "devices" => {
            ExitCode::from(purloom_app::devices_command(&mut io::stdout()))
        }
        [command, rest @ ..] if command == "sample-project" => ExitCode::from(
            purloom_app::sample_project_command(rest, &mut io::stdout(), &mut io::stderr()),
        ),
        _ => {
            eprintln!(
                "usage: purloom [demo <output-dir> | ui-snapshot <output-dir> [--project <folder>] | export <project> <out.wav> [options] | play <project> [options] | devices | sample-project <dir> | window [<project-folder>] [--device-chain] [--frames N] [--exit]]\nwithout arguments purloom opens the window; a project folder alone opens it too; --version prints the version"
            );
            ExitCode::from(2)
        }
    }
}
