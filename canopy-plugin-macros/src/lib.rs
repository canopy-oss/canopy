//! Procedural macros for Canopy plugin errors, parameters, and RPC services.

mod error;
mod event;
mod parameter;
mod serde_attrs;
mod service;

use proc_macro::TokenStream;

/// Generates derives, tagged snake_case serde, `Display`, `Error`, `IntoPluginStatus`, and
/// `RpcErrorType` for a plugin error enum.
#[proc_macro_attribute]
pub fn error(attr: TokenStream, item: TokenStream) -> TokenStream {
    error::expand(attr, item)
}

/// Generates derives and `{ "name", "payload" }` tagged serde attributes for a plugin event enum.
#[proc_macro_attribute]
pub fn event(attr: TokenStream, item: TokenStream) -> TokenStream {
    event::expand(attr, item)
}

/// Generates derives, serde attributes, and `CanopyParameter` JSON Schema generation for a struct
/// or unit enum.
#[proc_macro_attribute]
pub fn parameter(attr: TokenStream, item: TokenStream) -> TokenStream {
    parameter::expand(attr, item)
}

/// Generates a server RPC dispatcher, API manifest, and typed web client from an async service trait.
#[proc_macro_attribute]
pub fn service(attr: TokenStream, item: TokenStream) -> TokenStream {
    service::expand(attr, item)
}

#[cfg(test)]
pub(crate) fn format_tokens(tokens: proc_macro2::TokenStream) -> String {
    let file = syn3::parse_file(&tokens.to_string()).expect("expanded tokens should parse as Rust");

    prettyplease::unparse(&file)
}
