use super::*;
use serde::de::{
    self, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor,
    value::MapAccessDeserializer,
};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use std::{io, marker::PhantomData};

pub fn decode(bytes: &[u8], limits: &ContractLimits) -> Result<PluginDescriptor, ContractError> {
    limits.validate()?;
    check_limit(bytes.len(), limits.max_contract_bytes, "max_contract_bytes")?;
    if std::str::from_utf8(bytes).is_err() {
        return Err(ContractError::Invalid("UTF-8"));
    }

    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let mut issue = None;
    let result = Document {
        limits,
        issue: &mut issue,
    }
    .deserialize(&mut deserializer)
    .and_then(|descriptor| {
        deserializer.end()?;
        Ok(descriptor)
    });
    result.map_err(|error| issue.unwrap_or_else(|| json_error(&error)))
}

fn json_error(error: &serde_json::Error) -> ContractError {
    ContractError::Json {
        line: error.line(),
        column: error.column(),
    }
}

// Keep domain failures typed without copying serde's input-dependent error text.
fn report<T, E: de::Error>(
    result: Result<T, ContractError>, issue: &mut Option<ContractError>,
) -> Result<T, E> {
    result.map_err(|error| {
        let diagnostic = E::custom(&error);
        *issue = Some(error);
        diagnostic
    })
}

struct Document<'a> {
    limits: &'a ContractLimits,
    issue: &'a mut Option<ContractError>,
}

#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "lowercase")]
enum DocumentField {
    Schema,
    Metadata,
    Exports,
    Imports,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    name: String,
    version: String,
}

impl<'de> DeserializeSeed<'de> for Document<'_> {
    type Value = PluginDescriptor;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Document<'_> {
    type Value = PluginDescriptor;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a contract object")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
        let mut schema = None;
        let mut metadata = None;
        let mut exports = None;
        let mut imports = None;
        let mut contract = PluginContract::empty();
        while let Some(field) = map.next_key()? {
            match field {
                DocumentField::Schema => {
                    check_absent(&schema, "schema")?;
                    let value = map.next_value::<u64>()?;
                    if value != 1 {
                        return report(Err(ContractError::Invalid("schema")), self.issue);
                    }
                    schema = Some(());
                }
                DocumentField::Metadata => {
                    check_absent(&metadata, "metadata")?;
                    let value = map.next_value_seed(Object::<Metadata>(PhantomData))?;
                    metadata = Some(report(
                        PluginMetadata::new(self.limits, &value.name, &value.version),
                        self.issue,
                    )?);
                }
                DocumentField::Exports => {
                    check_absent(&exports, "exports")?;
                    map.next_value_seed(Declarations {
                        limits: self.limits,
                        issue: self.issue,
                        contract: &mut contract,
                        kind: DeclarationKind::Export,
                    })?;
                    exports = Some(());
                }
                DocumentField::Imports => {
                    check_absent(&imports, "imports")?;
                    map.next_value_seed(Declarations {
                        limits: self.limits,
                        issue: self.issue,
                        contract: &mut contract,
                        kind: DeclarationKind::Import,
                    })?;
                    imports = Some(());
                }
            }
        }
        required(schema, "schema")?;
        required(exports, "exports")?;
        required(imports, "imports")?;
        report(
            PluginDescriptor::new(self.limits, contract, metadata),
            self.issue,
        )
    }
}

// Derived struct deserializers also accept positional sequences. Enter the map
// explicitly so JSON objects are the only representation.
struct Object<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> DeserializeSeed<'de> for Object<T> {
    type Value = T;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<T, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an object")
    }

    fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<T, M::Error> {
        T::deserialize(MapAccessDeserializer::new(map))
    }
}

#[derive(Clone, Copy)]
enum DeclarationKind {
    Export,
    Import,
}

struct Declarations<'a> {
    limits: &'a ContractLimits,
    issue: &'a mut Option<ContractError>,
    contract: &'a mut PluginContract,
    kind: DeclarationKind,
}

impl<'de> DeserializeSeed<'de> for Declarations<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Declarations<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an array of declarations")
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<(), S::Error> {
        let (max_items, field) = match self.kind {
            DeclarationKind::Export => (self.limits.max_exports, "max_exports"),
            DeclarationKind::Import => (self.limits.max_imports, "max_imports"),
        };
        for _ in 0..max_items {
            let remaining = self.limits.max_total_methods - self.contract.usage.methods;
            let Some(entry) = seq.next_element_seed(Declaration {
                kind: self.kind,
                methods: Methods {
                    per_interface: self.limits.max_methods_per_interface,
                    remaining,
                    issue: self.issue,
                },
            })?
            else {
                return Ok(());
            };
            let result = match entry {
                DeclarationValue::Export(export) => {
                    self.contract.insert_export(self.limits, export)
                }
                DeclarationValue::Import(import) => {
                    self.contract.insert_import(self.limits, import)
                }
            };
            report(result, self.issue)?;
        }
        check_end(&mut seq, field, self.issue)
    }
}

#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "lowercase")]
enum DeclarationField {
    Alias,
    Name,
    Version,
    Methods,
    Requirement,
}

enum DeclarationValue {
    Export(ExportDecl),
    Import(ImportDecl),
}

struct Declaration<'a> {
    kind: DeclarationKind,
    methods: Methods<'a>,
}

impl<'de> DeserializeSeed<'de> for Declaration<'_> {
    type Value = DeclarationValue;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Declaration<'_> {
    type Value = DeclarationValue;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a declaration object")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
        let mut name = None;
        let mut version = None;
        let mut methods = None;
        let mut alias = None;
        let mut requirement = None;

        while let Some(field) = map.next_key()? {
            match field {
                DeclarationField::Name => read_once(&mut map, &mut name, "name")?,
                DeclarationField::Version => read_once(&mut map, &mut version, "version")?,
                DeclarationField::Methods => {
                    check_absent(&methods, "methods")?;
                    methods = Some(map.next_value_seed(Methods {
                        per_interface: self.methods.per_interface,
                        remaining: self.methods.remaining,
                        issue: &mut *self.methods.issue,
                    })?);
                }
                DeclarationField::Alias if matches!(self.kind, DeclarationKind::Import) => {
                    read_once(&mut map, &mut alias, "alias")?;
                }
                DeclarationField::Requirement if matches!(self.kind, DeclarationKind::Import) => {
                    check_absent(&requirement, "requirement")?;
                    let value = map.next_value::<String>()?;
                    requirement = Some(match value.as_str() {
                        "required" => Requirement::Required,
                        "optional" => Requirement::Optional,
                        _ => {
                            return report(
                                Err(ContractError::Invalid("requirement")),
                                self.methods.issue,
                            );
                        }
                    });
                }
                DeclarationField::Alias => {
                    return Err(de::Error::unknown_field("alias", EXPORT_FIELDS));
                }
                DeclarationField::Requirement => {
                    return Err(de::Error::unknown_field("requirement", EXPORT_FIELDS));
                }
            }
        }

        let name = required(name, "name")?;
        let version = required(version, "version")?;
        let methods = required(methods, "methods")?;
        match self.kind {
            DeclarationKind::Export => Ok(DeclarationValue::Export(ExportDecl {
                name,
                version,
                methods,
            })),
            DeclarationKind::Import => Ok(DeclarationValue::Import(ImportDecl {
                alias: required(alias, "alias")?,
                requirement: required(requirement, "requirement")?,
                name,
                version,
                methods,
            })),
        }
    }
}

const EXPORT_FIELDS: &[&str] = &["name", "version", "methods"];

fn check_absent<T, E: de::Error>(slot: &Option<T>, field: &'static str) -> Result<(), E> {
    if slot.is_some() {
        return Err(E::duplicate_field(field));
    }
    Ok(())
}

fn read_once<'de, T: Deserialize<'de>, M: MapAccess<'de>>(
    map: &mut M, slot: &mut Option<T>, field: &'static str,
) -> Result<(), M::Error> {
    check_absent(slot, field)?;
    *slot = Some(map.next_value()?);
    Ok(())
}

fn required<T, E: de::Error>(slot: Option<T>, field: &'static str) -> Result<T, E> {
    slot.ok_or_else(|| E::missing_field(field))
}

struct Methods<'a> {
    per_interface: usize,
    remaining: usize,
    issue: &'a mut Option<ContractError>,
}

impl<'de> DeserializeSeed<'de> for Methods<'_> {
    type Value = Vec<String>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Methods<'_> {
    type Value = Vec<String>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an array of method names")
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Self::Value, S::Error> {
        let (maximum, field) = if self.per_interface <= self.remaining {
            (self.per_interface, "max_methods_per_interface")
        } else {
            (self.remaining, "max_total_methods")
        };
        let mut methods = Vec::new();
        for _ in 0..maximum {
            let Some(method) = seq.next_element()? else {
                return Ok(methods);
            };
            methods.push(method);
        }
        check_end(&mut seq, field, self.issue)?;
        Ok(methods)
    }
}

fn check_end<'de, S: SeqAccess<'de>>(
    seq: &mut S, field: &'static str, issue: &mut Option<ContractError>,
) -> Result<(), S::Error> {
    seq.next_element_seed(RejectExtra { field, issue })?;
    Ok(())
}

struct RejectExtra<'a> {
    field: &'static str,
    issue: &'a mut Option<ContractError>,
}

impl<'de> DeserializeSeed<'de> for RejectExtra<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, _: D) -> Result<(), D::Error> {
        report(Err(ContractError::Limit(self.field)), self.issue)
    }
}

pub fn encode(
    descriptor: &PluginDescriptor, limits: &ContractLimits,
) -> Result<Vec<u8>, ContractError> {
    descriptor.validate(limits)?;
    let document = EncodedDocument {
        schema: 1,
        metadata: descriptor.metadata().map(|metadata| EncodedMetadata {
            name: metadata.name(),
            version: metadata.version().to_string(),
        }),
        exports: EncodedExports(descriptor.contract()),
        imports: EncodedImports(descriptor.contract()),
    };
    let mut output = EncodedBytes {
        bytes: Vec::new(),
        limit: limits.max_contract_bytes,
    };
    serde_json::to_writer(&mut output, &document).map_err(|error| {
        if error.is_io() {
            ContractError::Limit("max_contract_bytes")
        } else {
            json_error(&error)
        }
    })?;
    Ok(output.bytes)
}

struct EncodedBytes {
    bytes: Vec<u8>,
    limit: usize,
}

impl io::Write for EncodedBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.bytes.len() {
            return Err(io::Error::other("contract encoding limit"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Serialize)]
struct EncodedDocument<'a> {
    schema: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    metadata: Option<EncodedMetadata<'a>>,
    exports: EncodedExports<'a>,
    imports: EncodedImports<'a>,
}

#[derive(Serialize)]
struct EncodedMetadata<'a> {
    name: &'a str,
    version: String,
}

struct EncodedExports<'a>(&'a PluginContract);

#[derive(Serialize)]
struct EncodedExport<'a> {
    name: &'a str,
    version: String,
    methods: EncodedMethods<'a>,
}

impl Serialize for EncodedExports<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.exports().map(|(capability, methods)| EncodedExport {
            name: capability.name(),
            version: capability.version().to_string(),
            methods: EncodedMethods(methods),
        }))
    }
}

struct EncodedImports<'a>(&'a PluginContract);

#[derive(Serialize)]
struct EncodedImport<'a> {
    alias: &'a str,
    name: &'a str,
    version: String,
    methods: EncodedMethods<'a>,
    requirement: &'static str,
}

impl Serialize for EncodedImports<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.imports().map(|(alias, import)| EncodedImport {
            alias,
            name: import.capability().name(),
            version: import.capability().version().to_string(),
            methods: EncodedMethods(import.methods()),
            requirement: import.requirement().as_str(),
        }))
    }
}

struct EncodedMethods<'a>(&'a MethodSet);

impl Serialize for EncodedMethods<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter())
    }
}
