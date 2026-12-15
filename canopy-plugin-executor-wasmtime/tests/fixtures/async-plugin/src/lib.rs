use canopy_plugin::canopy::server_plugin::plugin_runtime_service::{self, CompositeKey};
use canopy_plugin::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FixtureConfig {
    #[serde(default)]
    pub theme: String,
    #[serde(default)]
    pub limit: u32,
}

#[canopy_plugin::parameter]
pub struct EchoResponse {
    #[canopy_parameter(description = "Echoed message")]
    pub message: String,
    #[canopy_parameter(description = "Echoed count")]
    pub count: u32,
}

#[canopy_plugin::error]
pub enum FixtureError {
    #[canopy_error(message = "invalid state", code = InvalidArgument)]
    InvalidState,
    #[canopy_error(message = "storage call failed", code = Internal)]
    StorageFailed,
}

#[canopy_plugin::service(config = FixtureConfig, description = "Async test fixture plugin")]
pub trait FixtureApi {
    #[canopy_function(description = "Echoes input arguments")]
    async fn echo(
        #[canopy_parameter(description = "Message to echo")] message: String,
        #[canopy_parameter(description = "Count to echo")] count: u32,
    ) -> Result<EchoResponse, FixtureError>;

    #[canopy_function(description = "Returns the instance configuration")]
    async fn config() -> Result<FixtureConfig, FixtureError>;

    #[canopy_function(description = "Runs concurrent storage reads")]
    async fn concurrent() -> Result<bool, FixtureError>;

    #[canopy_function(description = "Returns an application error")]
    async fn app_error() -> Result<(), FixtureError>;

    #[canopy_function(description = "Triggers a WASM trap")]
    async fn panic_fault() -> Result<(), FixtureError>;
}

struct FixturePlugin;

impl FixtureApi for FixturePlugin {
    async fn echo(
        _ctx: &mut RpcContext<FixtureConfig>,
        message: String,
        count: u32,
    ) -> RpcResult<EchoResponse, FixtureError> {
        Ok(EchoResponse { message, count })
    }

    async fn config(ctx: &mut RpcContext<FixtureConfig>) -> RpcResult<FixtureConfig, FixtureError> {
        Ok(ctx.config().clone())
    }

    async fn concurrent(_ctx: &mut RpcContext<FixtureConfig>) -> RpcResult<bool, FixtureError> {
        let first = CompositeKey {
            collection_key: "first".into(),
            range_key: None,
        };

        let second = CompositeKey {
            collection_key: "second".into(),
            range_key: None,
        };

        let (first, second) = futures::join!(
            plugin_runtime_service::get_object(first),
            plugin_runtime_service::get_object(second),
        );

        let first = first.map_err(|_| RpcError::Plugin(FixtureError::StorageFailed))?;
        let second = second.map_err(|_| RpcError::Plugin(FixtureError::StorageFailed))?;

        assert_eq!(first.as_ref().unwrap().revision, 1);
        assert_eq!(second.as_ref().unwrap().revision, 1);

        let (first, second) = futures::join!(
            plugin_runtime_service::get_object(first.unwrap().key),
            plugin_runtime_service::get_object(second.unwrap().key),
        );

        assert_eq!(first.unwrap().unwrap().revision, 1);
        assert_eq!(second.unwrap().unwrap().revision, 1);

        Ok(true)
    }

    async fn app_error(_ctx: &mut RpcContext<FixtureConfig>) -> RpcResult<(), FixtureError> {
        Err(FixtureError::InvalidState.into())
    }

    async fn panic_fault(_ctx: &mut RpcContext<FixtureConfig>) -> RpcResult<(), FixtureError> {
        panic!("intentional guest trap");
    }
}

canopy_plugin::export_service!(FixturePlugin, FixtureApi);
