//! Rust declarations are the source of generated clients, dispatch and metadata.
//! Expansion writes no files and uses no cross-expansion registration state.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use syn::{
    Attribute, Ident, LitStr, Signature, Token, Type,
    parse::{Parse, ParseStream},
};

mod interface;
mod plugin;

#[proc_macro_attribute]
pub fn interface(args: TokenStream, input: TokenStream) -> TokenStream {
    finish(interface::expand(args.into(), input.into()))
}

#[proc_macro_attribute]
pub fn plugin(args: TokenStream, input: TokenStream) -> TokenStream {
    finish(plugin::expand(args.into(), input.into()))
}

fn finish(result: syn::Result<Tokens>) -> TokenStream {
    result.unwrap_or_else(syn::Error::into_compile_error).into()
}

struct Options {
    id: LitStr,
    version: LitStr,
}

impl Parse for Options {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let (mut id, mut version) = (None, None);
        while !input.is_empty() {
            let key: Ident = input.parse()?;
            input.parse::<Token![=]>()?;
            let duplicate = match key.to_string().as_str() {
                "id" => id.replace(input.parse::<LitStr>()?).is_some(),
                "version" => version.replace(input.parse::<LitStr>()?).is_some(),
                "state" => {
                    return Err(syn::Error::new(
                        key.span(),
                        "state has been removed; interface requires explicit id and version",
                    ));
                }
                _ => return Err(syn::Error::new(key.span(), "expected id or version")),
            };
            if duplicate {
                return Err(syn::Error::new(key.span(), "duplicate option"));
            }
            if input.is_empty() {
                break;
            }
            input.parse::<Token![,]>()?;
        }
        Ok(Self {
            id: id.ok_or_else(|| input.error("id is required"))?,
            version: version.ok_or_else(|| input.error("version is required"))?,
        })
    }
}

fn quoted(value: &str) -> String {
    toml::Value::String(value.into()).to_string()
}

fn cfg(attrs: &[Attribute]) -> syn::Result<Vec<Attribute>> {
    if let Some(attr) = attrs.iter().find(|attr| attr.path().is_ident("cfg_attr")) {
        return Err(syn::Error::new_spanned(
            attr,
            "use direct #[cfg] on contract declarations; conditional attribute rewriting is unsupported",
        ));
    }
    Ok(attrs
        .iter()
        .filter(|attr| attr.path().is_ident("cfg"))
        .cloned()
        .collect())
}

fn check_method(sig: &Signature) -> syn::Result<()> {
    if sig.constness.is_some()
        || sig.asyncness.is_some()
        || !matches!(sig.safety, syn::Safety::Default)
        || sig.abi.is_some()
        || sig.variadic.is_some()
        || !sig.generics.params.is_empty()
        || sig.generics.where_clause.is_some()
    {
        return Err(syn::Error::new_spanned(
            sig,
            "contract methods must be safe, synchronous and non-generic",
        ));
    }
    if !sig
        .receiver()
        .is_some_and(|receiver| matches!(receiver.kind, syn::ReceiverKind::Reference(..)))
    {
        return Err(syn::Error::new_spanned(
            sig,
            "contract methods require &self or &mut self",
        ));
    }
    Ok(())
}

fn is_bytes(ty: &Type) -> bool {
    matches!(ty, Type::Reference(reference) if reference.mutability.is_none()
        && matches!(&*reference.elem, Type::Slice(slice) if matches!(&*slice.elem, Type::Path(path) if path.path.is_ident("u8"))))
}
