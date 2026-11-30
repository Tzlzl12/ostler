mod args;
mod commands;
mod host;
mod logging;

use std::io::{self, Write};

use clap::Parser;

fn main() -> std::process::ExitCode {
    let cli = match args::Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            let code = error.exit_code();
            if let Err(error) = print_parse_diagnostic(&error) {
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

fn print_parse_diagnostic(error: &clap::Error) -> io::Result<()> {
    // Clap renders argument values and the binary name alongside its own layout.
    let unsafe_argument = std::env::args_os().any(|arg| {
        arg.to_string_lossy()
            .chars()
            .any(|ch| !matches!(ch, '\\' | '\'' | '"') && ch.escape_debug().next() != Some(ch))
    });
    if !unsafe_argument {
        return error.print();
    }

    let message = error.to_string();
    if error.use_stderr() {
        writeln!(io::stderr().lock(), "{}", message.escape_debug())
    } else {
        writeln!(io::stdout().lock(), "{}", message.escape_debug())
    }
}
