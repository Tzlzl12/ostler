use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::ErrorKind,
};

use ostler::{Manifest, PackageRef};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{HostResult, check_format_version, read_toml};

#[derive(Default)]
pub(super) struct Descriptions {
    capabilities: BTreeMap<String, CapabilityDescription>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DescriptionFile {
    format_version: i64,
    #[serde(default)]
    capabilities: BTreeMap<String, CapabilityDescription>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CapabilityDescription {
    version: String,
    #[serde(default)]
    commands: BTreeMap<String, CommandDescription>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CommandDescription {
    pub summary: Option<String>,
    pub input: Encoding,
    pub output: Encoding,
    #[serde(default)]
    pub params: Vec<Parameter>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Encoding {
    Json,
    Utf8,
    Bytes,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Parameter {
    pub name: String,
    kind: ParameterKind,
    #[serde(default)]
    required: bool,
    default: Option<toml::Value>,
    help: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum ParameterKind {
    String,
    Integer,
    Boolean,
}

impl Descriptions {
    pub(super) fn read(package: &PackageRef) -> HostResult<Self> {
        let path = package.directory().join("commands.toml");
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(format!("{}: {error}", path.display()).into()),
            Ok(_) => {}
        }
        let file: DescriptionFile = read_toml(&path)?;
        check_format_version(&path, file.format_version)?;
        let descriptions = Self {
            capabilities: file.capabilities,
        };
        descriptions
            .validate(package.manifest())
            .map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(descriptions)
    }

    pub(super) fn command(&self, capability: &str, method: &str) -> Option<&CommandDescription> {
        self.capabilities.get(capability)?.commands.get(method)
    }

    fn validate(&self, manifest: &Manifest) -> Result<(), String> {
        for (capability, description) in &self.capabilities {
            let provided = manifest
                .provides
                .get(capability)
                .ok_or_else(|| format!("unknown capability {capability:?}"))?;
            if provided.version.to_string() != description.version {
                return Err(format!(
                    "capability {capability:?} has version {}, expected {}",
                    provided.version, description.version
                ));
            }
            for (method, command) in &description.commands {
                if !provided.commands.contains_key(method) {
                    return Err(format!(
                        "unknown method {method:?} for capability {capability:?}"
                    ));
                }
                command
                    .validate()
                    .map_err(|error| format!("{capability}/{method}: {error}"))?;
            }
        }
        Ok(())
    }
}

impl CommandDescription {
    fn validate(&self) -> Result<(), String> {
        if self.input != Encoding::Json && !self.params.is_empty() {
            return Err("parameters require JSON input".into());
        }
        let mut names = BTreeSet::new();
        for param in &self.params {
            if param.name.is_empty() {
                return Err("parameter name must not be empty".into());
            }
            if !names.insert(&param.name) {
                return Err(format!("duplicate parameter {:?}", param.name));
            }
            if let Some(default) = &param.default {
                if param.required {
                    return Err(format!(
                        "required parameter {:?} cannot have a default",
                        param.name
                    ));
                }
                if !param.kind.accepts(default) {
                    return Err(format!(
                        "default for parameter {:?} has the wrong type",
                        param.name
                    ));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn input_schema(&self) -> Option<Value> {
        if self.input != Encoding::Json {
            return None;
        }
        let mut properties = Map::new();
        let mut required = Vec::new();
        for param in &self.params {
            let mut property = Map::new();
            property.insert("type".into(), json!(param.kind));
            if let Some(help) = &param.help {
                property.insert("description".into(), json!(help));
            }
            if let Some(default) = &param.default {
                property.insert("default".into(), json!(default));
            }
            properties.insert(param.name.clone(), Value::Object(property));
            if param.required {
                required.push(&param.name);
            }
        }
        Some(json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        }))
    }
}

impl ParameterKind {
    fn accepts(&self, value: &toml::Value) -> bool {
        match self {
            Self::String => value.is_str(),
            Self::Integer => value.is_integer(),
            Self::Boolean => value.is_bool(),
        }
    }
}
