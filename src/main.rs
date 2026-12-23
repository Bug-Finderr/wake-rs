mod args;
mod battery;
mod commands;
mod error;
mod platform;
mod process;
mod session;
mod worker;

use error::{AppError, Result};

const HELP: &str = "wake - keep your machine awake from the CLI

usage:
  wake                       stay awake until stopped
  wake <duration>            e.g. 90s, 30m, 1h30m or 1d (maximum 30d)
  wake --until HH:MM         stay awake until the next local clock time
  wake --until-charge N      stay awake until the battery reaches N%
  wake --while-pid PID       stay awake while a process is running
  wake --while-app NAME      stay awake while a matching app is running
  wake status                show the current session
  wake stop                  stop the current session
  wake version, -v           print the version
  wake help, -h              print this help

options for any session:
  --no-display               let the display sleep
  --even-lid                 stay awake with the lid closed

exit codes: 1 error, 2 wrong usage
WAKE_STATE_DIR overrides where the session state is kept";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if let Err(error) = dispatch(&args) {
        eprintln!("wake: {error}");
        if matches!(error, AppError::Usage(_)) {
            eprintln!("try 'wake --help'");
            std::process::exit(2);
        }
        std::process::exit(1);
    }
}

fn dispatch(args: &[&str]) -> Result<()> {
    match args {
        ["-h" | "--help" | "help"] => println!("{HELP}"),
        ["-v" | "--version" | "version"] => println!("wake {}", env!("CARGO_PKG_VERSION")),
        ["status"] => commands::status()?,
        ["stop"] => commands::stop()?,
        [command @ ("status" | "stop" | "help" | "version"), ..] => {
            return Err(AppError::usage(format!(
                "{command} does not accept arguments"
            )));
        }
        [worker::COMMAND, session] => worker::run(session)?,
        _ => commands::start(args)?,
    }
    Ok(())
}
