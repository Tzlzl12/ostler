//! Static declarations shared by Ostler's build tools and host.

#[cfg(feature = "wasm")]
pub mod binary;
mod codec;

pub use codec::{decode, encode};

use semver::Version;
use std::collections::{BTreeMap, BTreeSet};
use std::{error, fmt};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContractLimits {
    pub max_contract_bytes: usize,
    pub max_imports: usize,
    pub max_exports: usize,
    pub max_methods_per_interface: usize,
    pub max_total_methods: usize,
    pub max_identifier_bytes: usize,
    pub max_metadata_bytes: usize,
    pub max_contract_value_bytes: usize,
}

impl Default for ContractLimits {
    fn default() -> Self {
        Self {
            max_contract_bytes: 64 * 1024,
            max_imports: 64,
            max_exports: 64,
            max_methods_per_interface: 128,
            max_total_methods: 1024,
            max_identifier_bytes: 128,
            max_metadata_bytes: 16 * 1024,
            max_contract_value_bytes: 64 * 1024,
        }
    }
}

impl ContractLimits {
    pub fn validate(&self) -> Result<(), ContractError> {
        if self.max_contract_bytes == 0 {
            return Err(ContractError::Invalid("max_contract_bytes"));
        }
        if self.max_identifier_bytes == 0 {
            return Err(ContractError::Invalid("max_identifier_bytes"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ContractError {
    Invalid(&'static str),
    Duplicate(&'static str),
    Limit(&'static str),
    Json { line: usize, column: usize },
}

impl fmt::Display for ContractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(field) => write!(f, "invalid contract field {field}"),
            Self::Duplicate(field) => write!(f, "duplicate contract entry in {field}"),
            Self::Limit(field) => write!(f, "contract exceeds {field}"),
            Self::Json { line, column } => write!(f, "invalid contract JSON at {line}:{column}"),
        }
    }
}

impl error::Error for ContractError {}

fn check_limit(actual: usize, maximum: usize, field: &'static str) -> Result<(), ContractError> {
    if actual > maximum {
        return Err(ContractError::Limit(field));
    }
    Ok(())
}

fn add(total: usize, extra: usize, field: &'static str) -> Result<usize, ContractError> {
    total.checked_add(extra).ok_or(ContractError::Limit(field))
}

pub fn is_identifier(value: &str) -> bool {
    let mut bytes = value.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

fn parse_version(value: &str, limits: &ContractLimits) -> Result<Version, ContractError> {
    check_limit(
        value.len(),
        limits.max_identifier_bytes,
        "max_identifier_bytes",
    )?;
    let version = Version::parse(value).map_err(|_| ContractError::Invalid("version"))?;
    if version.to_string() != value {
        return Err(ContractError::Invalid("version"));
    }
    Ok(version)
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CapabilityId {
    name: Box<str>,
    version: Version,
}

impl CapabilityId {
    pub fn new(limits: &ContractLimits, name: &str, version: &str) -> Result<Self, ContractError> {
        limits.validate()?;
        Self::parse(limits, name, version)
    }

    fn parse(limits: &ContractLimits, name: &str, version: &str) -> Result<Self, ContractError> {
        check_limit(
            name.len(),
            limits.max_identifier_bytes,
            "max_identifier_bytes",
        )?;
        if !is_identifier(name) {
            return Err(ContractError::Invalid("capability name"));
        }
        let version = parse_version(version, limits)?;
        Ok(Self {
            name: name.into(),
            version,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn version(&self) -> &Version {
        &self.version
    }
}

impl fmt::Display for CapabilityId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.name, self.version)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Requirement {
    Required,
    Optional,
}

impl Requirement {
    fn as_str(self) -> &'static str {
        match self {
            Self::Required => "required",
            Self::Optional => "optional",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MethodSet(BTreeSet<Box<str>>);

impl MethodSet {
    pub fn contains(&self, method: &str) -> bool {
        self.0.contains(method)
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &str> {
        self.0.iter().map(Box::as_ref)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Import {
    capability: CapabilityId,
    methods: MethodSet,
    requirement: Requirement,
}

impl Import {
    pub fn capability(&self) -> &CapabilityId {
        &self.capability
    }

    pub fn methods(&self) -> &MethodSet {
        &self.methods
    }

    pub fn requirement(&self) -> Requirement {
        self.requirement
    }

    pub fn allows(&self, method: &str) -> bool {
        self.methods.contains(method)
    }
}

pub struct ExportDecl {
    pub name: String,
    pub version: String,
    pub methods: Vec<String>,
}

pub struct ImportDecl {
    pub alias: String,
    pub name: String,
    pub version: String,
    pub methods: Vec<String>,
    pub requirement: Requirement,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Usage {
    value_bytes: usize,
    methods: usize,
    largest_interface: usize,
    largest_identifier: usize,
}

impl Usage {
    fn field(
        &mut self, value: &str, identifier: bool, limits: &ContractLimits,
    ) -> Result<(), ContractError> {
        if identifier {
            check_limit(
                value.len(),
                limits.max_identifier_bytes,
                "max_identifier_bytes",
            )?;
            self.largest_identifier = self.largest_identifier.max(value.len());
        }
        self.value_bytes = add(self.value_bytes, value.len(), "max_contract_value_bytes")?;
        check_limit(
            self.value_bytes,
            limits.max_contract_value_bytes,
            "max_contract_value_bytes",
        )
    }

    fn interface(
        &mut self, limits: &ContractLimits, name: &str, version: &str, methods: Vec<String>,
    ) -> Result<(CapabilityId, MethodSet), ContractError> {
        check_limit(
            methods.len(),
            limits.max_methods_per_interface,
            "max_methods_per_interface",
        )?;
        self.methods = add(self.methods, methods.len(), "max_total_methods")?;
        check_limit(self.methods, limits.max_total_methods, "max_total_methods")?;
        self.largest_interface = self.largest_interface.max(methods.len());

        self.field(name, true, limits)?;
        self.field(version, true, limits)?;
        let capability = CapabilityId::parse(limits, name, version)?;
        let mut set = BTreeSet::new();
        for method in methods {
            self.field(&method, true, limits)?;
            if !is_identifier(&method) {
                return Err(ContractError::Invalid("methods"));
            }
            if !set.insert(method.into_boxed_str()) {
                return Err(ContractError::Duplicate("methods"));
            }
        }
        Ok((capability, MethodSet(set)))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PluginContract {
    exports: BTreeMap<CapabilityId, MethodSet>,
    imports: BTreeMap<Box<str>, Import>,
    usage: Usage,
}

impl PluginContract {
    pub fn new(
        limits: &ContractLimits, exports: impl IntoIterator<Item = ExportDecl>,
        imports: impl IntoIterator<Item = ImportDecl>,
    ) -> Result<Self, ContractError> {
        limits.validate()?;
        let mut contract = Self::empty();
        for export in exports {
            contract.insert_export(limits, export)?;
        }
        for import in imports {
            contract.insert_import(limits, import)?;
        }
        Ok(contract)
    }

    pub fn export(&self, capability: &CapabilityId) -> Option<&MethodSet> {
        self.exports.get(capability)
    }

    pub fn import(&self, alias: &str) -> Option<&Import> {
        self.imports.get(alias)
    }

    pub fn exports(&self) -> impl ExactSizeIterator<Item = (&CapabilityId, &MethodSet)> {
        self.exports.iter()
    }

    pub fn imports(&self) -> impl ExactSizeIterator<Item = (&str, &Import)> {
        self.imports
            .iter()
            .map(|(alias, import)| (alias.as_ref(), import))
    }

    fn empty() -> Self {
        Self {
            exports: BTreeMap::new(),
            imports: BTreeMap::new(),
            usage: Usage::default(),
        }
    }

    fn insert_export(
        &mut self, limits: &ContractLimits, export: ExportDecl,
    ) -> Result<(), ContractError> {
        check_limit(
            add(self.exports.len(), 1, "max_exports")?,
            limits.max_exports,
            "max_exports",
        )?;
        let (capability, methods) =
            self.usage
                .interface(limits, &export.name, &export.version, export.methods)?;
        match self.exports.entry(capability) {
            std::collections::btree_map::Entry::Occupied(_) => {
                Err(ContractError::Duplicate("exports"))
            }
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(methods);
                Ok(())
            }
        }
    }

    fn insert_import(
        &mut self, limits: &ContractLimits, import: ImportDecl,
    ) -> Result<(), ContractError> {
        check_limit(
            add(self.imports.len(), 1, "max_imports")?,
            limits.max_imports,
            "max_imports",
        )?;
        self.usage.field(&import.alias, true, limits)?;
        if !is_identifier(&import.alias) {
            return Err(ContractError::Invalid("alias"));
        }
        self.usage
            .field(import.requirement.as_str(), false, limits)?;
        let (capability, methods) =
            self.usage
                .interface(limits, &import.name, &import.version, import.methods)?;
        match self.imports.entry(import.alias.into_boxed_str()) {
            std::collections::btree_map::Entry::Occupied(_) => {
                Err(ContractError::Duplicate("imports"))
            }
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(Import {
                    capability,
                    methods,
                    requirement: import.requirement,
                });
                Ok(())
            }
        }
    }

    pub fn validate(&self, limits: &ContractLimits) -> Result<(), ContractError> {
        limits.validate()?;
        check_limit(self.exports.len(), limits.max_exports, "max_exports")?;
        check_limit(self.imports.len(), limits.max_imports, "max_imports")?;
        check_limit(
            self.usage.largest_interface,
            limits.max_methods_per_interface,
            "max_methods_per_interface",
        )?;
        check_limit(
            self.usage.methods,
            limits.max_total_methods,
            "max_total_methods",
        )?;
        check_limit(
            self.usage.largest_identifier,
            limits.max_identifier_bytes,
            "max_identifier_bytes",
        )?;
        check_limit(
            self.usage.value_bytes,
            limits.max_contract_value_bytes,
            "max_contract_value_bytes",
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PluginMetadata {
    name: Box<str>,
    version: Version,
    version_bytes: usize,
}

impl PluginMetadata {
    pub fn new(limits: &ContractLimits, name: &str, version: &str) -> Result<Self, ContractError> {
        limits.validate()?;
        Self::check_size(limits, name.len(), version.len())?;
        if name.trim().is_empty() || name.chars().any(char::is_control) {
            return Err(ContractError::Invalid("metadata.name"));
        }
        Ok(Self {
            name: name.into(),
            version: parse_version(version, limits)?,
            version_bytes: version.len(),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn version(&self) -> &Version {
        &self.version
    }

    fn check_size(
        limits: &ContractLimits, name_bytes: usize, version_bytes: usize,
    ) -> Result<usize, ContractError> {
        check_limit(
            version_bytes,
            limits.max_identifier_bytes,
            "max_identifier_bytes",
        )?;
        let values = add(name_bytes, version_bytes, "max_contract_value_bytes")?;
        let metadata = add(values, "name".len() + "version".len(), "max_metadata_bytes")?;
        check_limit(metadata, limits.max_metadata_bytes, "max_metadata_bytes")?;
        check_limit(
            values,
            limits.max_contract_value_bytes,
            "max_contract_value_bytes",
        )?;
        Ok(values)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PluginDescriptor {
    contract: PluginContract,
    metadata: Option<PluginMetadata>,
}

impl PluginDescriptor {
    pub fn new(
        limits: &ContractLimits, contract: PluginContract, metadata: Option<PluginMetadata>,
    ) -> Result<Self, ContractError> {
        let descriptor = Self { contract, metadata };
        descriptor.validate(limits)?;
        Ok(descriptor)
    }

    pub fn contract(&self) -> &PluginContract {
        &self.contract
    }

    pub fn metadata(&self) -> Option<&PluginMetadata> {
        self.metadata.as_ref()
    }

    pub fn validate(&self, limits: &ContractLimits) -> Result<(), ContractError> {
        self.contract.validate(limits)?;
        if let Some(metadata) = &self.metadata {
            let values =
                PluginMetadata::check_size(limits, metadata.name.len(), metadata.version_bytes)?;
            let total = add(
                self.contract.usage.value_bytes,
                values,
                "max_contract_value_bytes",
            )?;
            check_limit(
                total,
                limits.max_contract_value_bytes,
                "max_contract_value_bytes",
            )?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MatchError {
    MissingCapability,
    MissingMethod,
}

impl fmt::Display for MatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingCapability => {
                f.write_str("provider does not export the required capability")
            }
            Self::MissingMethod => f.write_str("provider does not export a requested method"),
        }
    }
}

impl error::Error for MatchError {}

pub fn matches(import: &Import, provider: &PluginContract) -> Result<(), MatchError> {
    let methods = provider
        .export(import.capability())
        .ok_or(MatchError::MissingCapability)?;
    if !import.methods.0.is_subset(&methods.0) {
        return Err(MatchError::MissingMethod);
    }
    Ok(())
}
