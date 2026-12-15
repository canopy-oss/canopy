use darling::{FromAttributes, FromMeta, ast::NestedMeta};
use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote, quote_spanned};
use syn::{
    Expr, FnArg, GenericArgument, Ident, ItemTrait, Pat, PathArguments, ReturnType, TraitItem,
    TraitItemFn, Type, parse2, spanned::Spanned,
};

use crate::parameter::parse_canopy_parameter_attrs;

struct ServiceConfigType(Type);

impl FromMeta for ServiceConfigType {
    fn from_expr(expr: &Expr) -> darling::Result<Self> {
        if let Expr::Path(expr_path) = expr {
            let ty = Type::Path(syn::TypePath {
                qself: expr_path.qself.clone(),
                path: expr_path.path.clone(),
            });

            return Ok(Self(ty));
        }

        Err(darling::Error::unexpected_expr_type(expr))
    }

    fn from_string(value: &str) -> darling::Result<Self> {
        syn::parse_str::<Type>(value)
            .map(Self)
            .map_err(|_| darling::Error::unknown_value(value))
    }
}

#[derive(Default, FromMeta)]
struct ServiceArgs {
    #[darling(default)]
    config: Option<ServiceConfigType>,
    #[darling(default)]
    description: Option<String>,
}

#[derive(Default, FromAttributes)]
#[darling(attributes(canopy_function))]
struct CanopyFunctionAttrs {
    #[darling(default)]
    description: Option<String>,
}

enum MethodReturnKind {
    Infallible(Box<Type>),
    SingleArgResult { ok: Box<Type>, full: Box<Type> },
    TypedResult { ok: Box<Type>, err: Box<Type> },
}

struct ParsedArg {
    ident: Ident,
    ty: Box<Type>,
    description: Option<String>,
}

struct ParsedMethod {
    ident: Ident,
    rpc_name: String,
    args: Vec<ParsedArg>,
    return_kind: MethodReturnKind,
    attrs: CanopyFunctionAttrs,
}

pub fn expand(attr: TokenStream, item: TokenStream) -> TokenStream {
    match expand_tokens(attr.into(), item.into()) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

pub(crate) fn expand_tokens(attr: TokenStream2, item: TokenStream2) -> syn::Result<TokenStream2> {
    let args = if attr.is_empty() {
        ServiceArgs::default()
    } else {
        let nested = NestedMeta::parse_meta_list(attr).map_err(syn::Error::from)?;

        ServiceArgs::from_list(&nested).map_err(syn::Error::from)?
    };

    let trait_item: ItemTrait = parse2(item)?;

    expand_inner(&args, &trait_item)
}

fn expand_inner(args: &ServiceArgs, trait_item: &ItemTrait) -> syn::Result<TokenStream2> {
    if !trait_item.generics.params.is_empty() || trait_item.generics.where_clause.is_some() {
        return Err(syn::Error::new_spanned(
            &trait_item.generics,
            "#[canopy_plugin::service] traits may not declare generics",
        ));
    }

    let vis = &trait_item.vis;
    let trait_ident = &trait_item.ident;
    let trait_attrs = &trait_item.attrs;
    let client_ident = format_ident!("{trait_ident}Client");

    let config_ty = match &args.config {
        Some(ServiceConfigType(ty)) => quote! { #ty },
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

    let param_assertions: Vec<_> = methods
        .iter()
        .flat_map(|method| method.args.iter())
        .map(|arg| {
            let ty = &arg.ty;
            let span = ty.span();

            quote_spanned! { span =>
                assert_canopy_parameter::<#ty>();
            }
        })
        .collect();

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

    let method_descriptors: Vec<_> = methods
        .iter()
        .map(|method| {
            let rpc_name = &method.rpc_name;

            let desc_expr = match &method.attrs.description {
                Some(desc) => {
                    quote! { ::std::option::Option::Some(::std::string::String::from(#desc)) }
                }
                None => quote! { ::std::option::Option::None },
            };

            let property_steps: Vec<_> = method
                .args
                .iter()
                .map(|arg| {
                    let raw_name = arg.ident.to_string();
                    let wire_name = raw_name.strip_prefix("r#").unwrap_or(&raw_name);
                    let ty = &arg.ty;
                    let span = ty.span();

                    let schema_expr = match &arg.description {
                        Some(desc) => quote_spanned! { span =>
                            <#ty as ::canopy_plugin::CanopyParameter>::schema()
                                .with_description(#desc)
                        },
                        None => quote_spanned! { span =>
                            <#ty as ::canopy_plugin::CanopyParameter>::schema()
                        },
                    };

                    quote_spanned! { span =>
                        input_schema = input_schema.with_property(
                            #wire_name,
                            #schema_expr,
                            <#ty as ::canopy_plugin::CanopyParameter>::REQUIRED,
                        );
                    }
                })
                .collect();

            quote! {
                {
                    let mut input_schema = ::canopy_plugin::ParameterSchema::object();
                    #(#property_steps)*

                    ::canopy_plugin::MethodDescriptor {
                        name: ::std::string::String::from(#rpc_name),
                        description: #desc_expr,
                        input_schema,
                    }
                }
            }
        })
        .collect();

    let trait_desc_expr = match &args.description {
        Some(desc) => quote! { ::std::option::Option::Some(::std::string::String::from(#desc)) },
        None => quote! { ::std::option::Option::None },
    };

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
        const _: fn() = || {
            fn assert_canopy_parameter<T: ::canopy_plugin::CanopyParameter>() {}
            #(#param_assertions)*
        };

        #(#args_structs)*

        #[cfg(feature = "server")]
        #[allow(async_fn_in_trait)]
        #(#trait_attrs)*
        #vis trait #trait_ident {
            #(#server_methods)*

            fn manifest() -> ::canopy_plugin::PluginApiManifest {
                let mut methods = ::std::vec::Vec::new();
                #(methods.push(#method_descriptors);)*

                ::canopy_plugin::PluginApiManifest {
                    description: #trait_desc_expr,
                    methods,
                }
            }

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

    if !method.sig.generics.params.is_empty() || method.sig.generics.where_clause.is_some() {
        return Err(syn::Error::new_spanned(
            &method.sig.generics,
            "service methods may not declare generics",
        ));
    }

    let attrs = CanopyFunctionAttrs::from_attributes(&method.attrs).map_err(syn::Error::from)?;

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

        let param_attrs = parse_canopy_parameter_attrs(&pat_type.attrs)?;

        args.push(ParsedArg {
            ident: pat_ident.ident.clone(),
            ty: pat_type.ty.clone(),
            description: param_attrs.description,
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
        attrs,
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

#[cfg(test)]
mod tests {
    use quote::quote;

    use super::expand_tokens;
    use crate::format_tokens;

    #[test]
    fn expands_service_with_config_and_descriptions() {
        let expanded = expand_tokens(
            quote! { config = WorkspaceConfig, description = "Manages workspace entries" },
            quote! {
                pub trait WorkspaceApi {
                    #[canopy_function(description = "List entries")]
                    async fn list(
                        #[canopy_parameter(description = "Maximum entries")] limit: u16,
                    ) -> Result<String, WorkspaceError>;

                    #[canopy_function(description = "Delete entry")]
                    async fn delete(
                        #[canopy_parameter(description = "Entry ID")] id: String,
                    ) -> Result<bool, WorkspaceError>;
                }
            },
        )
        .unwrap();

        let rendered = format_tokens(expanded);

        assert!(rendered.contains("RpcContext<WorkspaceConfig>"));
        assert!(rendered.contains("String::from(\"Manages workspace entries\")"));
        assert!(rendered.contains("String::from(\"List entries\")"));
        assert!(rendered.contains("String::from(\"Delete entry\")"));
        assert!(rendered.contains("with_description(\"Maximum entries\")"));
        assert!(!rendered.contains("#[canopy_function"));
        assert!(!rendered.contains("#[canopy_parameter"));
    }

    #[test]
    fn rejects_unknown_canopy_function_attribute() {
        let error = expand_tokens(
            quote! {},
            quote! {
                pub trait BadApi {
                    #[canopy_function(readonly)]
                    async fn broken();
                }
            },
        )
        .unwrap_err();

        assert!(error.to_string().contains("Unknown field"));
    }

    #[test]
    fn rejects_generic_service_methods_and_preserves_trait_attrs() {
        let error = expand_tokens(
            quote! {},
            quote! {
                pub trait BadApi {
                    async fn generic<T>(value: T);
                }
            },
        )
        .unwrap_err();

        assert!(error.to_string().contains("may not declare generics"));

        let expanded = expand_tokens(
            quote! {},
            quote! {
                #[allow(dead_code)]
                pub trait QuietApi {
                    async fn ping() -> String;
                }
            },
        )
        .unwrap();

        let rendered = format_tokens(expanded);

        assert!(rendered.contains("#[allow(dead_code)]"));
    }
}
