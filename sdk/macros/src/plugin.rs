use proc_macro2::TokenStream;
use quote::quote;
use syn::{Attribute, FnArg, Ident, ImplItem, Item, ItemMod, Pat, Type, Visibility};

use crate::{Options, cfg, check_method, is_bytes, quoted};

struct Requirement {
    name: Ident,
    alias: String,
    cfg: Vec<Attribute>,
}

struct Group {
    name: Ident,
    cfg: Vec<Attribute>,
    manifest: Vec<TokenStream>,
}

pub(super) fn expand(args: TokenStream, input: TokenStream) -> syn::Result<TokenStream> {
    let options: Options = syn::parse2(args)?;
    let state = options.state.ok_or_else(|| {
        syn::Error::new_spanned(&options.id, "plugin requires state = YourStateType")
    })?;
    let mut module: ItemMod = syn::parse2(input)?;
    let (_, items) = module
        .content
        .as_mut()
        .ok_or_else(|| syn::Error::new_spanned(&module.ident, "plugin needs an inline module"))?;
    let mut groups = Vec::new();
    for item in items.iter_mut() {
        if let Item::Mod(group) = item
            && take_marker(&mut group.attrs, "export")?
        {
            groups.push(expand_group(group)?);
        }
    }
    let mut parts = vec![
        quote!("id = "),
        literal(quoted(&options.id.value())),
        quote!("\nversion = "),
        literal(quoted(&options.version.value())),
        quote!("\n"),
    ];
    let mut dispatch = Vec::new();
    for group in groups {
        let name = &group.name;
        let conditions = &group.cfg;
        for fragment in group.manifest {
            parts.push(quote!(#(#conditions)* #fragment));
        }
        dispatch.push(quote! {
            #(#conditions)*
            value if value == #name::__INTERFACE_ID => #name::__dispatch(self, method, payload),
        });
    }
    let generated = quote! {
        impl ::kernel_sdk::Plugin for #state {
            fn call(&mut self, capability: &str, method: &str, payload: &[u8])
                -> ::core::result::Result<::std::vec::Vec<u8>, ::kernel_sdk::CallError>
            {
                match capability {
                    #(#dispatch)*
                    _ => Err(::kernel_sdk::CallError::Fault("unknown provided capability".into())),
                }
            }
        }
        const __KERNEL_MANIFEST_PARTS: &[&str] = &[#(#parts),*];
        #[used]
        #[cfg_attr(target_arch = "wasm32", unsafe(link_section = "kernel.plugin.manifest.v1"))]
        static __KERNEL_MANIFEST: [u8; ::kernel_sdk::__private::concat_len(__KERNEL_MANIFEST_PARTS)] =
            ::kernel_sdk::__private::concat(__KERNEL_MANIFEST_PARTS);
        ::kernel_sdk::register_plugin!(#state);
    };
    items.push(Item::Verbatim(generated));
    Ok(quote!(#module))
}

fn expand_group(module: &mut ItemMod) -> syn::Result<Group> {
    let name = module.ident.clone();
    let group_cfg = cfg(&module.attrs)?;
    let (_, items) = module
        .content
        .as_mut()
        .ok_or_else(|| syn::Error::new_spanned(&name, "export needs an inline module"))?;
    let mut provided = None;
    let mut requirements = Vec::new();
    let mut implementation = None;
    for (index, item) in items.iter_mut().enumerate() {
        match item {
            Item::Type(alias) => {
                let is_provide = take_marker(&mut alias.attrs, "provide")?;
                let is_require = take_marker(&mut alias.attrs, "require")?;
                if !is_provide && !is_require {
                    continue;
                }
                if is_provide && is_require
                    || !alias.generics.params.is_empty()
                    || alias.generics.where_clause.is_some()
                {
                    return Err(syn::Error::new_spanned(
                        alias,
                        "contract alias must have exactly one marker and no generics",
                    ));
                }
                // The enclosing generated descriptor needs this alias; it is not
                // exported from the author's plugin or added to the SDK API.
                alias.vis = syn::parse_quote!(pub(super));
                if is_provide {
                    if provided.replace(alias.ident.clone()).is_some() {
                        return Err(syn::Error::new_spanned(
                            alias,
                            "export group provides exactly one interface",
                        ));
                    }
                    if !cfg(&alias.attrs)?.is_empty() {
                        return Err(syn::Error::new_spanned(
                            alias,
                            "put the provided interface condition on the entire export module",
                        ));
                    }
                } else {
                    requirements.push(Requirement {
                        name: alias.ident.clone(),
                        alias: format!("{}::{}", name, alias.ident),
                        cfg: cfg(&alias.attrs)?,
                    });
                }
            }
            Item::Impl(value) => {
                let duplicate = implementation.replace(index).is_some();
                if duplicate
                    || value.trait_.is_some()
                    || !value.generics.params.is_empty()
                    || value.generics.where_clause.is_some()
                    || value.unsafety.is_some()
                    || !cfg(&value.attrs)?.is_empty()
                {
                    return Err(syn::Error::new_spanned(
                        value,
                        "export group needs one non-generic inherent impl; put cfg on the module or methods",
                    ));
                }
            }
            _ => {}
        }
    }
    let api = provided.ok_or_else(|| {
        syn::Error::new_spanned(
            &name,
            "export group requires #[provide] type Api = InterfaceClient",
        )
    })?;
    let index = implementation
        .ok_or_else(|| syn::Error::new_spanned(&name, "export group requires its state impl"))?;
    let Item::Impl(implementation) = &mut items[index] else {
        unreachable!()
    };
    let state = implementation.self_ty.clone();
    let mut signatures = Vec::new();
    let mut dispatch = Vec::new();
    let mut method_names = Vec::new();
    let mut manifest = Vec::new();
    for dependency in &requirements {
        let alias = &dependency.alias;
        let ty = &dependency.name;
        let conditions = &dependency.cfg;
        for fragment in [
            literal(format!("\n[dependencies.{}]\nid = ", quoted(alias))),
            quote!(<#name::#ty as ::kernel_sdk::__private::ContractClient>::ID_TOML),
            quote!("\nversion = "),
            quote!(<#name::#ty as ::kernel_sdk::__private::ContractClient>::VERSION_TOML),
            quote!("\n"),
        ] {
            manifest.push(quote!(#(#conditions)* #fragment));
        }
    }
    manifest.extend([
        quote!("\n[provides."),
        quote!(<#name::#api as ::kernel_sdk::__private::ContractClient>::ID_TOML),
        quote!("]\nversion = "),
        quote!(<#name::#api as ::kernel_sdk::__private::ContractClient>::VERSION_TOML),
        quote!("\n"),
    ]);
    for method in &mut implementation.items {
        let ImplItem::Fn(method) = method else {
            return Err(syn::Error::new_spanned(
                method,
                "export impl contains methods only; put helpers outside the export impl",
            ));
        };
        check_method(&method.sig)?;
        let conditions = cfg(&method.attrs)?;
        let sig = &method.sig;
        let method_name = sig.ident.to_string();
        let method_ident = &sig.ident;
        let mut arguments = Vec::new();
        let mut has_payload = false;
        for argument in sig.inputs.iter().skip(1) {
            let FnArg::Typed(argument) = argument else {
                unreachable!()
            };
            if !argument.attrs.is_empty() || !matches!(&*argument.pat, Pat::Ident(_)) {
                return Err(syn::Error::new_spanned(
                    argument,
                    "export parameters need plain names without attributes",
                ));
            }
            if is_bytes(&argument.ty) {
                if has_payload {
                    return Err(syn::Error::new_spanned(argument, "one &[u8] business payload is allowed"));
                }
                has_payload = true;
                arguments.push(quote!(payload));
            } else if let Some(dependency) = requirements.iter().find(|dependency| matches!(&*argument.ty, Type::Path(path) if path.qself.is_none() && path.path.is_ident(&dependency.name))) {
                let ty = &dependency.name;
                let alias = &dependency.alias;
                arguments.push(quote!(<#ty as ::kernel_sdk::__private::ContractClient>::__resolve(#alias)?));
            } else {
                return Err(syn::Error::new_spanned(argument, "dependency parameters must use a #[require] type alias; business input in this profile is &[u8]"));
            }
        }
        if !has_payload {
            return Err(syn::Error::new_spanned(
                sig,
                "export method requires a &[u8] business payload",
            ));
        }
        let mut declaration = sig.clone();
        for parameter in &mut declaration.inputs {
            if let FnArg::Typed(parameter) = parameter
                && let Pat::Ident(binding) = &mut *parameter.pat
            {
                binding.mutability = None;
                binding.by_ref = None;
            }
        }
        signatures.push(quote!(#(#conditions)* #declaration;));
        method_names.push(quote!(#(#conditions)* #method_name));
        dispatch.push(quote! {
            #(#conditions)*
            #method_name => <#state as __KernelCommands>::#method_ident(state, #(#arguments),*),
        });
        let mut fragments = vec![
            quote!("\n[provides."),
            quote!(<#name::#api as ::kernel_sdk::__private::ContractClient>::ID_TOML),
            literal(format!(
                ".commands.{}]\ndependencies = [",
                quoted(&method_name)
            )),
        ];
        for dependency in &requirements {
            let conditions = &dependency.cfg;
            let alias = literal(format!("{},", quoted(&dependency.alias)));
            fragments.push(quote!(#(#conditions)* #alias));
        }
        fragments.push(quote!("]\n"));
        for fragment in fragments {
            manifest.push(quote!(#(#conditions)* #fragment));
        }
        method.vis = Visibility::Inherited;
    }
    // Private traits give method groups their own namespace while self stays the
    // real state type. No method-body rewriting, facade state or cross-module hooks.
    implementation.trait_ = Some((syn::parse_quote!(__KernelCommands), Default::default()));
    items.push(Item::Verbatim(quote! {
        trait __KernelCommands { #(#signatures)* }
        const _: () = ::kernel_sdk::__private::assert_methods(
            <#api as ::kernel_sdk::__private::ContractClient>::METHODS, &[#(#method_names),*]);
        pub(super) const __INTERFACE_ID: &str = <#api as ::kernel_sdk::__private::ContractClient>::ID;
        pub(super) fn __dispatch(state: &mut #state, method: &str, payload: &[u8])
            -> ::core::result::Result<::std::vec::Vec<u8>, ::kernel_sdk::CallError>
        {
            match method {
                #(#dispatch)*
                _ => Err(::kernel_sdk::CallError::Fault("unknown provided method".into())),
            }
        }
    }));
    Ok(Group {
        name,
        cfg: group_cfg,
        manifest,
    })
}

fn take_marker(attrs: &mut Vec<Attribute>, marker: &str) -> syn::Result<bool> {
    let matches: Vec<_> = attrs
        .iter()
        .filter(|attr| attr.path().is_ident(marker))
        .collect();
    for attr in &matches {
        if !matches!(attr.meta, syn::Meta::Path(_)) {
            return Err(syn::Error::new_spanned(
                attr,
                "contract markers do not take arguments",
            ));
        }
    }
    if matches.len() > 1 {
        return Err(syn::Error::new_spanned(
            matches[1],
            "duplicate contract marker",
        ));
    }
    let found = !matches.is_empty();
    attrs.retain(|attr| !attr.path().is_ident(marker));
    Ok(found)
}

fn literal(value: String) -> TokenStream {
    quote!(#value)
}
