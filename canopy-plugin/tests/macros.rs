use canopy_plugin::{CanopyParameter, IntoPluginStatus, RpcCode};

#[canopy_plugin::error]
enum SampleError {
    #[canopy_error(message = "Invalid task ID", code = InvalidArgument)]
    InvalidTaskId,
    #[canopy_error(message = "Something went wrong")]
    MessageOnly,
    #[canopy_error(code = NotFound)]
    CodeOnly,
    Defaulted,
    #[canopy_error(message = "Unknown function: {name}", code = Unimplemented)]
    NamedField {
        name: String,
    },
    #[canopy_error(message = "Bad value: {_0}", code = OutOfRange)]
    TupleField(u32),
}

#[test]
fn canopy_error_attribute_applies_messages_codes_and_defaults() {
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

    assert_eq!(
        serde_json::to_value(&SampleError::InvalidTaskId).unwrap(),
        serde_json::json!({ "kind": "invalid_task_id" })
    );
}

#[canopy_plugin::parameter(description = "Sort order for results")]
enum SortOrder {
    #[canopy_parameter(description = "Oldest items first")]
    OldestFirst,
    #[canopy_parameter(description = "Newest items first")]
    NewestFirst,
}

#[canopy_plugin::parameter]
#[derive(Default)]
enum PlainFilter {
    #[default]
    All,
    Active,
}

#[canopy_plugin::parameter(description = "Query filter options")]
struct FilterInput {
    #[canopy_parameter(description = "Desired sort order")]
    order: SortOrder,
    #[canopy_parameter(description = "Omit to include all items")]
    query: Option<String>,
    #[serde(default)]
    filter: PlainFilter,
}

#[canopy_plugin::service(description = "Mixed test API")]
#[allow(dead_code)]
trait MixedApi {
    #[canopy_function(description = "Fire and forget operation")]
    async fn fire_and_forget();

    #[canopy_function(description = "Health ping")]
    async fn ping() -> String;

    #[canopy_function(description = "Run a filtered query")]
    async fn multi_arg(
        #[canopy_parameter(description = "Target identifier")] id: String,
        #[canopy_parameter(description = "Item count")] count: u32,
        #[canopy_parameter(description = "Optional filter")] filter: Option<FilterInput>,
    ) -> Result<String, SampleError>;

    #[canopy_function(description = "Delete an item")]
    async fn opaque(input: String) -> Result<String, anyhow::Error>;

    #[canopy_function(description = "Idempotent update")]
    async fn anyhow_alias(input: String) -> anyhow::Result<String>;
}

#[test]
fn canopy_parameter_derive_builds_struct_and_enum_schemas() {
    let value = serde_json::to_value(<FilterInput as CanopyParameter>::schema()).unwrap();

    assert_eq!(
        value,
        serde_json::json!({
            "type": "object",
            "description": "Query filter options",
            "properties": {
                "order": {
                    "type": "string",
                    "description": "Desired sort order",
                    "oneOf": [
                        { "const": "oldest_first", "description": "Oldest items first" },
                        { "const": "newest_first", "description": "Newest items first" }
                    ]
                },
                "query": {
                    "type": "string",
                    "description": "Omit to include all items"
                },
                "filter": {
                    "type": "string",
                    "enum": ["all", "active"]
                }
            },
            "required": ["order"],
            "additionalProperties": false
        })
    );
}

#[cfg(feature = "server")]
#[test]
fn service_macro_generates_manifest_with_hints_params_and_errors() {
    struct DummyService;

    impl MixedApi for DummyService {
        async fn fire_and_forget(_ctx: &mut canopy_plugin::RpcContext<serde_json::Value>) {}

        async fn ping(_ctx: &mut canopy_plugin::RpcContext<serde_json::Value>) -> String {
            "pong".into()
        }

        async fn multi_arg(
            _ctx: &mut canopy_plugin::RpcContext<serde_json::Value>,
            _id: String,
            _count: u32,
            _filter: Option<FilterInput>,
        ) -> canopy_plugin::RpcResult<String, SampleError> {
            Ok("ok".into())
        }

        async fn opaque(
            _ctx: &mut canopy_plugin::RpcContext<serde_json::Value>,
            _input: String,
        ) -> Result<String, anyhow::Error> {
            Ok("ok".into())
        }

        async fn anyhow_alias(
            _ctx: &mut canopy_plugin::RpcContext<serde_json::Value>,
            _input: String,
        ) -> anyhow::Result<String> {
            Ok("ok".into())
        }
    }

    let manifest = <DummyService as MixedApi>::manifest();

    assert_eq!(manifest.description.as_deref(), Some("Mixed test API"));
    assert_eq!(manifest.methods.len(), 5);

    let ping = &manifest.methods[1];

    assert_eq!(ping.name, "ping");
    assert_eq!(ping.description.as_deref(), Some("Health ping"));

    let multi = &manifest.methods[2];

    assert_eq!(multi.name, "multi_arg");
    assert_eq!(multi.input_schema.required, vec!["id", "count"]);
}
