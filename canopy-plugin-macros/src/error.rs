use darling::{FromAttributes, FromMeta, util::SpannedValue};
use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::{Expr, Fields, Ident, ItemEnum, LitStr, parse2};

struct RpcCodeIdent(Ident);

impl FromMeta for RpcCodeIdent {
    fn from_expr(expr: &Expr) -> darling::Result<Self> {
        if let Expr::Path(expr_path) = expr
            && let Some(ident) = expr_path.path.get_ident()
        {
            return Ok(Self(ident.clone()));
        }

        Err(darling::Error::unexpected_expr_type(expr))
    }
}

#[derive(Default, FromAttributes)]
#[darling(attributes(canopy_error))]
struct CanopyErrorVariantAttrs {
    #[darling(default)]
    message: Option<SpannedValue<String>>,
    #[darling(default)]
    code: Option<RpcCodeIdent>,
}

pub fn expand(attr: TokenStream, item: TokenStream) -> TokenStream {
    match expand_tokens(attr.into(), item.into()) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

pub(crate) fn expand_tokens(attr: TokenStream2, item: TokenStream2) -> syn::Result<TokenStream2> {
    if !attr.is_empty() {
        return Err(syn::Error::new_spanned(
            attr,
            "#[canopy_plugin::error] does not accept arguments",
        ));
    }

    let mut item_enum: ItemEnum = parse2(item)?;

    expand_inner(&mut item_enum)
}

fn expand_inner(item_enum: &mut ItemEnum) -> syn::Result<TokenStream2> {
    let ident = &item_enum.ident;
    let (impl_generics, ty_generics, where_clause) = item_enum.generics.split_for_impl();

    let mut display_arms = Vec::with_capacity(item_enum.variants.len());
    let mut code_arms = Vec::with_capacity(item_enum.variants.len());

    for variant in &mut item_enum.variants {
        let variant_ident = &variant.ident;
        let attr =
            CanopyErrorVariantAttrs::from_attributes(&variant.attrs).map_err(syn::Error::from)?;

        variant
            .attrs
            .retain(|attribute| !attribute.path().is_ident("canopy_error"));

        let code_ident = attr
            .code
            .map(|code| code.0)
            .unwrap_or_else(|| format_ident!("Unknown", span = variant_ident.span()));

        let message_lit = match attr.message {
            Some(message) => LitStr::new(message.as_ref(), message.span()),
            None => LitStr::new(&variant_ident.to_string(), variant_ident.span()),
        };

        match &variant.fields {
            Fields::Unit => {
                display_arms.push(quote! {
                    Self::#variant_ident => ::std::write!(f, #message_lit),
                });

                code_arms.push(quote! {
                    Self::#variant_ident => ::canopy_plugin::RpcCode::#code_ident,
                });
            }
            Fields::Named(fields) => {
                let field_idents: Vec<_> = fields
                    .named
                    .iter()
                    .map(|field| field.ident.as_ref().unwrap())
                    .collect();

                display_arms.push(quote! {
                    Self::#variant_ident { #(#field_idents),* } => ::std::write!(f, #message_lit),
                });

                code_arms.push(quote! {
                    Self::#variant_ident { .. } => ::canopy_plugin::RpcCode::#code_ident,
                });
            }
            Fields::Unnamed(fields) => {
                let bindings: Vec<_> = (0..fields.unnamed.len())
                    .map(|index| format_ident!("_{index}"))
                    .collect();

                display_arms.push(quote! {
                    Self::#variant_ident(#(#bindings),*) => ::std::write!(f, #message_lit),
                });

                code_arms.push(quote! {
                    Self::#variant_ident(..) => ::canopy_plugin::RpcCode::#code_ident,
                });
            }
        }
    }

    Ok(quote! {
        #[derive(
            ::std::clone::Clone,
            ::std::fmt::Debug,
            ::std::cmp::PartialEq,
            ::std::cmp::Eq,
            ::canopy_plugin::__private::serde::Serialize,
            ::canopy_plugin::__private::serde::Deserialize,
        )]
        #[serde(
            crate = "::canopy_plugin::__private::serde",
            tag = "kind",
            rename_all = "snake_case"
        )]
        #item_enum

        #[automatically_derived]
        impl #impl_generics ::std::fmt::Display for #ident #ty_generics #where_clause {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                match self {
                    #(#display_arms)*
                }
            }
        }

        #[automatically_derived]
        impl #impl_generics ::std::error::Error for #ident #ty_generics #where_clause {}

        #[automatically_derived]
        impl #impl_generics ::canopy_plugin::IntoPluginStatus for #ident #ty_generics #where_clause {
            fn rpc_code(&self) -> ::canopy_plugin::RpcCode {
                match self {
                    #(#code_arms)*
                }
            }
        }

        #[automatically_derived]
        impl #impl_generics ::std::convert::From<#ident #ty_generics> for ::canopy_plugin::RpcError<#ident #ty_generics> #where_clause {
            fn from(value: #ident #ty_generics) -> Self {
                Self::Plugin(value)
            }
        }

        #[automatically_derived]
        impl #impl_generics ::canopy_plugin::RpcErrorType for #ident #ty_generics #where_clause {
            type ServerError = ::canopy_plugin::RpcError<#ident #ty_generics>;
            type ClientError = ::canopy_plugin::RpcError<#ident #ty_generics>;
        }

        #[cfg(feature = "web")]
        #[automatically_derived]
        impl #impl_generics ::canopy_plugin::RpcClientCall for #ident #ty_generics #where_clause {
            async fn call_rpc<Req, Resp>(
                client: &::canopy_plugin::PluginRpcClient,
                function: &str,
                request: Req,
            ) -> ::std::result::Result<Resp, Self::ClientError>
            where
                Req: ::canopy_plugin::__private::serde::Serialize,
                Resp: ::canopy_plugin::__private::serde::de::DeserializeOwned,
            {
                client.call(function, request).await
            }
        }

        #[cfg(feature = "server")]
        #[automatically_derived]
        impl #impl_generics ::canopy_plugin::IntoPluginError for #ident #ty_generics #where_clause {
            fn into_plugin_error(self) -> ::canopy_plugin::PluginError {
                ::canopy_plugin::IntoPluginStatus::into_plugin_error(self)
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use quote::quote;

    use super::expand_tokens;
    use crate::format_tokens;

    #[test]
    fn expands_error_enum_with_derives_serde_and_rpc_codes() {
        let expanded = expand_tokens(
            quote! {},
            quote! {
                pub enum TodoError {
                    #[canopy_error(message = "Invalid task ID", code = InvalidArgument)]
                    InvalidTaskId,
                    #[canopy_error(code = NotFound)]
                    NotFound,
                }
            },
        )
        .unwrap();

        let rendered = format_tokens(expanded);

        assert!(rendered.contains("rename_all = \"snake_case\""));
        assert!(rendered.contains("tag = \"kind\""));
        assert!(!rendered.contains("canopy_error"));
        assert!(
            rendered.contains("Self::InvalidTaskId => ::canopy_plugin::RpcCode::InvalidArgument")
        );
        assert!(rendered.contains("Self::NotFound => ::canopy_plugin::RpcCode::NotFound"));
        assert!(rendered.contains("Invalid task ID"));
    }

    #[test]
    fn rejects_unknown_canopy_error_attribute_field() {
        let error = expand_tokens(
            quote! {},
            quote! {
                pub enum BadError {
                    #[canopy_error(unknown = "oops")]
                    Oops,
                }
            },
        )
        .unwrap_err();

        assert!(error.to_string().contains("Unknown field"));
    }
}
