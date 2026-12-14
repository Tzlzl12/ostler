//! The interface crate publishes static protocol fragments and dispatch.
//! A single plugin entry joins those fragments at compile time.
use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::format_ident;
use syn::{Ident, Token, parse::ParseStream};

mod capability;
mod plugin;

/// Describe one protocol with explicit `name`, `version` and `codec` options.
/// Each synchronous method accepts owned values and returns `Result<T, E>`.
/// The Rust identifier is also its wire name unless overridden by `#[wire("...")]`.
/// The generated client reserves `is_bound` for binding queries. To expose a
/// business operation with that wire name, use `#[wire("is_bound")]` on a
/// differently named method.
/// With the SDK's host feature a trait named `Store` also generates
/// `StoreApi::client(&instance)`, `StoreApi::export()` and
/// `StoreApi::dispatch_native(state, &request)`.
#[proc_macro_attribute]
pub fn capability(args: TokenStream, item: TokenStream) -> TokenStream {
    capability::expand(args.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Generate the sole Guest entry, build marker and restricted clients.
/// Specify `state: Type`, `exports: [path::Trait, ...]`, then
/// `imports: [CLIENT: path::Trait("alias", required, [method, ...]), ...]`.
/// Use the original qualified trait path so its generated sibling module
/// can be resolved. Method lists use Rust identifiers, including for renamed
/// wire methods. An empty list grants only a binding query. Replace
/// `required` with `optional` to permit an unbound import. An optional
/// `metadata: ("Display name", "1.0.0")` field follows the imports.
#[proc_macro]
pub fn export_plugin(input: TokenStream) -> TokenStream {
    plugin::expand(input.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

fn field(input: ParseStream, name: &str) -> syn::Result<()> {
    let ident: Ident = input.parse()?;
    if ident != name {
        return Err(syn::Error::new(ident.span(), format!("expected {name}")));
    }
    input.parse::<Token![:]>()?;
    Ok(())
}

fn api(name: &Ident) -> Ident {
    format_ident!("{name}Api")
}
fn permission(method: &Ident) -> Ident {
    format_ident!("Allow_{method}")
}
fn wire(method: &Ident) -> Ident {
    format_ident!("WIRE_{method}")
}
