use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::ext::IdentExt;
use syn::{FnArg, ItemTrait, Pat, TraitItem};

use crate::{Options, cfg, check_method, is_bytes, quoted};

pub(super) fn expand(args: TokenStream, input: TokenStream) -> syn::Result<TokenStream> {
    let options: Options = syn::parse2(args)?;
    let item: ItemTrait = syn::parse2(input)?;
    item.modifiers.require_empty()?;
    if item.unsafety.is_some()
        || !item.generics.params.is_empty()
        || item.generics.where_clause.is_some()
        || !item.supertraits.is_empty()
    {
        return Err(syn::Error::new_spanned(
            &item,
            "interface must be a safe, non-generic trait without supertraits",
        ));
    }
    let trait_name = &item.ident;
    let client = format_ident!("{}Client", trait_name);
    let visibility = &item.vis;
    let outer_cfg = cfg(&item.attrs)?;
    let mut inherent = Vec::new();
    let mut implementations = Vec::new();
    for method in &item.items {
        let TraitItem::Fn(method) = method else {
            return Err(syn::Error::new_spanned(
                method,
                "interfaces contain method declarations only",
            ));
        };
        check_method(&method.sig)?;
        if method.default.is_some() || method.sig.inputs.len() != 2 {
            return Err(syn::Error::new_spanned(
                method,
                "interface methods declare one &[u8] payload and no default body",
            ));
        }
        let FnArg::Typed(payload) = &method.sig.inputs[1] else {
            unreachable!()
        };
        let Pat::Ident(payload_name) = &*payload.pat else {
            return Err(syn::Error::new_spanned(
                payload,
                "payload needs a simple parameter name",
            ));
        };
        if !is_bytes(&payload.ty) {
            return Err(syn::Error::new_spanned(
                &payload.ty,
                "this protocol profile takes &[u8]; no implicit codec is selected",
            ));
        }
        let name = &method.sig.ident;
        let name_string = name.unraw().to_string();
        let payload_name = &payload_name.ident;
        let sig = &method.sig;
        let method_cfg = cfg(&method.attrs)?;
        inherent.push(quote! {
            #(#method_cfg)*
            pub #sig { self.0.call(#name_string, #payload_name) }
        });
        implementations.push(quote! {
            #(#method_cfg)*
            #sig { Self::#name(self, #payload_name) }
        });
    }
    let id = &options.id;
    let version = &options.version;
    let id_toml = quoted(&id.value());
    let version_toml = quoted(&version.value());
    Ok(quote! {
        #item
        #(#outer_cfg)*
        impl ::kernel_sdk::__private::Contract for dyn #trait_name {
            const ID: &'static str = #id;
            const VERSION: &'static str = #version;
            const ID_TOML: &'static str = #id_toml;
            const VERSION_TOML: &'static str = #version_toml;
        }
        #(#outer_cfg)*
        #visibility struct #client(::kernel_sdk::Client);
        #(#outer_cfg)*
        impl #client { #(#inherent)* }
        #(#outer_cfg)*
        impl #trait_name for #client { #(#implementations)* }
        #(#outer_cfg)*
        impl ::kernel_sdk::__private::Contract for #client {
            const ID: &'static str = <dyn #trait_name as ::kernel_sdk::__private::Contract>::ID;
            const VERSION: &'static str = <dyn #trait_name as ::kernel_sdk::__private::Contract>::VERSION;
            const ID_TOML: &'static str = <dyn #trait_name as ::kernel_sdk::__private::Contract>::ID_TOML;
            const VERSION_TOML: &'static str = <dyn #trait_name as ::kernel_sdk::__private::Contract>::VERSION_TOML;
        }
        #(#outer_cfg)*
        impl ::kernel_sdk::__private::ContractClient for #client {
            fn __resolve(alias: &str) -> ::core::result::Result<Self, ::kernel_sdk::CallError> {
                ::kernel_sdk::Client::resolve(alias)?
                    .map(Self).ok_or_else(|| ::kernel_sdk::CallError::NotBound(alias.into()))
            }
        }
    })
}
