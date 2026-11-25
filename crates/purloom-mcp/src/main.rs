mod evidence;
#[cfg(test)]
mod fixtures;
mod protocol;
mod session;
mod sha256;
mod wav;

use std::io;
use std::process::ExitCode;

fn main() -> ExitCode {
    let roots = match protocol::Roots::parse(std::env::args_os().skip(1)) {
        Ok(roots) => roots,
        Err(error) => {
            eprintln!("purloom-mcp: {error}");
            return ExitCode::FAILURE;
        }
    };
    eprintln!("{}", roots.startup_message());
    match protocol::serve(io::stdin(), io::stdout().lock(), roots, session::headless) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("purloom-mcp: {error}");
            ExitCode::FAILURE
        }
    }
}
