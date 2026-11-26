use std::{
    io::{self, Write},
    path::Path,
};

use serde_json::json;

use super::CommandResult;
use crate::host::{self, DiscoveredPackage};

pub(super) fn list(config: &Path, json: bool) -> CommandResult<()> {
    let packages = host::discover(config)?;
    let tools = packages.iter().flat_map(DiscoveredPackage::tools);
    let mut stdout = io::stdout().lock();
    if json {
        let tools: Vec<_> = tools
            .map(|tool| {
                let description = tool.description;
                json!({
                    "package_id": tool.manifest.id,
                    "package_version": tool.manifest.version,
                    "capability": tool.capability,
                    "capability_version": tool.provided.version,
                    "method": tool.method,
                    "described": description.is_some(),
                    "summary": description.and_then(|description| description.summary.as_deref()),
                    "input": description.map(|description| description.input),
                    "output": description.map(|description| description.output),
                    "input_schema": description.and_then(|description| description.input_schema()),
                })
            })
            .collect();
        serde_json::to_writer_pretty(&mut stdout, &json!({ "tools": tools }))?;
        writeln!(stdout)?;
    } else {
        for tool in tools {
            writeln!(
                stdout,
                "{} {}  {} {}  {}",
                tool.manifest.id,
                tool.manifest.version,
                tool.capability,
                tool.provided.version,
                tool.method
            )?;
            if let Some(description) = tool.description {
                if let Some(summary) = &description.summary {
                    writeln!(stdout, "  {}", summary.escape_debug())?;
                }
                for param in &description.params {
                    writeln!(stdout, "  {}", param.name.escape_debug())?;
                }
            }
        }
    }
    Ok(())
}
