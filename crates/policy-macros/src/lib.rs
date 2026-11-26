//! Compile-time input adaptation. Runtime authority remains in BehaviorPolicy.

use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use proc_macro::TokenStream;
use quote::quote;
use serde::Deserialize;
use syn::{
    LitStr, Token,
    parse::{Parse, ParseStream},
    parse_macro_input,
};

const MAX_POLICY_BYTES: u64 = 64 * 1024;

struct Input {
    policy_type: syn::Path,
    source: LitStr,
}

impl Parse for Input {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let policy_type = input.parse()?;
        input.parse::<Token![,]>()?;
        let source = input.parse()?;
        if !input.is_empty() {
            input.parse::<Token![,]>()?;
        }
        Ok(Self {
            policy_type,
            source,
        })
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Policy {
    config_read: bool,
    package_loading: Option<PackageLoading>,
    dependency_start: bool,
    existing_instances: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PackageLoading {
    All(bool),
    Directories(Vec<String>),
}

/// Implementation detail used by kernel's hygienic public macro bridge.
#[proc_macro]
pub fn __behavior_policy(tokens: TokenStream) -> TokenStream {
    let input = parse_macro_input!(tokens as Input);
    match expand(input) {
        Ok(tokens) => tokens,
        Err(error) => error.into_compile_error().into(),
    }
}

fn expand(input: Input) -> syn::Result<TokenStream> {
    let path = source_path(&input)?;
    let source = path
        .to_str()
        .ok_or_else(|| syn::Error::new(input.source.span(), "policy source path must be UTF-8"))?;
    let fail = |message: String| {
        syn::Error::new(input.source.span(), format!("policy {source:?}: {message}"))
    };
    let metadata = std::fs::metadata(&path).map_err(|error| fail(error.to_string()))?;
    if !metadata.is_file() {
        return Err(fail("not a regular file".into()));
    }
    let mut text = String::new();
    File::open(&path)
        .and_then(|file| file.take(MAX_POLICY_BYTES + 1).read_to_string(&mut text))
        .map_err(|error| fail(error.to_string()))?;
    if text.len() as u64 > MAX_POLICY_BYTES {
        return Err(fail("source exceeds 64 KiB".into()));
    }
    let policy: Policy = toml::from_str(&text).map_err(|error| fail(error.to_string()))?;
    if let Some(PackageLoading::Directories(directories)) = &policy.package_loading
        && directories.iter().any(String::is_empty)
    {
        return Err(fail("package_loading contains an empty directory".into()));
    }

    let policy_type = input.policy_type;
    let variable = syn::Ident::new("__kernel_policy", proc_macro::Span::mixed_site().into());
    let mut grants = Vec::new();
    if policy.config_read {
        grants.push(quote! { #variable = #variable.allow_config_read(); });
    }
    match policy.package_loading {
        Some(PackageLoading::All(true)) => {
            grants.push(quote! { #variable = #variable.allow_package_loading(); });
        }
        Some(PackageLoading::Directories(directories)) if !directories.is_empty() => {
            // Keep generation linear and avoid a deeply nested method-call AST.
            let directory =
                syn::Ident::new("__kernel_directory", proc_macro::Span::mixed_site().into());
            grants.push(quote! {
                for #directory in [#(#directories),*] {
                    #variable = #variable.allow_package_directory(#directory);
                }
            });
        }
        _ => {}
    }
    if policy.dependency_start {
        grants.push(quote! { #variable = #variable.allow_dependency_start(); });
    }
    if policy.existing_instances {
        grants.push(quote! { #variable = #variable.allow_existing_instances(); });
    }
    let constructor = quote! { <#policy_type as ::core::default::Default>::default() };
    let expression = if grants.is_empty() {
        constructor
    } else {
        quote! {{
            let mut #variable = #constructor;
            #(#grants)*
            #variable
        }}
    };
    let tracked_source = LitStr::new(source, input.source.span());
    Ok(quote! {{
        // A compiler input dependency, not a runtime read or runtime TOML parser.
        const _: &str = ::core::include_str!(#tracked_source);
        #expression
    }}
    .into())
}

fn source_path(input: &Input) -> syn::Result<PathBuf> {
    let source = input.source.value();
    if source.is_empty() {
        return Err(syn::Error::new(
            input.source.span(),
            "empty policy source path",
        ));
    }
    let path = Path::new(&source);
    if path.is_absolute() {
        return Ok(path.to_owned());
    }
    let base = std::env::var_os("CARGO_MANIFEST_DIR").ok_or_else(|| {
        syn::Error::new(
            input.source.span(),
            "relative policy source requires Cargo's CARGO_MANIFEST_DIR",
        )
    })?;
    Ok(PathBuf::from(base).join(path))
}
