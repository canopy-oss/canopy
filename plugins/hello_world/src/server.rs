use canopy_plugin::{CanopyServerPlugin, InvokeResponse, PluginError, RequestContext};

use crate::protocol::{EchoRequest, EchoResponse};

struct HelloWorld;

impl CanopyServerPlugin for HelloWorld {
    async fn invoke(
        _: RequestContext,
        name: String,
        args: String,
    ) -> Result<InvokeResponse, PluginError> {
        match name.as_str() {
            "echo" => {
                let request: EchoRequest = serde_json::from_str(&args)
                    .map_err(|error| PluginError::IncompatibleArgs(error.to_string()))?;
                let response = echo(request);

                let data = serde_json::to_string(&response)
                    .map_err(|error| PluginError::RuntimeError(error.to_string()))?;

                Ok(InvokeResponse {
                    data,
                    events: Vec::new(),
                })
            }
            _ => Err(PluginError::InvalidName(name)),
        }
    }
}

fn echo(request: EchoRequest) -> EchoResponse {
    EchoResponse {
        message: format!("Hello from server Wasm! You sent: {}", request.message),
    }
}

canopy_plugin::canopy_server_plugin!(HelloWorld);
