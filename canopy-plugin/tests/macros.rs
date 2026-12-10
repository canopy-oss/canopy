use canopy_plugin::{CanopyPluginError, IntoPluginStatus, RpcCode};
use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, CanopyPluginError)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum SampleError {
    #[rpc_error("Invalid task ID", InvalidArgument)]
    InvalidTaskId,
    #[rpc_error("Something went wrong")]
    MessageOnly,
    #[rpc_error(NotFound)]
    CodeOnly,
    Defaulted,
    #[rpc_error("Unknown function: {name}", Unimplemented)]
    NamedField {
        name: String,
    },
    #[rpc_error("Bad value: {_0}", OutOfRange)]
    TupleField(u32),
}

#[test]
fn canopy_plugin_error_derive_applies_messages_codes_and_defaults() {
    assert_eq!(SampleError::InvalidTaskId.to_string(), "Invalid task ID");
    assert_eq!(
        SampleError::InvalidTaskId.rpc_code(),
        RpcCode::InvalidArgument
    );

    assert_eq!(SampleError::MessageOnly.to_string(), "Something went wrong");
    assert_eq!(SampleError::MessageOnly.rpc_code(), RpcCode::Unknown);

    assert_eq!(SampleError::CodeOnly.to_string(), "CodeOnly");
    assert_eq!(SampleError::CodeOnly.rpc_code(), RpcCode::NotFound);

    assert_eq!(SampleError::Defaulted.to_string(), "Defaulted");
    assert_eq!(SampleError::Defaulted.rpc_code(), RpcCode::Unknown);

    let named = SampleError::NamedField {
        name: "missing".into(),
    };

    assert_eq!(named.to_string(), "Unknown function: missing");
    assert_eq!(named.rpc_code(), RpcCode::Unimplemented);

    let tuple = SampleError::TupleField(42);

    assert_eq!(tuple.to_string(), "Bad value: 42");
    assert_eq!(tuple.rpc_code(), RpcCode::OutOfRange);
}

#[canopy_plugin::service]
#[allow(dead_code)]
trait MixedApi {
    async fn fire_and_forget();
    async fn ping() -> String;
    async fn multi_arg(id: String, count: u32, flag: bool) -> Result<String, SampleError>;
    async fn opaque(input: String) -> Result<String, anyhow::Error>;
    async fn anyhow_alias(input: String) -> anyhow::Result<String>;
}
