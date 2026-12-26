use std::{env, fs, path::PathBuf};

use progenitor::{GenerationSettings, Generator, HooksMode, TypePatch};
use quote::quote;
use serde_json::Value;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=../openapi.json");

    let mut document: Value = serde_json::from_str(include_str!("../openapi.json"))?;

    assert_eq!(document["openapi"], "3.1.0");

    document["openapi"] = "3.0.3".into();

    let spec = serde_json::from_value(document)?;
    let mut settings = GenerationSettings::default();

    settings
        .with_inner_type(quote! { crate::AuthHook })
        .with_hooks(HooksMode::Expected)
        .with_patch(
            "PluginInstance",
            TypePatch::default().with_derive("PartialEq"),
        );

    let generator = Generator::build(&settings, &spec)?;
    let mut code: syn::File = syn::parse2(generator.generate_sdk().into_stream())?;
    let api_trait_items = generate_canopy_api_trait(&code)?;

    code.items.extend(api_trait_items);

    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("client.rs");

    fs::write(output, prettyplease::unparse(&code))?;

    Ok(())
}

fn generate_canopy_api_trait(file: &syn::File) -> Result<Vec<syn::Item>, syn::Error> {
    let mut trait_methods = Vec::new();
    let mut impl_methods = Vec::new();

    for item in &file.items {
        let syn::Item::Impl(item_impl) = item else {
            continue;
        };

        if item_impl.trait_.is_some() || !is_client_type(&item_impl.self_ty) {
            continue;
        }

        for impl_item in &item_impl.items {
            let syn::ImplItem::Fn(method) = impl_item else {
                continue;
            };

            if !matches!(method.vis, syn::Visibility::Public(_)) || method.sig.asyncness.is_none() {
                continue;
            }

            let docs: Vec<_> = method
                .attrs
                .iter()
                .filter(|attr| attr.path().is_ident("doc"))
                .cloned()
                .collect();

            let generic_body_params: std::collections::HashSet<String> = method
                .sig
                .generics
                .type_params()
                .map(|param| param.ident.to_string())
                .collect();

            let mut sig = method.sig.clone();
            sig.generics = syn::Generics::default();

            let mut call_args = Vec::new();

            for input in &mut sig.inputs {
                match input {
                    syn::FnArg::Receiver(_) => {
                        *input = syn::parse_quote!(&self);
                    }
                    syn::FnArg::Typed(pat_type) => {
                        let syn::Pat::Ident(pat_ident) = pat_type.pat.as_ref() else {
                            return Err(syn::Error::new_spanned(
                                &pat_type.pat,
                                "expected identifier parameter in generated Client method",
                            ));
                        };

                        let ident = &pat_ident.ident;

                        if is_generic_param(&pat_type.ty, &generic_body_params) {
                            *pat_type.ty = syn::parse_quote!(::std::vec::Vec<u8>);
                            call_args.push(quote! { #ident.clone() });
                        } else if is_option_str_ref(&pat_type.ty) {
                            *pat_type.ty =
                                syn::parse_quote!(::std::option::Option<::std::string::String>);
                            call_args.push(quote! { #ident.as_deref() });
                        } else if let Some(inner) = option_ref_inner(&pat_type.ty) {
                            let mut owned = inner.clone();
                            strip_lifetimes(&mut owned);
                            *pat_type.ty = syn::parse_quote!(::std::option::Option<#owned>);
                            call_args.push(quote! { #ident.as_ref() });
                        } else {
                            strip_lifetimes(&mut pat_type.ty);
                            call_args.push(quote! { #ident });
                        }
                    }
                }
            }

            let method_name = &sig.ident;

            trait_methods.push(quote! {
                #(#docs)*
                #sig;
            });

            impl_methods.push(quote! {
                #sig {
                    self.execute_with_auth_retry(|| Client::#method_name(self, #(#call_args),*))
                        .await
                }
            });
        }
    }

    let generated: syn::File = syn::parse2(quote! {
        /// Async trait covering every OpenAPI operation implemented by [`Client`].
        #[cfg_attr(any(test, feature = "mock"), mockall::automock)]
        #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
        #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
        pub trait CanopyApi: Send + Sync + 'static {
            #(#trait_methods)*
        }

        #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
        #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
        impl CanopyApi for Client {
            #(#impl_methods)*
        }
    })?;

    Ok(generated.items)
}

fn is_generic_param(ty: &syn::Type, params: &std::collections::HashSet<String>) -> bool {
    let syn::Type::Path(type_path) = ty else {
        return false;
    };

    type_path
        .path
        .get_ident()
        .is_some_and(|ident| params.contains(&ident.to_string()))
}

fn is_client_type(ty: &syn::Type) -> bool {
    let syn::Type::Path(type_path) = ty else {
        return false;
    };

    type_path
        .path
        .segments
        .last()
        .is_some_and(|segment| segment.ident == "Client")
}

fn is_option_str_ref(ty: &syn::Type) -> bool {
    option_ref_inner(ty).is_some_and(
        |inner| matches!(inner, syn::Type::Path(inner_path) if inner_path.path.is_ident("str")),
    )
}

fn option_ref_inner(ty: &syn::Type) -> Option<&syn::Type> {
    let syn::Type::Path(type_path) = ty else {
        return None;
    };

    let segment = type_path.path.segments.last()?;

    if segment.ident != "Option" {
        return None;
    }

    let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
        return None;
    };

    let syn::GenericArgument::Type(syn::Type::Reference(reference)) = args.args.first()? else {
        return None;
    };

    Some(reference.elem.as_ref())
}

fn strip_lifetimes(ty: &mut syn::Type) {
    match ty {
        syn::Type::Reference(reference) => {
            reference.lifetime = None;
            strip_lifetimes(&mut reference.elem);
        }
        syn::Type::Path(type_path) => {
            for segment in &mut type_path.path.segments {
                if let syn::PathArguments::AngleBracketed(args) = &mut segment.arguments {
                    for arg in &mut args.args {
                        if let syn::GenericArgument::Type(inner) = arg {
                            strip_lifetimes(inner);
                        }
                    }
                }
            }
        }
        syn::Type::Slice(slice) => strip_lifetimes(&mut slice.elem),
        syn::Type::Tuple(tuple) => {
            for elem in &mut tuple.elems {
                strip_lifetimes(elem);
            }
        }
        _ => {}
    }
}
