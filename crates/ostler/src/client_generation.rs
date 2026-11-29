//! Pure source generation for named byte clients declared by a manifest.

use quote::quote;
use syn::Ident;

use crate::Manifest;

/// A manifest or Rust name cannot describe a generated client.
#[derive(Debug, thiserror::Error)]
pub enum ClientGenerationError {
    #[error("cannot generate a client from an invalid manifest: {0}")]
    InvalidManifest(#[source] crate::Error),
    #[error(
        "manifest does not provide capability {capability:?}; select a name from manifest.provides"
    )]
    UnknownCapability { capability: String },
    #[error(
        "invalid Rust client type name {name:?}; use a single identifier without an r# prefix (keywords are escaped automatically)"
    )]
    InvalidClientName { name: String },
    #[error(
        "command {method:?} in capability {capability:?} cannot be a Rust method name; use a single identifier without an r# prefix (keywords are escaped automatically)"
    )]
    InvalidMethodName { capability: String, method: String },
}

/// Generate a named, byte-oriented guest client for one provided capability.
///
/// The returned source can be used as a normal Rust module or with `include!`.
/// It depends on `kernel-sdk` in the consuming guest, not on this host crate.
/// This repository's generator is verified with kernel-sdk 0.1.0 from the same
/// repository revision; that version alone does not identify unpublished changes.
/// Before first publication, its emitted `__private::Contract` and `ContractClient`
/// dependencies may be refactored with SDK, generator and consumers migrated
/// together. Such changes may require regenerating and rebuilding consumers.
/// Commands retain their exact wire names and appear in manifest key order.
/// Rust keywords are raw-escaped automatically; already raw-prefixed names and
/// names that cannot be Rust identifiers are rejected rather than renamed.
/// The complete manifest is validated, including programmatically built values.
/// No files are read or written, and no runtime or plugin is instantiated.
pub fn generate_guest_client(
    manifest: &Manifest, capability: &str, client_name: &str,
) -> Result<String, ClientGenerationError> {
    let ClientDeclaration {
        client,
        version,
        methods,
    } = validate_client(manifest, capability, client_name)?;
    // The generated tuple constructor and parameter share the value namespace.
    let handle = if client == "__client" {
        quote!(__handle)
    } else {
        quote!(__client)
    };
    let methods = methods.into_iter().map(|(method, name)| {
        quote! {
            pub fn #name(
                &self, payload: &[::core::primitive::u8],
            ) -> ::core::result::Result<
                ::std::vec::Vec<::core::primitive::u8>, ::kernel_sdk::CallError,
            > {
                self.0.call(#method, payload)
            }
        }
    });
    let id_toml = toml::Value::String(capability.to_owned()).to_string();
    let version_toml = toml::Value::String(version.clone()).to_string();
    let source = quote! {
        pub struct #client(::kernel_sdk::Client);

        impl #client {
            #(#methods)*
        }

        impl ::kernel_sdk::__private::Contract for #client {
            const ID: &'static ::core::primitive::str = #capability;
            const VERSION: &'static ::core::primitive::str = #version;
            const ID_TOML: &'static ::core::primitive::str = #id_toml;
            const VERSION_TOML: &'static ::core::primitive::str = #version_toml;
        }

        impl ::kernel_sdk::__private::ContractClient for #client {
            fn __from_client(#handle: ::kernel_sdk::Client) -> Self {
                Self(#handle)
            }
        }
    };
    Ok(format!("{source}\n"))
}

/// Generate a named host client for one exact capability version.
///
/// Each method submits the request and returns an operation. Drive the Kernel
/// to complete the operation. The generated code uses the core `ostler` API.
pub fn generate_host_client(
    manifest: &Manifest, capability: &str, client_name: &str,
) -> Result<String, ClientGenerationError> {
    let ClientDeclaration {
        client,
        version,
        methods,
    } = validate_client(manifest, capability, client_name)?;
    let methods = methods.into_iter().map(|(method, name)| {
        quote! {
            pub fn #name(
                &self, kernel: &mut ::ostler::Kernel, payload: ::std::vec::Vec<::core::primitive::u8>,
            ) -> ::ostler::Result<::ostler::Operation<::std::vec::Vec<::core::primitive::u8>>> {
                kernel.submit(&self.handle, #method, payload)
            }
        }
    });
    let source = quote! {
        #[derive(::core::clone::Clone, ::core::fmt::Debug)]
        pub struct #client {
            handle: ::ostler::CapabilityHandle,
        }

        impl #client {
            #(#methods)*
        }

        impl ::ostler::HostClient for #client {
            const CAPABILITY: &'static ::core::primitive::str = #capability;
            const VERSION: &'static ::core::primitive::str = #version;

            fn bind(kernel: &::ostler::Kernel, instance: ::ostler::InstanceId) -> ::ostler::Result<Self> {
                let handle = kernel.capability_exact(
                    instance,
                    <Self as ::ostler::HostClient>::CAPABILITY,
                    <Self as ::ostler::HostClient>::VERSION,
                )?;
                ::core::result::Result::Ok(Self { handle })
            }

            fn handle(&self) -> &::ostler::CapabilityHandle {
                &self.handle
            }
        }
    };
    Ok(format!("{source}\n"))
}

struct ClientDeclaration<'a> {
    client: Ident,
    version: String,
    methods: Vec<(&'a str, Ident)>,
}

fn validate_client<'a>(
    manifest: &'a Manifest, capability: &str, client_name: &str,
) -> Result<ClientDeclaration<'a>, ClientGenerationError> {
    manifest
        .validate()
        .map_err(ClientGenerationError::InvalidManifest)?;
    let provided = manifest.provides.get(capability).ok_or_else(|| {
        ClientGenerationError::UnknownCapability {
            capability: capability.to_owned(),
        }
    })?;
    let client =
        rust_identifier(client_name).ok_or_else(|| ClientGenerationError::InvalidClientName {
            name: client_name.to_owned(),
        })?;
    let mut methods = Vec::with_capacity(provided.commands.len());
    for method in provided.commands.keys() {
        let name =
            rust_identifier(method).ok_or_else(|| ClientGenerationError::InvalidMethodName {
                capability: capability.to_owned(),
                method: method.clone(),
            })?;
        methods.push((method.as_str(), name));
    }
    Ok(ClientDeclaration {
        client,
        version: provided.version.to_string(),
        methods,
    })
}

fn rust_identifier(name: &str) -> Option<Ident> {
    // Comparing the parsed spelling also rejects whitespace and comments that
    // parse_str would otherwise accept around a single identifier.
    if name.starts_with("r#") {
        return None;
    }
    // syn's identifier keyword table predates the Rust 2024 `gen` keyword.
    if name != "gen"
        && let Ok(ident) = syn::parse_str::<Ident>(name)
        && ident == name
    {
        return Some(ident);
    }
    // Let Rust's parser decide which keywords may be raw identifiers. In
    // particular crate, self, Self, super and _ cannot be made legal this way.
    let raw = format!("r#{name}");
    syn::parse_str::<Ident>(&raw)
        .ok()
        .filter(|ident| *ident == raw)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{ClientGenerationError, generate_guest_client};
    use crate::{CommandDecl, Manifest, ProvidedCapability};

    fn manifest(methods: &[&str]) -> Manifest {
        Manifest {
            id: "provider".into(),
            version: "9.0.0".parse().unwrap(),
            provides: BTreeMap::from([(
                "counter".into(),
                ProvidedCapability {
                    version: "1.2.3".parse().unwrap(),
                    commands: methods
                        .iter()
                        .map(|name| ((*name).into(), CommandDecl::default()))
                        .collect(),
                },
            )]),
            dependencies: BTreeMap::new(),
        }
    }

    #[test]
    fn rejects_raw_aliases_and_non_identifier_wire_names() {
        for method in [
            "_",
            "crate",
            "self",
            "Self",
            "super",
            "r#run",
            "r#type",
            "two-words",
            "1run",
            "run()",
            "run/**/",
        ] {
            let error = generate_guest_client(&manifest(&[method]), "counter", "CounterClient")
                .unwrap_err();
            assert!(
                matches!(
                    error,
                    ClientGenerationError::InvalidMethodName { method: rejected, .. }
                        if rejected == method
                ),
                "accepted method {method:?}"
            );
        }
    }

    #[test]
    fn rejects_invalid_client_names_without_normalizing_them() {
        for name in [
            "",
            "_",
            "crate",
            "self",
            "Self",
            "super",
            "r#Counter",
            "r#type",
            "Counter<T>",
            "counter::Client",
            "Counter Client",
            "Counter/**/",
            " Counter",
        ] {
            assert!(
                matches!(
                    generate_guest_client(&manifest(&[]), "counter", name),
                    Err(ClientGenerationError::InvalidClientName { name: rejected })
                        if rejected == name
                ),
                "accepted client name {name:?}"
            );
        }
    }

    #[test]
    fn validates_programmatic_manifests_before_generation() {
        let mut manifest = manifest(&["run"]);
        manifest
            .provides
            .get_mut("counter")
            .unwrap()
            .commands
            .get_mut("run")
            .unwrap()
            .dependencies
            .push("missing".into());
        assert!(matches!(
            generate_guest_client(&manifest, "counter", "CounterClient"),
            Err(ClientGenerationError::InvalidManifest(_))
        ));
    }

    #[test]
    fn never_selects_a_capability_implicitly() {
        for capability in ["", "absent"] {
            assert!(matches!(
                generate_guest_client(&manifest(&[]), capability, "CounterClient"),
                Err(ClientGenerationError::UnknownCapability { capability: rejected })
                    if rejected == capability
            ));
        }
    }
}
