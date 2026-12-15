use darling::{FromAttributes, FromMeta, ast::NestedMeta};
use heck::ToSnakeCase;
use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{ItemEnum, parse_quote, parse2};

#[derive(Default, FromMeta)]
struct CanopyEventArgs {
    #[darling(default)]
    prefix: Option<String>,
}

#[derive(Default, FromAttributes)]
#[darling(attributes(canopy_event))]
struct CanopyEventVariantAttrs {
    #[darling(default)]
    name: Option<String>,
}

pub fn expand(attr: TokenStream, item: TokenStream) -> TokenStream {
    match expand_tokens(attr.into(), item.into()) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

pub(crate) fn expand_tokens(attr: TokenStream2, item: TokenStream2) -> syn::Result<TokenStream2> {
    let args = if attr.is_empty() {
        CanopyEventArgs::default()
    } else {
        let meta = NestedMeta::parse_meta_list(attr)?;

        CanopyEventArgs::from_list(&meta).map_err(syn::Error::from)?
    };

    let mut item_enum: ItemEnum = parse2(item)?;

    expand_inner(&args, &mut item_enum)
}

fn expand_inner(args: &CanopyEventArgs, item_enum: &mut ItemEnum) -> syn::Result<TokenStream2> {
    let prefix = args
        .prefix
        .as_deref()
        .map(|value| value.trim_end_matches('.'))
        .filter(|value| !value.is_empty());

    for variant in &mut item_enum.variants {
        let variant_attrs =
            CanopyEventVariantAttrs::from_attributes(&variant.attrs).map_err(syn::Error::from)?;

        variant
            .attrs
            .retain(|attr| !attr.path().is_ident("canopy_event"));

        let wire_name = match variant_attrs.name {
            Some(name) => name,
            None => {
                let snake = variant.ident.to_string().to_snake_case();

                match prefix {
                    Some(prefix) => format!("{prefix}.{snake}"),
                    None => snake,
                }
            }
        };

        variant
            .attrs
            .push(parse_quote!(#[serde(rename = #wire_name)]));
    }

    Ok(quote! {
        #[derive(
            ::std::clone::Clone,
            ::std::fmt::Debug,
            ::std::cmp::PartialEq,
            ::canopy_plugin::__private::serde::Serialize,
            ::canopy_plugin::__private::serde::Deserialize,
        )]
        #[serde(
            crate = "::canopy_plugin::__private::serde",
            tag = "name",
            content = "payload"
        )]
        #item_enum
    })
}

#[cfg(test)]
mod tests {
    use quote::quote;

    use crate::format_tokens;

    use super::expand_tokens;

    #[test]
    fn expands_event_enum_with_prefix_and_override() {
        let expanded = expand_tokens(
            quote!(prefix = "todo"),
            quote! {
                pub enum TodoEvent {
                    Created(Todo),
                    EntryUpdated(Todo),
                    #[canopy_event(name = "todo.removed")]
                    Deleted(Todo),
                }
            },
        )
        .unwrap();

        let rendered = format_tokens(expanded);

        assert!(rendered.contains("tag = \"name\""));
        assert!(rendered.contains("content = \"payload\""));
        assert!(rendered.contains("#[serde(rename = \"todo.created\")]"));
        assert!(rendered.contains("#[serde(rename = \"todo.entry_updated\")]"));
        assert!(rendered.contains("#[serde(rename = \"todo.removed\")]"));
        assert!(!rendered.contains("canopy_event"));
    }

    #[test]
    fn expands_event_enum_without_prefix() {
        let expanded = expand_tokens(
            quote!(),
            quote! {
                pub enum PingEvent {
                    StatusChanged(String),
                }
            },
        )
        .unwrap();

        let rendered = format_tokens(expanded);

        assert!(rendered.contains("#[serde(rename = \"status_changed\")]"));
    }

    #[test]
    fn rejects_unknown_canopy_event_attribute_field() {
        let error = expand_tokens(
            quote!(),
            quote! {
                pub enum BadEvent {
                    #[canopy_event(unknown = "x")]
                    Created,
                }
            },
        )
        .unwrap_err();

        assert!(error.to_string().contains("Unknown field"));
    }
}
