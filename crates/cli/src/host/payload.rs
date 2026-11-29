use std::{collections::BTreeMap, fmt};

use serde::{
    Deserialize, Deserializer,
    de::{Error, IgnoredAny, MapAccess, Visitor},
};
use serde_json::Value;

use super::{
    HostResult,
    description::{CommandDescription, Encoding},
};

#[derive(Default)]
pub(crate) struct JsonArguments(BTreeMap<String, Value>);

impl JsonArguments {
    pub(crate) fn from_json(text: &str) -> HostResult<Self> {
        Ok(serde_json::from_str(text)?)
    }

    pub(crate) fn from_fields(
        fields: &[String], description: &CommandDescription,
    ) -> HostResult<Self> {
        let mut arguments = Self::default();
        for field in fields {
            let (key, value) = field.split_once('=').ok_or("--arg expects key=value")?;
            if key.is_empty() {
                return Err("--arg key must not be empty".into());
            }
            if arguments.contains(key) {
                return Err(format!("duplicate parameter {key:?}").into());
            }
            let param = description.parameter(key)?;
            arguments.insert(key.to_owned(), param.parse_text(value)?);
        }
        Ok(arguments)
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    pub(crate) fn insert(&mut self, name: String, value: Value) {
        self.0.insert(name, value);
    }

    pub(crate) fn encoded_len(&self) -> HostResult<usize> {
        Ok(self.encode_values()?.len())
    }

    pub(crate) fn encoded_entry_len(name: &str, value: &Value) -> HostResult<usize> {
        // A compact JSON pair [key,value] uses the same bytes as key:value,
        // except for the surrounding brackets (both separators are one byte).
        Ok(serde_json::to_vec(&(name, value))?.len() - 2)
    }

    pub(crate) fn encode(mut self, description: &CommandDescription) -> HostResult<Vec<u8>> {
        for (key, value) in &self.0 {
            description.parameter(key)?.validate_value(value)?;
        }
        for param in &description.params {
            if self.contains(&param.name) {
                continue;
            }
            if param.required {
                return Err(format!("missing required parameter {:?}", param.name).into());
            }
            if let Some(default) = param.default_value() {
                self.insert(param.name.clone(), default);
            }
        }
        self.encode_values()
    }

    fn encode_values(&self) -> HostResult<Vec<u8>> {
        Ok(serde_json::to_vec(&self.0)?)
    }
}

impl CommandDescription {
    fn parameter(&self, name: &str) -> HostResult<&super::description::Parameter> {
        self.params
            .iter()
            .find(|param| param.name == name)
            .ok_or_else(|| format!("unknown parameter {name:?}").into())
    }
}

impl<'de> Deserialize<'de> for JsonArguments {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor;
        impl<'de> Visitor<'de> for ObjectVisitor {
            type Value = JsonArguments;

            fn expecting(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
                output.write_str("a JSON object")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut arguments = JsonArguments::default();
                while let Some((key, value)) = map.next_entry::<String, Value>()? {
                    if arguments.contains(&key) {
                        return Err(M::Error::custom(format!("duplicate parameter {key:?}")));
                    }
                    arguments.insert(key, value);
                }
                Ok(arguments)
            }
        }
        deserializer.deserialize_map(ObjectVisitor)
    }
}

impl Encoding {
    pub(super) fn validate_output(self, bytes: &[u8]) -> HostResult<()> {
        match self {
            Self::Utf8 => {
                std::str::from_utf8(bytes)
                    .map_err(|error| format!("invalid UTF-8 output: {error}"))?;
            }
            Self::Json => {
                // Check the wire syntax without imposing a numeric range on guest output.
                let text = std::str::from_utf8(bytes)
                    .map_err(|error| format!("invalid JSON output: {error}"))?;
                serde_json::from_str::<IgnoredAny>(text)
                    .map_err(|error| format!("invalid JSON output: {error}"))?;
            }
            Self::Bytes => {}
        }
        Ok(())
    }
}
