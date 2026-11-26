//! One `#[provider]` struct owns every require client. Trait and inherent exports
//! share manifest generation and dispatch; inherent API versions are explicit.

use proc_macro2::{Ident, TokenStream};
use quote::{quote, quote_spanned};
use syn::ext::IdentExt;
use syn::{
    Attribute, Fields, FnArg, Item, ItemImpl, ItemMod, ItemStruct, LitStr, Pat, Token, Type,
    parse::{Parse, ParseStream},
};

use crate::{cfg, check_method, is_bytes, quoted};

struct PluginOptions {
    id: Option<LitStr>,
    version: Option<LitStr>,
    api_version: Option<LitStr>,
}

impl Parse for PluginOptions {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let (mut id, mut version, mut api_version) = (None, None, None);
        while !input.is_empty() {
            let key: Ident = input.parse()?;
            input.parse::<Token![=]>()?;
            let duplicate = match key.to_string().as_str() {
                "id" => id.replace(input.parse::<LitStr>()?).is_some(),
                "version" => version.replace(input.parse::<LitStr>()?).is_some(),
                "api_version" => api_version.replace(input.parse::<LitStr>()?).is_some(),
                "state" => {
                    return Err(syn::Error::new(
                        key.span(),
                        "state is no longer a plugin option; declare exactly one #[provider] struct",
                    ));
                }
                _ => return Err(syn::Error::new(key.span(), "expected id, version or api_version")),
            };
            if duplicate {
                return Err(syn::Error::new(key.span(), "duplicate option"));
            }
            if input.is_empty() {
                break;
            }
            input.parse::<Token![,]>()?;
        }
        Ok(Self { id, version, api_version })
    }
}

struct RequireField {
    name: Ident,
    alias: String,
    ty: Type,
    cfg: Vec<Attribute>,
}

struct PlainField {
    name: Ident,
    cfg: Vec<Attribute>,
}

struct ExportMethod {
    name: String,
    ident: Ident,
    cfg: Vec<Attribute>,
}

struct Export {
    self_ty: Type,
    trait_path: Option<syn::Path>,
    cfg: Vec<Attribute>,
    methods: Vec<ExportMethod>,
}

pub(super) fn expand(args: TokenStream, input: TokenStream) -> syn::Result<TokenStream> {
    let options: PluginOptions = syn::parse2(args)?;
    let mut module: ItemMod = syn::parse2(input).map_err(|error| {
        syn::Error::new(
            error.span(),
            "#[plugin] must be applied to an inline module",
        )
    })?;
    // cfg on the module is how a whole plugin is selected. cfg_attr is not.
    let _ = cfg(&module.attrs)?;
    let Some((_, items)) = module.content.as_mut() else {
        return Err(syn::Error::new_spanned(
            &module.ident,
            "#[plugin] needs an inline module",
        ));
    };

    let mut provider_index = None;
    let mut export_indexes = Vec::new();
    for (index, item) in items.iter().enumerate() {
        reject_removed_markers(item_attrs(item))?;
        if let Some(attr) = marker(item_attrs(item), "export")? {
            match item {
                Item::Mod(_) => {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "#[export] mod has been removed; write #[export] impl Interface for Provider, with clients in #[require] fields",
                    ));
                }
                Item::Impl(_) => export_indexes.push(index),
                _ => {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "#[export] must be an impl for the #[provider] struct",
                    ));
                }
            }
        }
        if marker(item_attrs(item), "provider")?.is_some() {
            if !matches!(item, Item::Struct(_)) {
                return Err(syn::Error::new_spanned(
                    item,
                    "#[provider] requires a unit struct or a named-field struct",
                ));
            }
            if provider_index.replace(index).is_some() {
                return Err(syn::Error::new_spanned(
                    item,
                    "plugin requires exactly one #[provider] struct; put #[cfg] on the entire plugin module for conditional variants",
                ));
            }
        }
        if let Item::Struct(item) = item
            && marker(&item.attrs, "provider")?.is_none()
        {
            for field in &item.fields {
                if let Some(attr) = marker(&field.attrs, "require")? {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "#[require] belongs on a field of the #[provider] struct",
                    ));
                }
            }
        }
    }
    let provider_index = provider_index.ok_or_else(|| {
        syn::Error::new_spanned(
            &module.ident,
            "plugin requires exactly one #[provider] struct",
        )
    })?;

    let Item::Struct(provider) = &mut items[provider_index] else {
        unreachable!()
    };
    let (provider_name, named, requires, plains) = take_provider(provider)?;
    let mut exports = Vec::new();
    for index in export_indexes {
        let Item::Impl(implementation) = &mut items[index] else {
            unreachable!()
        };
        exports.push(take_export(implementation)?);
    }

    let generated = generate(
        &options,
        &provider_name,
        named,
        &requires,
        &plains,
        &exports,
    )?;
    items.push(Item::Verbatim(generated));
    Ok(quote!(#module))
}

fn take_provider(
    item: &mut ItemStruct,
) -> syn::Result<(Ident, bool, Vec<RequireField>, Vec<PlainField>)> {
    if !take_marker(&mut item.attrs, "provider")? {
        unreachable!()
    }
    if !cfg(&item.attrs)?.is_empty() {
        return Err(syn::Error::new_spanned(
            item,
            "conditional provider variants are unsupported; put #[cfg] on the entire plugin module",
        ));
    }
    if !item.generics.params.is_empty() || item.generics.where_clause.is_some() {
        return Err(syn::Error::new_spanned(
            &item.generics,
            "provider must be a non-generic struct",
        ));
    }
    let named = match &item.fields {
        Fields::Unit => false,
        Fields::Named(_) => true,
        Fields::Unnamed(_) => {
            return Err(syn::Error::new_spanned(
                item,
                "provider must be a unit struct or a named-field struct",
            ));
        }
    };
    let mut requires = Vec::new();
    let mut plains = Vec::new();
    for field in item.fields.iter_mut() {
        reject_removed_markers(&field.attrs)?;
        if marker(&field.attrs, "export")?.is_some() || marker(&field.attrs, "provider")?.is_some()
        {
            return Err(syn::Error::new_spanned(
                field,
                "#[provider] and #[export] belong on the struct and impl, not a field",
            ));
        }
        let required = take_marker(&mut field.attrs, "require")?;
        let name = field
            .ident
            .clone()
            .ok_or_else(|| syn::Error::new_spanned(&*field, "provider fields must be named"))?;
        let conditions = cfg(&field.attrs)?;
        if required {
            requires.push(RequireField {
                alias: name.unraw().to_string(),
                name,
                ty: field.ty.clone(),
                cfg: conditions,
            });
        } else {
            plains.push(PlainField {
                name,
                cfg: conditions,
            });
        }
    }
    Ok((item.ident.clone(), named, requires, plains))
}

fn take_export(item: &mut ItemImpl) -> syn::Result<Export> {
    if !take_marker(&mut item.attrs, "export")? {
        unreachable!()
    }
    reject_removed_markers(&item.attrs)?;
    item.modifiers.require_empty()?;
    if item.unsafety.is_some()
        || !item.generics.params.is_empty()
        || item.generics.where_clause.is_some()
    {
        return Err(syn::Error::new_spanned(
            item,
            "export impl must be safe and non-generic; put #[cfg] on the impl or its methods",
        ));
    }
    let trait_path = item.trait_.as_ref().map(|(path, _)| path.clone());
    if let Some(path) = &trait_path
        && path
            .segments
            .iter()
            .any(|segment| !segment.arguments.is_empty())
    {
        return Err(syn::Error::new_spanned(
            path,
            "exported traits must be non-generic interface traits",
        ));
    }
    let impl_cfg = cfg(&item.attrs)?;
    let mut methods = Vec::new();
    for method in &item.items {
        let syn::ImplItem::Fn(method) = method else {
            if trait_path.is_none() {
                continue;
            }
            return Err(syn::Error::new_spanned(
                method,
                "export impl contains methods only; put helpers in an inherent impl",
            ));
        };
        if trait_path.is_none() && !matches!(method.vis, syn::Visibility::Public(_)) {
            continue;
        }
        reject_removed_markers(&method.attrs)?;
        check_method(&method.sig)?;
        let conditions = cfg(&method.attrs)?;
        let sig = &method.sig;
        if sig.inputs.len() != 2 {
            return Err(syn::Error::new_spanned(
                sig,
                "export methods take only self and one &[u8] payload; dependencies are #[require] fields",
            ));
        }
        let FnArg::Typed(payload) = &sig.inputs[1] else {
            unreachable!()
        };
        if !payload.attrs.is_empty() || !matches!(&*payload.pat, Pat::Ident(_)) {
            return Err(syn::Error::new_spanned(
                payload,
                "payload needs a plain parameter name without attributes",
            ));
        }
        if !is_bytes(&payload.ty) {
            return Err(syn::Error::new_spanned(
                &payload.ty,
                "this protocol profile takes &[u8]; no implicit codec is selected",
            ));
        }
        let name = sig.ident.unraw().to_string();
        methods.push(ExportMethod {
            name,
            ident: sig.ident.clone(),
            cfg: conditions,
        });
    }
    Ok(Export {
        self_ty: (*item.self_ty).clone(),
        trait_path,
        cfg: impl_cfg,
        methods,
    })
}

fn generate(
    options: &PluginOptions, provider: &Ident, named: bool, requires: &[RequireField],
    plains: &[PlainField], exports: &[Export],
) -> syn::Result<TokenStream> {
    let (plugin_id, plugin_id_toml) = identity(options.id.as_ref(), "CARGO_PKG_NAME");
    let (_, plugin_version_toml) = identity(options.version.as_ref(), "CARGO_PKG_VERSION");
    let mut parts = vec![
        quote!("id = "),
        plugin_id_toml.clone(),
        quote!("\nversion = "),
        plugin_version_toml.clone(),
        quote!("\n"),
    ];
    for field in requires {
        let conditions = &field.cfg;
        let header = format!("\n[dependencies.{}]\nid = ", quoted(&field.alias));
        let ty = &field.ty;
        parts.push(quote!(#(#conditions)* #header));
        parts.push(quote!(#(#conditions)* <#ty as ::kernel_sdk::__private::Dependency>::ID_TOML));
        parts.push(quote!(#(#conditions)* "\nversion = "));
        parts.push(
            quote!(#(#conditions)* <#ty as ::kernel_sdk::__private::Dependency>::VERSION_TOML),
        );
        parts.push(quote!(#(#conditions)* "\n"));
        parts.push(
            quote!(#(#conditions)* <#ty as ::kernel_sdk::__private::Dependency>::OPTIONAL_TOML),
        );
    }
    let mut dispatch = Vec::new();
    let mut provider_checks = Vec::new();
    let mut inherent_arms = Vec::new();
    let mut inherent_conditions = Vec::new();
    let mut missing_api_version = None;
    for export in exports {
        let impl_cfg = &export.cfg;
        let trait_path = &export.trait_path;
        let self_ty = &export.self_ty;
        // Let Rust establish type identity, including aliases and self:: paths.
        provider_checks.push(quote! {
            #(#impl_cfg)*
            const _: fn() = || {
                let _: ::core::option::Option<#provider> =
                    ::core::option::Option::<#self_ty>::None;
            };
        });
        let id_toml = if let Some(path) = trait_path {
            let id_toml = quote!(<dyn #path as ::kernel_sdk::__private::Contract>::ID_TOML);
            let version_toml =
                quote!(<dyn #path as ::kernel_sdk::__private::Contract>::VERSION_TOML);
            parts.push(quote!(#(#impl_cfg)* "\n[provides."));
            parts.push(quote!(#(#impl_cfg)* #id_toml));
            parts.push(quote!(#(#impl_cfg)* "]\nversion = "));
            parts.push(quote!(#(#impl_cfg)* #version_toml));
            parts.push(quote!(#(#impl_cfg)* "\n"));
            id_toml
        } else {
            plugin_id_toml.clone()
        };
        let mut arms = Vec::new();
        for method in &export.methods {
            let mut method_cfg = impl_cfg.clone();
            method_cfg.extend(method.cfg.iter().cloned());
            if trait_path.is_none() {
                let predicates = method_cfg
                    .iter()
                    .map(|attr| attr.parse_args::<TokenStream>())
                    .collect::<syn::Result<Vec<_>>>()?;
                inherent_conditions.push(quote!(all(#(#predicates),*)));
            }
            let suffix = format!(".commands.{}]\ndependencies = [", quoted(&method.name));
            parts.push(quote!(#(#method_cfg)* "\n[provides."));
            parts.push(quote!(#(#method_cfg)* #id_toml));
            parts.push(quote!(#(#method_cfg)* #suffix));
            for field in requires {
                let mut dep_cfg = method_cfg.clone();
                dep_cfg.extend(field.cfg.iter().cloned());
                let alias = format!("{},", quoted(&field.alias));
                parts.push(quote!(#(#dep_cfg)* #alias));
            }
            parts.push(quote!(#(#method_cfg)* "]\n"));
            let method_name = &method.name;
            let method_ident = &method.ident;
            let call = if let Some(path) = trait_path {
                quote!(<#provider as #path>::#method_ident(state, payload))
            } else {
                quote!(<#self_ty>::#method_ident(state, payload))
            };
            arms.push(quote! {
                #(#method_cfg)*
                #method_name => #call,
            });
        }
        if let Some(path) = trait_path {
            let capability = quote!(<dyn #path as ::kernel_sdk::__private::Contract>::ID);
            dispatch.push(quote! {
                #(#impl_cfg)*
                value if value == #capability => match method {
                    #(#arms)*
                    _ => ::core::result::Result::Err(::kernel_sdk::CallError::Fault(
                        "unknown provided method".into(),
                    )),
                },
            });
        } else {
            inherent_arms.extend(arms);
        }
    }

    if !inherent_conditions.is_empty() {
        let active = quote!(#[cfg(any(#(#inherent_conditions),*))]);
        if let Some(api_version) = &options.api_version {
            let version_toml = quoted(&api_version.value());
            parts.push(quote!(#active "\n[provides."));
            parts.push(quote!(#active #plugin_id_toml));
            parts.push(quote!(#active "]\nversion = "));
            parts.push(quote!(#active #version_toml));
            parts.push(quote!(#active "\n"));
        } else {
            // The compiler, not the procedural macro, evaluates guest cfg.
            missing_api_version = Some(quote_spanned! {provider.span()=>
                #active
                compile_error!("api_version is required when exporting inherent methods");
            });
        }
        dispatch.push(quote! {
            #active
            value if value == #plugin_id => match method {
                #(#inherent_arms)*
                _ => ::core::result::Result::Err(::kernel_sdk::CallError::Fault(
                    "unknown provided method".into(),
                )),
            },
        });
    }

    let constructed = if named {
        let mut inits = Vec::new();
        for field in requires {
            let conditions = &field.cfg;
            let name = &field.name;
            let ty = &field.ty;
            let alias = &field.alias;
            let span = name.span();
            let init = quote_spanned! {span=>
                #name: <#ty as ::kernel_sdk::__private::Dependency>::__resolve(#alias)?
            };
            inits.push(quote!(#(#conditions)* #init));
        }
        for field in plains {
            let conditions = &field.cfg;
            let name = &field.name;
            let span = name.span();
            let init = quote_spanned! {span=>
                #name: ::core::default::Default::default()
            };
            inits.push(quote!(#(#conditions)* #init));
        }
        quote!(#provider { #(#inits),* })
    } else {
        quote!(#provider)
    };

    Ok(quote! {
        #(#provider_checks)*
        #missing_api_version
        struct __KernelPluginAdapter(::core::option::Option<#provider>);

        impl ::core::default::Default for __KernelPluginAdapter {
            fn default() -> Self {
                Self(::core::option::Option::None)
            }
        }

        impl ::kernel_sdk::Plugin for __KernelPluginAdapter {
            fn init(&mut self) -> ::core::result::Result<(), ::kernel_sdk::CallError> {
                self.0 = ::core::option::Option::Some(#constructed);
                ::core::result::Result::Ok(())
            }

            fn call(
                &mut self, capability: &str, method: &str, payload: &[u8],
            ) -> ::core::result::Result<::std::vec::Vec<u8>, ::kernel_sdk::CallError> {
                let state = self.0.as_mut().ok_or(::kernel_sdk::CallError::Revoked)?;
                match capability {
                    #(#dispatch)*
                    _ => ::core::result::Result::Err(::kernel_sdk::CallError::Fault(
                        "unknown provided capability".into(),
                    )),
                }
            }
        }

        const __KERNEL_MANIFEST_PARTS: &[&str] = &[#(#parts),*];
        #[used]
        #[cfg_attr(target_arch = "wasm32", unsafe(link_section = "kernel.plugin.manifest.v1"))]
        static __KERNEL_MANIFEST: [u8; ::kernel_sdk::__private::concat_len(__KERNEL_MANIFEST_PARTS)] =
            ::kernel_sdk::__private::concat(__KERNEL_MANIFEST_PARTS);
        ::kernel_sdk::register_plugin!(__KernelPluginAdapter);
    })
}

fn identity(explicit: Option<&LitStr>, env_key: &str) -> (TokenStream, TokenStream) {
    if let Some(value) = explicit {
        let rendered = quoted(&value.value());
        (quote!(#value), quote!(#rendered))
    } else {
        // Cargo package names and semver cannot contain quotes or control
        // characters. Explicit overrides use the existing TOML serializer.
        (
            quote!(env!(#env_key)),
            quote!(concat!("\"", env!(#env_key), "\"")),
        )
    }
}

fn item_attrs(item: &Item) -> &[Attribute] {
    match item {
        Item::Const(item) => &item.attrs,
        Item::Enum(item) => &item.attrs,
        Item::ExternCrate(item) => &item.attrs,
        Item::Fn(item) => &item.attrs,
        Item::ForeignMod(item) => &item.attrs,
        Item::Impl(item) => &item.attrs,
        Item::Macro(item) => &item.attrs,
        Item::Mod(item) => &item.attrs,
        Item::Static(item) => &item.attrs,
        Item::Struct(item) => &item.attrs,
        Item::Trait(item) => &item.attrs,
        Item::TraitAlias(item) => &item.attrs,
        Item::Type(item) => &item.attrs,
        Item::Union(item) => &item.attrs,
        Item::Use(item) => &item.attrs,
        Item::Verbatim(_) => &[],
        _ => &[],
    }
}

fn reject_removed_markers(attrs: &[Attribute]) -> syn::Result<()> {
    if let Some(attr) = marker(attrs, "provide")? {
        return Err(syn::Error::new_spanned(
            attr,
            "#[provide] aliases have been removed; export the trait with #[export] impl Interface for Provider and declare clients as #[require] fields",
        ));
    }
    Ok(())
}

fn marker<'a>(attrs: &'a [Attribute], name: &str) -> syn::Result<Option<&'a Attribute>> {
    let mut found = None;
    for attr in attrs {
        if !attr.path().is_ident(name) {
            continue;
        }
        if !matches!(attr.meta, syn::Meta::Path(_)) {
            return Err(syn::Error::new_spanned(
                attr,
                "contract markers do not take arguments",
            ));
        }
        if found.replace(attr).is_some() {
            return Err(syn::Error::new_spanned(attr, "duplicate contract marker"));
        }
    }
    Ok(found)
}

fn take_marker(attrs: &mut Vec<Attribute>, name: &str) -> syn::Result<bool> {
    let found = marker(attrs, name)?.is_some();
    if found {
        attrs.retain(|attr| !attr.path().is_ident(name));
    }
    Ok(found)
}
