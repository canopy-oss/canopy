#[cfg(not(feature = "web"))]
wit_bindgen::generate!({
    path: "wit/canopy-client-plugin.wit",
    world: "canopy-client-plugin",
    pub_export_macro: true,
    export_macro_name: "make_client_plugin",
    default_bindings_module: "canopy_client_plugin"
});

// Browser apps use a JS host adapter; WIT imports require a component runtime.
#[cfg(feature = "web")]
pub mod canopy {
    pub mod client_plugin {
        pub mod rpc {
            #[derive(Debug, Clone)]
            pub struct Request {
                pub data: String,
            }

            #[derive(Debug, Clone)]
            pub struct Response {
                pub data: String,
            }

            #[derive(Debug, Clone)]
            pub enum RpcError {
                RuntimeError(String),
            }
        }

        pub mod rpc_client {
            use super::rpc::{Request, Response, RpcError};
            use wasm_bindgen::prelude::*;

            #[wasm_bindgen(inline_js = r#"
                export async function canopyBrowserRpc(data) {
                    if (typeof globalThis.canopyRpcHandler !== 'function') {
                        throw new Error('No RPC handler installed: set globalThis.canopyRpcHandler');
                    }
                    const response = await globalThis.canopyRpcHandler({ data });
                    if (!response || typeof response.data !== 'string') {
                        throw new Error('RPC handler must return { data: string }');
                    }
                    return response.data;
                }
            "#)]
            extern "C" {
                #[wasm_bindgen(catch, js_name = canopyBrowserRpc)]
                async fn browser_rpc(data: &str) -> Result<JsValue, JsValue>;
            }

            pub async fn rpc_request(request: Request) -> Result<Response, RpcError> {
                let value = browser_rpc(&request.data).await.map_err(|error| {
                    RpcError::RuntimeError(
                        error.as_string().unwrap_or_else(|| format!("{error:?}")),
                    )
                })?;
                let data = value.as_string().ok_or_else(|| {
                    RpcError::RuntimeError("RPC response must be a string".into())
                })?;
                Ok(Response { data })
            }
        }
    }
}
