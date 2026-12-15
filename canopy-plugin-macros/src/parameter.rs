use darling::{FromAttributes, FromMeta, ast::NestedMeta};
use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::{quote, quote_spanned};
use syn::{
    Attribute, Fields, GenericParam, Generics, Item, ItemEnum, ItemStruct, parse_quote, parse2,
    spanned::Spanned,
};

use crate::serde_attrs::{RenameRule, parse_container_serde_attrs, parse_member_serde_attrs};

#[derive(Default, FromMeta)]
struct ParameterArgs {
    #[darling(default)]
    description: Option<String>,
}

#[derive(Default, FromAttributes)]
#[darling(attributes(canopy_parameter))]
pub struct CanopyParameterAttrs {
    #[darling(default)]
    pub description: Option<String>,
}

pub fn parse_canopy_parameter_attrs(attrs: &[Attribute]) -> syn::Result<CanopyParameterAttrs> {
    CanopyParameterAttrs::from_attributes(attrs).map_err(syn::Error::from)
}

pub fn expand(attr: TokenStream, item: TokenStream) -> TokenStream {
    match expand_tokens(attr.into(), item.into()) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

pub(crate) fn expand_tokens(attr: TokenStream2, item: TokenStream2) -> syn::Result<TokenStream2> {
    let args = if attr.is_empty() {
        ParameterArgs::default()
    } else {
        let nested = NestedMeta::parse_meta_list(attr).map_err(syn::Error::from)?;

        ParameterArgs::from_list(&nested).map_err(syn::Error::from)?
    };

    match parse2::<Item>(item)? {
        Item::Struct(mut item_struct) => expand_struct(&mut item_struct, args.description),
        Item::Enum(mut item_enum) => expand_enum(&mut item_enum, args.description),
        other => Err(syn::Error::new_spanned(
            other,
            "#[canopy_plugin::parameter] can only be applied to structs or unit enums",
        )),
    }
}

fn add_parameter_bounds(mut generics: Generics) -> Generics {
    for param in &mut generics.params {
        if let GenericParam::Type(type_param) = param {
            type_param
                .bounds
                .push(parse_quote!(::canopy_plugin::CanopyParameter));
        }
    }

    generics
}

fn expand_struct(
    item_struct: &mut ItemStruct,
    description: Option<String>,
) -> syn::Result<TokenStream2> {
    let Fields::Named(fields) = &mut item_struct.fields else {
        return Err(syn::Error::new_spanned(
            &item_struct.ident,
            "#[canopy_plugin::parameter] structs must have named fields",
        ));
    };

    let ident = &item_struct.ident;
    let generics = add_parameter_bounds(item_struct.generics.clone());
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    let container_serde = parse_container_serde_attrs(&item_struct.attrs);
    let mut property_steps = Vec::with_capacity(fields.named.len());

    for field in &mut fields.named {
        let member_serde = parse_member_serde_attrs(&field.attrs);
        let field_attrs = parse_canopy_parameter_attrs(&field.attrs)?;

        field
            .attrs
            .retain(|attribute| !attribute.path().is_ident("canopy_parameter"));

        if member_serde.skip {
            continue;
        }

        let field_ident = field.ident.as_ref().unwrap();
        let raw_name = field_ident.to_string();
        let raw_name = raw_name.strip_prefix("r#").unwrap_or(&raw_name);

        let wire_name = member_serde.rename.unwrap_or_else(|| {
            container_serde
                .rename_all
                .map_or_else(|| raw_name.to_owned(), |rule| rule.apply(raw_name))
        });

        let field_ty = &field.ty;
        let field_span = field_ty.span();

        let schema_expr = match field_attrs.description {
            Some(desc) => quote_spanned! { field_span =>
                <#field_ty as ::canopy_plugin::CanopyParameter>::schema()
                    .with_description(#desc)
            },
            None => quote_spanned! { field_span =>
                <#field_ty as ::canopy_plugin::CanopyParameter>::schema()
            },
        };

        let required_expr = if member_serde.default {
            quote! { false }
        } else {
            quote_spanned! { field_span =>
                <#field_ty as ::canopy_plugin::CanopyParameter>::REQUIRED
            }
        };

        property_steps.push(quote! {
            schema = schema.with_property(#wire_name, #schema_expr, #required_expr);
        });
    }

    let with_desc = description.map(|desc| quote! { schema = schema.with_description(#desc); });

    Ok(quote! {
        #[derive(
            ::std::clone::Clone,
            ::std::fmt::Debug,
            ::std::cmp::PartialEq,
            ::canopy_plugin::__private::serde::Serialize,
            ::canopy_plugin::__private::serde::Deserialize,
        )]
        #[serde(crate = "::canopy_plugin::__private::serde")]
        #item_struct

        #[automatically_derived]
        impl #impl_generics ::canopy_plugin::CanopyParameter for #ident #ty_generics #where_clause {
            fn schema() -> ::canopy_plugin::ParameterSchema {
                let mut schema = ::canopy_plugin::ParameterSchema::object();
                #with_desc
                #(#property_steps)*
                schema
            }
        }
    })
}

fn expand_enum(item_enum: &mut ItemEnum, description: Option<String>) -> syn::Result<TokenStream2> {
    let ident = &item_enum.ident;
    let generics = add_parameter_bounds(item_enum.generics.clone());
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    let container_serde = parse_container_serde_attrs(&item_enum.attrs);
    let default_snake_case = container_serde.rename_all.is_none();
    let effective_rule = container_serde.rename_all.unwrap_or(RenameRule::SnakeCase);
    let mut variants = Vec::with_capacity(item_enum.variants.len());

    for variant in &mut item_enum.variants {
        if !matches!(variant.fields, Fields::Unit) {
            return Err(syn::Error::new_spanned(
                variant,
                "#[canopy_plugin::parameter] enums only support unit variants (string enums)",
            ));
        }

        let member_serde = parse_member_serde_attrs(&variant.attrs);
        let variant_attrs = parse_canopy_parameter_attrs(&variant.attrs)?;

        variant
            .attrs
            .retain(|attribute| !attribute.path().is_ident("canopy_parameter"));

        if member_serde.skip {
            continue;
        }

        let raw_name = variant.ident.to_string();
        let raw_name = raw_name.strip_prefix("r#").unwrap_or(&raw_name);

        let wire_name = member_serde
            .rename
            .unwrap_or_else(|| effective_rule.apply(raw_name));

        let desc_expr = match variant_attrs.description {
            Some(desc) => {
                quote! { ::std::option::Option::Some(::std::string::String::from(#desc)) }
            }
            None => quote! { ::std::option::Option::None },
        };

        variants.push(quote! {
            ::canopy_plugin::EnumVariantSchema {
                value: ::std::string::String::from(#wire_name),
                description: #desc_expr,
            }
        });
    }

    let serde_attr = if default_snake_case {
        quote! {
            #[serde(
                crate = "::canopy_plugin::__private::serde",
                rename_all = "snake_case"
            )]
        }
    } else {
        quote! {
            #[serde(crate = "::canopy_plugin::__private::serde")]
        }
    };

    let with_desc = description.map(|desc| quote! { schema = schema.with_description(#desc); });

    Ok(quote! {
        #[derive(
            ::std::clone::Clone,
            ::std::fmt::Debug,
            ::std::cmp::PartialEq,
            ::canopy_plugin::__private::serde::Serialize,
            ::canopy_plugin::__private::serde::Deserialize,
        )]
        #serde_attr
        #item_enum

        #[automatically_derived]
        impl #impl_generics ::canopy_plugin::CanopyParameter for #ident #ty_generics #where_clause {
            fn schema() -> ::canopy_plugin::ParameterSchema {
                let mut variants = ::std::vec::Vec::new();
                #(variants.push(#variants);)*
                let mut schema = ::canopy_plugin::ParameterSchema::string_enum(variants);
                #with_desc
                schema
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
    fn expands_struct_with_derives_descriptions_and_serde_rename() {
        let expanded = expand_tokens(
            quote! { description = "Pagination options" },
            quote! {
                #[serde(rename_all = "camelCase")]
                pub struct PageOptions {
                    #[canopy_parameter(description = "Maximum rows")]
                    pub max_rows: u16,
                    #[serde(default)]
                    pub include_archived: bool,
                    #[serde(skip)]
                    pub internal_flag: bool,
                }
            },
        )
        .unwrap();

        let rendered = format_tokens(expanded);

        assert!(rendered.contains("Serialize"));
        assert!(rendered.contains("Deserialize"));
        assert!(!rendered.contains("#[canopy_parameter"));
        assert!(rendered.contains("with_description(\"Pagination options\")"));
        assert!(rendered.contains("\"maxRows\""));
        assert!(rendered.contains("with_description(\"Maximum rows\")"));
        assert!(rendered.contains("\"includeArchived\""));
        assert!(!rendered.contains("internalFlag"));
    }

    #[test]
    fn expands_unit_enum_with_default_snake_case() {
        let expanded = expand_tokens(
            quote! { description = "Sort order" },
            quote! {
                pub enum SortOrder {
                    #[canopy_parameter(description = "HTTP ID ascending")]
                    HttpIdAsc,
                    NewestFirst,
                }
            },
        )
        .unwrap();

        let rendered = format_tokens(expanded);

        assert!(rendered.contains("rename_all = \"snake_case\""));
        assert!(!rendered.contains("#[canopy_parameter"));
        assert!(rendered.contains("String::from(\"http_id_asc\")"));
        assert!(rendered.contains("String::from(\"newest_first\")"));
        assert!(rendered.contains("String::from(\"HTTP ID ascending\")"));
    }

    #[test]
    fn rejects_non_unit_enum_variants() {
        let error = expand_tokens(
            quote! {},
            quote! {
                pub enum BadEnum {
                    WithData(String),
                }
            },
        )
        .unwrap_err();

        assert!(error.to_string().contains("unit variants"));
    }

    #[test]
    fn adds_canopy_parameter_bounds_to_generic_structs() {
        let expanded = expand_tokens(
            quote! {},
            quote! {
                pub struct Envelope<T> {
                    pub payload: T,
                }
            },
        )
        .unwrap();

        let rendered = format_tokens(expanded);

        assert!(rendered.contains("#[automatically_derived]"));
        assert!(rendered.contains("impl<T: ::canopy_plugin::CanopyParameter>"));
    }
}
