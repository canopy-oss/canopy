use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::{
    Attribute, Data, DeriveInput, Fields, Ident, LitStr, Token,
    parse::{Parse, ParseStream},
    parse_macro_input,
};

struct RpcErrorAttr {
    message: Option<LitStr>,
    code: Option<Ident>,
}

impl Parse for RpcErrorAttr {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        if input.is_empty() {
            return Ok(Self {
                message: None,
                code: None,
            });
        }

        if input.peek(LitStr) {
            let message: LitStr = input.parse()?;

            let code = if input.peek(Token![,]) {
                let _: Token![,] = input.parse()?;
                Some(input.parse::<Ident>()?)
            } else {
                None
            };

            return Ok(Self {
                message: Some(message),
                code,
            });
        }

        let code: Ident = input.parse()?;

        Ok(Self {
            message: None,
            code: Some(code),
        })
    }
}

fn parse_rpc_error_attr(attrs: &[Attribute]) -> syn::Result<RpcErrorAttr> {
    let mut result = RpcErrorAttr {
        message: None,
        code: None,
    };

    for attr in attrs {
        if !attr.path().is_ident("rpc_error") {
            continue;
        }

        let parsed: RpcErrorAttr = attr.parse_args()?;

        if parsed.message.is_some() {
            result.message = parsed.message;
        }

        if parsed.code.is_some() {
            result.code = parsed.code;
        }
    }

    Ok(result)
}

pub fn expand(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    match expand_inner(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

fn expand_inner(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let ident = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    let Data::Enum(data_enum) = &input.data else {
        return Err(syn::Error::new_spanned(
            ident,
            "CanopyPluginError can only be derived for enums",
        ));
    };

    let mut display_arms = Vec::with_capacity(data_enum.variants.len());
    let mut code_arms = Vec::with_capacity(data_enum.variants.len());

    for variant in &data_enum.variants {
        let variant_ident = &variant.ident;
        let attr = parse_rpc_error_attr(&variant.attrs)?;

        let code_ident = attr
            .code
            .unwrap_or_else(|| format_ident!("Unknown", span = variant_ident.span()));

        let message_lit = attr
            .message
            .unwrap_or_else(|| LitStr::new(&variant_ident.to_string(), variant_ident.span()));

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
        impl #impl_generics ::std::fmt::Display for #ident #ty_generics #where_clause {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                match self {
                    #(#display_arms)*
                }
            }
        }

        impl #impl_generics ::std::error::Error for #ident #ty_generics #where_clause {}

        impl #impl_generics ::canopy_plugin::IntoPluginStatus for #ident #ty_generics #where_clause {
            fn rpc_code(&self) -> ::canopy_plugin::RpcCode {
                match self {
                    #(#code_arms)*
                }
            }
        }

        impl #impl_generics ::std::convert::From<#ident #ty_generics> for ::canopy_plugin::RpcError<#ident #ty_generics> #where_clause {
            fn from(value: #ident #ty_generics) -> Self {
                Self::Plugin(value)
            }
        }

        impl #impl_generics ::canopy_plugin::RpcErrorType for #ident #ty_generics #where_clause {
            type ServerError = ::canopy_plugin::RpcError<#ident #ty_generics>;
            type ClientError = ::canopy_plugin::RpcError<#ident #ty_generics>;
        }

        #[cfg(feature = "web")]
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
        impl #impl_generics ::canopy_plugin::IntoPluginError for #ident #ty_generics #where_clause {
            fn into_plugin_error(self) -> ::canopy_plugin::PluginError {
                ::canopy_plugin::IntoPluginStatus::into_plugin_error(self)
            }
        }
    })
}
