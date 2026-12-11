use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::{
    FnArg, GenericArgument, Ident, ItemTrait, Pat, PathArguments, ReturnType, Token, TraitItem,
    TraitItemFn, Type, parse::Parse, parse_macro_input,
};

struct ServiceArgs {
    config: Option<Type>,
}

impl Parse for ServiceArgs {
    fn parse(input: syn::parse::ParseStream<'_>) -> syn::Result<Self> {
        if input.is_empty() {
            return Ok(Self { config: None });
        }

        let ident: Ident = input.parse()?;

        if ident != "config" {
            return Err(syn::Error::new_spanned(
                ident,
                "expected `config = Type` in #[canopy_plugin::service(...)]",
            ));
        }

        input.parse::<Token![=]>()?;

        let config: Type = input.parse()?;

        if !input.is_empty() {
            input.parse::<Token![,]>()?;
        }

        if !input.is_empty() {
            return Err(input.error("unexpected token in #[canopy_plugin::service(...)]"));
        }

        Ok(Self {
            config: Some(config),
        })
    }
}

enum MethodReturnKind {
    Infallible(Box<Type>),
    SingleArgResult { ok: Box<Type>, full: Box<Type> },
    TypedResult { ok: Box<Type>, err: Box<Type> },
}

struct ParsedArg {
    ident: Ident,
    ty: Box<Type>,
}

struct ParsedMethod {
    ident: Ident,
    rpc_name: String,
    args: Vec<ParsedArg>,
    return_kind: MethodReturnKind,
}

pub fn expand(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attr as ServiceArgs);
    let trait_item = parse_macro_input!(item as ItemTrait);

    match expand_inner(&args, &trait_item) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

fn expand_inner(args: &ServiceArgs, trait_item: &ItemTrait) -> syn::Result<TokenStream2> {
    let vis = &trait_item.vis;
    let trait_ident = &trait_item.ident;
    let client_ident = format_ident!("{trait_ident}Client");

    let config_ty = match &args.config {
        Some(ty) => quote! { #ty },
        None => quote! { ::canopy_plugin::__private::serde_json::Value },
    };

    let mut methods = Vec::new();

    for item in &trait_item.items {
        let TraitItem::Fn(method) = item else {
            return Err(syn::Error::new_spanned(
                item,
                "#[canopy_plugin::service] traits may only contain async fn methods",
            ));
        };

        methods.push(parse_method(method)?);
    }

    let args_structs: Vec<_> = methods
        .iter()
        .filter(|method| !method.args.is_empty())
        .map(|method| {
            let struct_ident = args_struct_ident(trait_ident, &method.ident);

            let fields: Vec<_> = method
                .args
                .iter()
                .map(|arg| {
                    let ident = &arg.ident;
                    let ty = &arg.ty;

                    quote! { #ident: #ty }
                })
                .collect();

            quote! {
                #[doc(hidden)]
                #[allow(non_camel_case_types, dead_code)]
                #[derive(
                    ::canopy_plugin::__private::serde::Serialize,
                    ::canopy_plugin::__private::serde::Deserialize,
                )]
                #[serde(crate = "::canopy_plugin::__private::serde")]
                struct #struct_ident {
                    #(#fields,)*
                }
            }
        })
        .collect();

    let server_methods: Vec<_> = methods
        .iter()
        .map(|method| {
            let ident = &method.ident;

            let ret_ty = match &method.return_kind {
                MethodReturnKind::Infallible(ok) => quote! { #ok },
                MethodReturnKind::SingleArgResult { full, .. } => quote! { #full },
                MethodReturnKind::TypedResult { ok, err } => {
                    quote! { ::std::result::Result<#ok, <#err as ::canopy_plugin::RpcErrorType>::ServerError> }
                }
            };

            let params: Vec<_> = method
                .args
                .iter()
                .map(|arg| {
                    let ident = &arg.ident;
                    let ty = &arg.ty;

                    quote! { , #ident: #ty }
                })
                .collect();

            quote! {
                async fn #ident(ctx: &mut ::canopy_plugin::RpcContext<#config_ty> #(#params)*) -> #ret_ty;
            }
        })
        .collect();

    let dispatch_arms: Vec<_> = methods
        .iter()
        .map(|method| {
            let ident = &method.ident;
            let rpc_name = &method.rpc_name;

            let invoke = if method.args.is_empty() {
                quote! {
                    let output = <Self as #trait_ident>::#ident(&mut ctx).await;
                }
            } else {
                let struct_ident = args_struct_ident(trait_ident, ident);
                let arg_idents: Vec<_> = method.args.iter().map(|arg| &arg.ident).collect();

                quote! {
                    let #struct_ident { #(#arg_idents),* } = ::canopy_plugin::__private::decode_args(&args)?;
                    let output = <Self as #trait_ident>::#ident(&mut ctx, #(#arg_idents),*).await;
                }
            };

            let unwrap_output = match &method.return_kind {
                MethodReturnKind::Infallible(_) => quote! { let response = output; },
                MethodReturnKind::SingleArgResult { .. } | MethodReturnKind::TypedResult { .. } => {
                    quote! {
                        let response = output
                            .map_err(::canopy_plugin::IntoPluginError::into_plugin_error)?;
                    }
                }
            };

            quote! {
                #rpc_name => {
                    #invoke
                    #unwrap_output
                    ::canopy_plugin::__private::encode_response(response, ctx.into_events())
                }
            }
        })
        .collect();

    let client_methods: Vec<_> = methods
        .iter()
        .map(|method| {
            let ident = &method.ident;
            let rpc_name = &method.rpc_name;

            let params: Vec<_> = method
                .args
                .iter()
                .map(|arg| {
                    let ident = &arg.ident;
                    let ty = &arg.ty;

                    quote! { , #ident: #ty }
                })
                .collect();

            let request_expr = if method.args.is_empty() {
                quote! { ::canopy_plugin::__private::EmptyArgs {} }
            } else {
                let struct_ident = args_struct_ident(trait_ident, ident);
                let arg_idents: Vec<_> = method.args.iter().map(|arg| &arg.ident).collect();

                quote! { #struct_ident { #(#arg_idents),* } }
            };

            match &method.return_kind {
                MethodReturnKind::Infallible(ok) | MethodReturnKind::SingleArgResult { ok, .. } => {
                    quote! {
                        pub async fn #ident(&self #(#params)*) -> ::std::result::Result<#ok, ::canopy_plugin::RpcError> {
                            self.0.send_request(#rpc_name, #request_expr).await
                        }
                    }
                }
                MethodReturnKind::TypedResult { ok, err } => quote! {
                    pub async fn #ident(&self #(#params)*) -> ::std::result::Result<#ok, <#err as ::canopy_plugin::RpcErrorType>::ClientError> {
                        <#err as ::canopy_plugin::RpcClientCall>::call_rpc(&self.0, #rpc_name, #request_expr).await
                    }
                },
            }
        })
        .collect();

    Ok(quote! {
        #(#args_structs)*

        #[cfg(feature = "server")]
        #[allow(async_fn_in_trait)]
        #vis trait #trait_ident {
            #(#server_methods)*

            async fn dispatch(
                request_context: ::canopy_plugin::RequestContext,
                name: ::std::string::String,
                args: ::std::string::String,
            ) -> ::std::result::Result<::canopy_plugin::InvokeResponse, ::canopy_plugin::PluginError> {
                let mut ctx = <::canopy_plugin::RpcContext<#config_ty> as ::std::convert::TryFrom<_>>::try_from(request_context)?;

                match name.as_str() {
                    #(#dispatch_arms)*
                    _ => ::std::result::Result::Err(::canopy_plugin::__private::unknown_function_error(name)),
                }
            }
        }

        #[cfg(feature = "web")]
        #[derive(::std::clone::Clone)]
        #vis struct #client_ident(::canopy_plugin::PluginRpcClient);

        #[cfg(feature = "web")]
        impl #client_ident {
            pub fn new(client: ::canopy_plugin::PluginRpcClient) -> Self {
                Self(client)
            }

            #(#client_methods)*
        }

        #[cfg(feature = "web")]
        impl ::std::convert::From<::canopy_plugin::PluginRpcClient> for #client_ident {
            fn from(client: ::canopy_plugin::PluginRpcClient) -> Self {
                Self(client)
            }
        }
    })
}

fn args_struct_ident(trait_ident: &Ident, method_ident: &Ident) -> Ident {
    format_ident!("__canopy_args_{trait_ident}_{method_ident}")
}

fn parse_method(method: &TraitItemFn) -> syn::Result<ParsedMethod> {
    if method.sig.asyncness.is_none() {
        return Err(syn::Error::new_spanned(
            &method.sig,
            "service methods must be async fn",
        ));
    }

    let mut args = Vec::new();

    for input in &method.sig.inputs {
        let FnArg::Typed(pat_type) = input else {
            return Err(syn::Error::new_spanned(
                input,
                "service methods must not take self",
            ));
        };

        let Pat::Ident(pat_ident) = pat_type.pat.as_ref() else {
            return Err(syn::Error::new_spanned(
                &pat_type.pat,
                "service method parameters must be simple identifiers",
            ));
        };

        args.push(ParsedArg {
            ident: pat_ident.ident.clone(),
            ty: pat_type.ty.clone(),
        });
    }

    let return_kind = match &method.sig.output {
        ReturnType::Default => MethodReturnKind::Infallible(Box::new(syn::parse_quote!(()))),
        ReturnType::Type(_, ret_ty) => classify_return_type(ret_ty),
    };

    Ok(ParsedMethod {
        rpc_name: method.sig.ident.to_string(),
        ident: method.sig.ident.clone(),
        args,
        return_kind,
    })
}

fn classify_return_type(ret_ty: &Type) -> MethodReturnKind {
    let Type::Path(type_path) = ret_ty else {
        return MethodReturnKind::Infallible(Box::new(ret_ty.clone()));
    };

    let Some(last) = type_path.path.segments.last() else {
        return MethodReturnKind::Infallible(Box::new(ret_ty.clone()));
    };

    let PathArguments::AngleBracketed(args) = &last.arguments else {
        return MethodReturnKind::Infallible(Box::new(ret_ty.clone()));
    };

    let type_args: Vec<&Type> = args
        .args
        .iter()
        .filter_map(|arg| match arg {
            GenericArgument::Type(ty) => Some(ty),
            _ => None,
        })
        .collect();

    match (last.ident.to_string().as_str(), type_args.as_slice()) {
        ("Result", [ok]) => MethodReturnKind::SingleArgResult {
            ok: Box::new((*ok).clone()),
            full: Box::new(ret_ty.clone()),
        },
        ("Result" | "RpcResult", [ok, err]) => MethodReturnKind::TypedResult {
            ok: Box::new((*ok).clone()),
            err: Box::new((*err).clone()),
        },
        _ => MethodReturnKind::Infallible(Box::new(ret_ty.clone())),
    }
}
