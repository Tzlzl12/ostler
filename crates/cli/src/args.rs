use std::path::PathBuf;

use clap::{Args, ColorChoice, Parser, Subcommand};

#[derive(Parser)]
#[command(name = "kernel", version, about = "Package plugins, generate clients, inspect declarations, and call instances", color = ColorChoice::Never)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Package a core Wasm module without invoking Cargo.
    Package {
        /// Core Wasm input file.
        #[arg(value_name = "core.wasm")]
        input: PathBuf,
        /// New output directory; must not already exist.
        #[arg(long, value_name = "directory")]
        out_dir: PathBuf,
    },
    /// Generate a named byte client from manifest declarations without running a guest.
    GenerateClient {
        #[arg(value_name = "package-directory")]
        directory: PathBuf,
        #[arg(long, value_name = "name")]
        capability: String,
        #[arg(long, value_name = "RustType")]
        client_name: String,
        #[arg(long, value_name = "path")]
        output: PathBuf,
    },
    /// Inspect manifest declarations, not proof that the package can run.
    Inspect {
        #[arg(value_name = "package-directory")]
        directory: PathBuf,
        /// Emit the manifest as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Start configured instances, call once, and explicitly stop them.
    Call(CallArgs),
    /// List commands declared by discovered plugin packages.
    Tools {
        #[arg(long, value_name = "path")]
        tool_config: PathBuf,
        /// Emit command declarations and available input schemas as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Discover a plugin command, start its dependencies, and run it once.
    Run(RunArgs),
}

#[derive(Args)]
#[group(skip)]
pub(crate) struct RunArgs {
    #[arg(long, value_name = "path")]
    pub tool_config: PathBuf,
    #[arg(long, value_name = "name", required_unless_present = "interactive")]
    pub capability: Option<String>,
    #[arg(long, value_name = "name", required_unless_present = "interactive")]
    pub method: Option<String>,
    #[arg(long, value_name = "package-id")]
    pub plugin: Option<String>,
    #[arg(long, value_name = "semver", requires = "plugin")]
    pub plugin_version: Option<semver::Version>,
    /// Prompt for a command and any missing inputs before executing.
    #[arg(long, conflicts_with = "stdin")]
    pub interactive: bool,
    /// Supply a described JSON field. May be repeated for distinct keys.
    #[arg(long = "arg", value_name = "key=value", group = "input")]
    pub fields: Vec<String>,
    /// Supply the complete JSON input object.
    #[arg(long, value_name = "json", group = "input")]
    pub json_input: Option<String>,
    /// Supply UTF-8 request bytes.
    #[arg(long, value_name = "text", group = "input")]
    pub data: Option<String>,
    /// Read bounded request bytes from this file.
    #[arg(long, value_name = "path", group = "input")]
    pub input_file: Option<PathBuf>,
    /// Explicitly read bounded request bytes from standard input.
    #[arg(long, group = "input")]
    pub stdin: bool,
}

#[derive(Args)]
#[group(skip)]
pub(crate) struct CallArgs {
    #[arg(long, value_name = "path")]
    pub config: PathBuf,
    #[arg(long, value_name = "name")]
    pub instance: String,
    #[arg(long, value_name = "name")]
    pub capability: String,
    #[arg(long, value_name = "name")]
    pub method: String,
    /// UTF-8 request bytes. No input option means an empty request.
    #[arg(long, value_name = "text", group = "input")]
    pub data: Option<String>,
    /// Read bounded binary request bytes from this file.
    #[arg(long, value_name = "path", group = "input")]
    pub input_file: Option<PathBuf>,
    /// Explicitly read bounded binary request bytes from standard input.
    #[arg(long, group = "input")]
    pub stdin: bool,
}
