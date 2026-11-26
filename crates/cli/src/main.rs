mod args;
mod commands;
mod host;
mod logging;

use clap::Parser;

fn main() -> std::process::ExitCode {
    let cli = match args::Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            let code = error.exit_code();
            if error.use_stderr() {
                eprintln!("{}", error.to_string().escape_debug());
            } else if let Err(error) = error.print() {
                eprintln!("{}", error.to_string().escape_debug());
                return std::process::ExitCode::FAILURE;
            }
            return std::process::ExitCode::from(code as u8);
        }
    };
    if let Err(error) = logging::init() {
        eprintln!("{}", error.to_string().escape_debug());
        return std::process::ExitCode::FAILURE;
    }
    match commands::run(cli.command) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}", error.to_string().escape_debug());
            std::process::ExitCode::FAILURE
        }
    }
}
