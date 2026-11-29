mod wizard;

use std::io::{self, BufRead, Write};

use futures::executor::block_on;
use ostler::Limits;

use super::{CommandResult, check_payload_size, read_payload, write_response};
use crate::{
    args::RunArgs,
    host::{self, Encoding, JsonArguments, Tool},
};
use wizard::Wizard;

pub(super) fn execute(args: RunArgs) -> CommandResult<()> {
    let packages = host::discover(&args.tool_config)?;
    let matches: Vec<_> = host::tools(&packages)
        .filter(|tool| {
            args.plugin
                .as_ref()
                .is_none_or(|id| tool.manifest.id == *id)
                && args
                    .plugin_version
                    .as_ref()
                    .is_none_or(|version| tool.manifest.version == *version)
                && args
                    .capability
                    .as_deref()
                    .is_none_or(|capability| tool.capability == capability)
                && args
                    .method
                    .as_deref()
                    .is_none_or(|method| tool.method == method)
        })
        .collect();
    let limit = Limits::default().max_payload_bytes;
    let (tool, payload) = {
        let mut wizard = args
            .interactive
            .then(|| Wizard::new(io::stdin().lock(), io::stderr().lock()));
        let index = select(&args, &matches, wizard.as_mut())?;
        let tool = &matches[index];
        let payload = prepare_payload(args, tool, wizard.as_mut(), limit)?;
        (tool, payload)
    };
    let outcome = block_on(host::execute_tool(&packages, tool, payload))?;
    write_response(outcome)
}

fn select(
    args: &RunArgs, matches: &[Tool<'_>], wizard: Option<&mut Wizard<impl BufRead, impl Write>>,
) -> CommandResult<usize> {
    if matches.is_empty() {
        return Err("no plugin command matches the selection".into());
    }
    if matches.len() == 1 && args.capability.is_some() && args.method.is_some() {
        return Ok(0);
    }
    if let Some(wizard) = wizard {
        return wizard.select(matches);
    }
    let mut message = String::from("ambiguous plugin command. Matching commands:");
    for tool in matches {
        use std::fmt::Write as _;
        write!(message, "\n  {tool}")?;
    }
    Err(message.into())
}

fn prepare_payload(
    args: RunArgs, tool: &Tool<'_>, wizard: Option<&mut Wizard<impl BufRead, impl Write>>,
    limit: usize,
) -> CommandResult<Vec<u8>> {
    let raw_input = args.data.is_some() || args.input_file.is_some() || args.stdin;
    if let Some(description) = tool.description.filter(|desc| desc.input == Encoding::Json) {
        if raw_input {
            return Err("JSON input requires --arg or --json-input instead of raw input".into());
        }
        let arguments = if let Some(json) = args.json_input {
            JsonArguments::from_json(&json)?
        } else {
            let mut arguments = JsonArguments::from_fields(&args.fields, description)?;
            if let Some(wizard) = wizard {
                let mut size = arguments.encoded_len()?;
                check_payload_size(size, limit)?;
                for param in &description.params {
                    if !arguments.contains(&param.name)
                        && let Some(value) = wizard
                            .parameter(param, limit)?
                            .or_else(|| param.default_value())
                    {
                        let separator = usize::from(size > 2); // `{}` has no entries yet.
                        size += separator + JsonArguments::encoded_entry_len(&param.name, &value)?;
                        check_payload_size(size, limit)?;
                        arguments.insert(param.name.clone(), value);
                    }
                }
            }
            arguments
        };
        let payload = arguments.encode(description)?;
        check_payload_size(payload.len(), limit)?;
        return Ok(payload);
    }
    if !args.fields.is_empty() || args.json_input.is_some() {
        return Err(
            "--arg and --json-input require a command with a JSON input description".into(),
        );
    }
    let payload = if !raw_input && let Some(wizard) = wizard {
        wizard.payload(limit)?
    } else {
        read_payload(args.data, args.input_file.as_deref(), args.stdin, limit)?
    };
    if tool
        .description
        .is_some_and(|desc| desc.input == Encoding::Utf8)
    {
        std::str::from_utf8(&payload).map_err(|error| format!("invalid UTF-8 input: {error}"))?;
    }
    Ok(payload)
}
