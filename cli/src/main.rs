mod args;
mod commands;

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
    match commands::run(cli.command) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}", error.to_string().escape_debug());
            std::process::ExitCode::FAILURE
        }
    }
}
