use std::io::{BufRead, Read, Write};

use serde_json::Value;

use crate::{
    commands::{CommandResult, check_payload_size},
    host::{Parameter, Tool},
};

pub(super) struct Wizard<R, W> {
    input: R,
    output: W,
}

impl<R: BufRead, W: Write> Wizard<R, W> {
    pub(super) fn new(input: R, output: W) -> Self {
        Self { input, output }
    }

    pub(super) fn select(&mut self, matches: &[Tool<'_>]) -> CommandResult<usize> {
        for (index, tool) in matches.iter().enumerate() {
            writeln!(self.output, "{}. {tool}", index + 1)?;
        }
        loop {
            writeln!(self.output, "Select a command [1-{}]", matches.len())?;
            let line = self.line(ostler::Limits::default().max_payload_bytes)?;
            if let Ok(text) = std::str::from_utf8(&line)
                && let Ok(number) = text.trim().parse::<usize>()
                && (1..=matches.len()).contains(&number)
            {
                return Ok(number - 1);
            }
            writeln!(self.output, "Enter a number from 1 to {}.", matches.len())?;
        }
    }

    pub(super) fn parameter(
        &mut self, param: &Parameter, limit: usize,
    ) -> CommandResult<Option<Value>> {
        let name = param.name.escape_debug();
        if let Some(help) = &param.help {
            writeln!(self.output, "{}", help.escape_debug())?;
        }
        let requirement = if param.required {
            "required"
        } else {
            "optional"
        };
        loop {
            writeln!(self.output, "{name} ({requirement})")?;
            let line = self.line(limit)?;
            if line.is_empty() {
                if !param.required {
                    return Ok(None);
                }
                writeln!(self.output, "Enter a value for {name}.")?;
                continue;
            }
            let value = std::str::from_utf8(&line)
                .map_err(|error| error.to_string())
                .and_then(|text| param.parse_text(text));
            match value {
                Ok(value) => return Ok(Some(value)),
                Err(error) => writeln!(self.output, "{}", error.escape_debug())?,
            }
        }
    }

    pub(super) fn payload(&mut self, limit: usize) -> CommandResult<Vec<u8>> {
        writeln!(self.output, "Enter the input payload")?;
        self.line(limit)
    }

    fn line(&mut self, limit: usize) -> CommandResult<Vec<u8>> {
        self.output.flush()?;
        let mut line = Vec::new();
        // Allow two line-ending bytes and one extra byte to detect overflow.
        if (&mut self.input)
            .take(limit.saturating_add(3) as u64)
            .read_until(b'\n', &mut line)?
            == 0
        {
            return Err("unexpected EOF during interactive input".into());
        }
        if line.last() == Some(&b'\n') {
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
        }
        check_payload_size(line.len(), limit)?;
        Ok(line)
    }
}
