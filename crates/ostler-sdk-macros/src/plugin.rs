use super::{Tokens, api, field, permission, wire};
use ostler_contract::{ContractLimits, PluginMetadata, is_identifier};
use quote::{format_ident, quote};
use std::collections::BTreeSet;
use syn::{
    Ident, LitStr, Path, Token, Type, bracketed, parenthesized,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
};

struct Entry {
    state: Type,
    exports: Punctuated<Path, Token![,]>,
    imports: Punctuated<Import, Token![,]>,
    metadata: Option<(LitStr, LitStr)>,
}

struct Import {
    client: Ident,
    path: Path,
    alias: LitStr,
    requirement: Ident,
    methods: Punctuated<Ident, Token![,]>,
}

impl Parse for Entry {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        field(input, "state")?;
        let state = input.parse()?;
        input.parse::<Token![,]>()?;
        field(input, "exports")?;
        let list;
        bracketed!(list in input);
        let exports = list.parse_terminated(Path::parse_mod_style, Token![,])?;
        input.parse::<Token![,]>()?;
        field(input, "imports")?;
        let list;
        bracketed!(list in input);
        let imports = list.parse_terminated(Import::parse, Token![,])?;
        input.parse::<Option<Token![,]>>()?;
        let metadata = if input.is_empty() {
            None
        } else {
            field(input, "metadata")?;
            let pair;
            parenthesized!(pair in input);
            let name = pair.parse()?;
            pair.parse::<Token![,]>()?;
            let version = pair.parse()?;
            input.parse::<Option<Token![,]>>()?;
            Some((name, version))
        };
        Ok(Self {
            state,
            exports,
            imports,
            metadata,
        })
    }
}

impl Parse for Import {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let client = input.parse()?;
        input.parse::<Token![:]>()?;
        let path = input.call(Path::parse_mod_style)?;
        let args;
        parenthesized!(args in input);
        let alias = args.parse()?;
        args.parse::<Token![,]>()?;
        let requirement: Ident = args.parse()?;
        if requirement != "required" && requirement != "optional" {
            return Err(syn::Error::new(
                requirement.span(),
                "expected required or optional",
            ));
        }
        args.parse::<Token![,]>()?;
        let list;
        bracketed!(list in args);
        let methods = list.parse_terminated(Ident::parse, Token![,])?;
        Ok(Self {
            client,
            path,
            alias,
            requirement,
            methods,
        })
    }
}

fn module(mut path: Path) -> Path {
    let last = path.segments.last_mut().unwrap();
    last.ident = api(&last.ident);
    path
}

pub fn expand(input: Tokens) -> syn::Result<Tokens> {
    let Entry {
        state,
        exports,
        imports,
        metadata,
    } = syn::parse2(input)?;
    let limits = ContractLimits::default();
    let mut header = String::from(r#"{"schema":1,"#);
    if let Some((name, version)) = metadata {
        PluginMetadata::new(&limits, &name.value(), &version.value())
            .map_err(|e| syn::Error::new(name.span(), e))?;
        let display = serde_json::to_string(&name.value()).unwrap();
        header.push_str(&format!(
            r#""metadata":{{"name":{display},"version":"{}"}},"#,
            version.value()
        ));
    }
    header.push_str(r#""exports":["#);
    let mut parts = quote!(#header,);
    let mut arms = Tokens::new();
    let mut identities = Tokens::new();
    for (index, path) in exports.into_iter().enumerate() {
        let api = module(path);
        if index != 0 {
            parts.extend(quote!(",",));
        }
        parts.extend(quote!(#api::EXPORT,));
        identities.extend(quote!(#api::IDENTITY,));
        arms.extend(quote! {
            (#api::NAME, #api::VERSION) => #api::dispatch(state, method, payload),
        });
    }
    parts.extend(quote!(r#"],"imports":["#,));
    let mut aliases = BTreeSet::new();
    let mut clients = Tokens::new();
    for (
        index,
        Import {
            client,
            path,
            alias,
            requirement,
            methods,
        },
    ) in imports.into_iter().enumerate()
    {
        if !is_identifier(&alias.value())
            || alias.value().len() > limits.max_identifier_bytes
            || !aliases.insert(alias.value())
        {
            return Err(syn::Error::new(
                alias.span(),
                "invalid or duplicate import alias",
            ));
        }
        let api = module(path);
        let tag = format_ident!("__OstlerAlias_{client}");
        clients.extend(quote! {
            #[allow(non_camel_case_types)]
            struct #tag;
            impl ::ostler_sdk::glue::Alias for #tag { const NAME: &'static str = #alias; }
            const #client: #api::Client<#tag> = #api::Client(::std::marker::PhantomData);
        });
        if index != 0 {
            parts.extend(quote!(",",));
        }
        let prefix = format!(r#"{{"alias":"{}","#, alias.value());
        let suffix = format!(r#"],"requirement":"{requirement}"}}"#);
        parts.extend(quote!(#prefix, #api::IDENTITY, r#","methods":["#,));
        for (n, method) in methods.iter().enumerate() {
            let allow = permission(method);
            let constant = wire(method);
            clients.extend(quote!(impl #api::#allow for #tag {}));
            if n != 0 {
                parts.extend(quote!(",",));
            }
            parts.extend(quote!("\"", #api::#constant, "\"",));
        }
        parts.extend(quote!(#suffix,));
    }
    Ok(quote! {
        #clients
        const _: () = ::ostler_sdk::glue::check_exports(&[#identities]);
        ::ostler_sdk::__ostler_export!(#state,
            |state: &mut #state, name: &str, version: &str, method: &str, payload: &[u8]| {
                match (name, version) {
                    #arms
                    _ => Err(::ostler_sdk::GuestError::MethodDenied),
                }
            },
            &[#parts "]}"]
        );
    })
}
