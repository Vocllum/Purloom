use std::io;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => {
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
        [command, dir] if command == "ui-snapshot" => {
            match purloom_app::write_ui_snapshot(Path::new(dir)) {
                Ok(path) => {
                    println!("picture: {}", path.display());
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("ui snapshot failed: {error}");
                    ExitCode::FAILURE
                }
            }
        }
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
        [command] if command == "window" => window(),
        _ => {
            eprintln!(
                "usage: purloom [demo <output-dir> | ui-snapshot <output-dir> | export <project> <out.wav> [options] | play <project> [options] | devices | sample-project <dir> | window]"
            );
            ExitCode::from(2)
        }
    }
}

#[cfg(windows)]
fn window() -> ExitCode {
    match purloom_app::run_window() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("window failed: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn window() -> ExitCode {
    eprintln!("the window shell is built for Windows only");
    ExitCode::from(2)
}
