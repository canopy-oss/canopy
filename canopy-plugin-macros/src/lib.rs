//! Procedural macros for Canopy plugin errors and RPC services.

mod error;
mod service;

use proc_macro::TokenStream;

/// Derives `Display`, `Error`, `IntoPluginStatus`, and `IntoPluginError` for a plugin error enum.
#[proc_macro_derive(CanopyPluginError, attributes(rpc_error))]
pub fn derive_canopy_plugin_error(input: TokenStream) -> TokenStream {
    error::expand(input)
}

/// Generates a server RPC dispatcher and a typed web client from an async service trait.
#[proc_macro_attribute]
pub fn service(attr: TokenStream, item: TokenStream) -> TokenStream {
    service::expand(attr, item)
}
