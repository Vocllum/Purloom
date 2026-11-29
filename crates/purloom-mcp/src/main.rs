mod bridge;
mod cleanroom;
mod evidence;
#[cfg(test)]
mod fixtures;
mod proposal;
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
    match stdout_writer()
        .and_then(|output| protocol::serve(io::stdin(), output, roots, session::headless))
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("purloom-mcp: {error}");
            ExitCode::FAILURE
        }
    }
}

fn stdout_writer() -> io::Result<impl io::Write + Send + 'static> {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        Ok(std::fs::File::from(
            io::stdout().as_fd().try_clone_to_owned()?,
        ))
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle;
        Ok(std::fs::File::from(
            io::stdout().as_handle().try_clone_to_owned()?,
        ))
    }
    #[cfg(not(any(unix, windows)))]
    Ok(io::stdout())
}
