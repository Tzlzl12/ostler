use super::{Tokens, api, permission, wire};
use ostler_contract::{ContractLimits, ExportDecl, PluginContract};
use quote::{format_ident, quote};
use syn::{
    FnArg, GenericArgument, ItemTrait, LitStr, Path, PathArguments, ReturnType, TraitItem, Type,
    ext::IdentExt, parse::Parser, visit::Visit,
};

struct Owned(bool);

impl<'ast> Visit<'ast> for Owned {
    fn visit_type(&mut self, ty: &'ast Type) {
        if !matches!(
            ty,
            Type::Path(_) | Type::Tuple(_) | Type::Array(_) | Type::Paren(_)
        ) {
            self.0 = false;
        }
        syn::visit::visit_type(self, ty);
    }
}

fn result_types(output: &ReturnType) -> Option<(&Type, &Type)> {
    let ReturnType::Type(_, ty) = output else {
        return None;
    };
    let Type::Path(path) = ty.as_ref() else {
        return None;
    };
    let last = path.path.segments.last()?;
    let PathArguments::AngleBracketed(generic) = &last.arguments else {
        return None;
    };
    if last.ident != "Result" || generic.args.len() != 2 {
        return None;
    }
    let (GenericArgument::Type(ok), GenericArgument::Type(error)) =
        (&generic.args[0], &generic.args[1])
    else {
        return None;
    };
    Some((ok, error))
}

pub fn expand(args: Tokens, item: Tokens) -> syn::Result<Tokens> {
    let mut interface: ItemTrait = syn::parse2(item)?;
    let (mut name, mut version, mut codec) = (None, None, None);
    syn::meta::parser(|attr| {
        if attr.path.is_ident("name") && name.is_none() {
            name = Some(attr.value()?.parse::<LitStr>()?);
        } else if attr.path.is_ident("version") && version.is_none() {
            version = Some(attr.value()?.parse::<LitStr>()?);
        } else if attr.path.is_ident("codec") && codec.is_none() {
            codec = Some(attr.value()?.parse::<Path>()?);
        } else {
            return Err(attr.error("unknown or duplicate capability option"));
        }
        Ok(())
    })
    .parse2(args)?;
    let (Some(name), Some(version), Some(codec)) = (name, version, codec) else {
        return Err(syn::Error::new_spanned(
            interface.ident,
            "expected name, version and codec",
        ));
    };
    let ident = &interface.ident;
    let vis = &interface.vis;
    let module = api(ident);
    if !interface.generics.params.is_empty()
        || interface.generics.where_clause.is_some()
        || interface.unsafety.is_some()
        || !interface.supertraits.is_empty()
    {
        return Err(syn::Error::new_spanned(
            ident,
            "expected a safe non-generic capability trait",
        ));
    }
    let mut methods = Vec::new();
    let mut clients = Tokens::new();
    let mut arms = Tokens::new();
    for item in &mut interface.items {
        let TraitItem::Fn(function) = item else {
            return Err(syn::Error::new_spanned(
                item,
                "expected a capability method",
            ));
        };
        let sig = &function.sig;
        let method = &sig.ident;
        if sig.constness.is_some()
            || sig.asyncness.is_some()
            || !matches!(sig.safety, syn::Safety::Default)
            || sig.abi.is_some()
            || sig.variadic.is_some()
            || !sig.generics.params.is_empty()
            || sig.generics.where_clause.is_some()
            || !sig
                .receiver()
                .is_some_and(|r| matches!(r.kind, syn::ReceiverKind::Reference(_, None, _)))
        {
            return Err(syn::Error::new_spanned(
                sig,
                "expected safe synchronous non-generic method with &self or &mut self",
            ));
        }
        if method.unraw() == "is_bound" {
            return Err(syn::Error::new_spanned(
                method,
                r#"is_bound is reserved for binding queries. Use #[wire("is_bound")] on a different Rust method name"#,
            ));
        }
        let mut custom = None;
        for attr in &function.attrs {
            if attr.path().is_ident("wire") {
                if custom.replace(attr.parse_args::<LitStr>()?).is_some() {
                    return Err(syn::Error::new_spanned(attr, "duplicate wire name"));
                }
            } else if attr.path().is_ident("cfg") || attr.path().is_ident("cfg_attr") {
                return Err(syn::Error::new_spanned(
                    attr,
                    "conditional methods are unsupported",
                ));
            }
        }
        function.attrs.retain(|attr| !attr.path().is_ident("wire"));
        let wire_name = custom.map_or_else(|| method.to_string(), |s| s.value());
        methods.push(wire_name.clone());
        let (ok, error) = result_types(&sig.output)
            .ok_or_else(|| syn::Error::new_spanned(sig, "expected Result<Success, Error>"))?;
        let mut owned = Owned(true);
        owned.visit_signature(sig);
        if !owned.0 {
            return Err(syn::Error::new_spanned(
                sig,
                "expected owned application types",
            ));
        }
        let mut types = Vec::new();
        for input in sig.inputs.iter().skip(1) {
            let FnArg::Typed(arg) = input else {
                unreachable!()
            };
            types.push(&arg.ty);
        }
        let args: Vec<_> = (0..types.len()).map(|n| format_ident!("arg_{n}")).collect();
        let allow = permission(method);
        let constant = wire(method);
        clients.extend(quote! {
            #[allow(non_camel_case_types)]
            pub trait #allow {}
            #[allow(non_upper_case_globals)]
            pub const #constant: &str = #wire_name;
            impl<__Alias: ::ostler_sdk::glue::Alias + #allow> Client<__Alias> {
                pub fn #method(&self, #(#args: #types),*) -> ::std::result::Result<#ok, ::ostler_sdk::TypedCallError<#error>> {
                    ::ostler_sdk::glue::invoke::<#codec, _, _, _>(__Alias::NAME, #constant, (#(#args,)*))
                }
            }
        });
        arms.extend(quote! {
            #wire_name => ::ostler_sdk::glue::dispatch::<#codec, (#(#types,)*), #ok, #error>(
                payload, |(#(#args,)*)| <__State as super::#ident>::#method(state, #(#args),*)
            ),
        });
    }
    let limits = ContractLimits::default();
    PluginContract::new(
        &limits,
        [ExportDecl {
            name: name.value(),
            version: version.value(),
            methods: methods.clone(),
        }],
        [],
    )
    .map_err(|error| syn::Error::new_spanned(ident, error))?;
    let identity = format!(
        r#""name":"{}","version":"{}""#,
        name.value(),
        version.value()
    );
    methods.sort();
    let export = format!(
        "{{{identity},\"methods\":{}}}",
        serde_json::to_string(&methods).unwrap()
    );
    Ok(quote! {
        #interface
        #[allow(non_snake_case)]
        #vis mod #module {
            #[allow(unused_imports)]
            use super::*;
            pub const NAME: &str = #name;
            pub const VERSION: &str = #version;
            pub const IDENTITY: &str = #identity;
            pub const EXPORT: &str = #export;
            pub struct Client<A>(pub ::std::marker::PhantomData<A>);
            impl<A: ::ostler_sdk::glue::Alias> Client<A> {
                pub fn is_bound(&self) -> ::std::result::Result<bool, ::ostler_sdk::GuestError> {
                    ::ostler_sdk::is_bound(A::NAME)
                }
            }
            #clients
            pub fn dispatch<__State: super::#ident>(state: &mut __State, method: &str, payload: &[u8])
                -> ::std::result::Result<Vec<u8>, ::ostler_sdk::GuestError>
            {
                match method {
                    #arms
                    _ => Err(::ostler_sdk::GuestError::MethodDenied),
                }
            }
        }
    })
}
