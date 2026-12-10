use canopy_plugin::canopy::server_plugin::storage::{self, CompositeKey, Key};
use canopy_plugin::{
    CanopyServerPlugin, InvokeResponse, PluginError, PluginEvent, PluginStatus, RequestContext,
};

struct Plugin;

fn ok(data: impl Into<String>) -> Result<InvokeResponse, PluginError> {
    Ok(InvokeResponse {
        data: data.into(),
        events: Vec::new(),
    })
}

impl CanopyServerPlugin for Plugin {
    async fn invoke(
        context: RequestContext,
        name: String,
        args: String,
    ) -> Result<InvokeResponse, PluginError> {
        match name.as_str() {
            "echo" => ok(args),
            "request-context" => ok(format!(
                r#"{{"tenant_id":"{}","user_id":"{}","instance_id":"{}"}}"#,
                context.tenant_id, context.user_id, context.instance_id,
            )),
            "concurrent" | "tenant" => {
                let first = CompositeKey {
                    collection_key: Key::new("first"),
                    range_key: None,
                };

                let second = CompositeKey {
                    collection_key: Key::new("second"),
                    range_key: None,
                };

                let (first, second) =
                    futures::join!(storage::get_object(first), storage::get_object(second));

                let first =
                    first.map_err(|error| PluginError::RuntimeError(format!("{error:?}")))?;
                let second =
                    second.map_err(|error| PluginError::RuntimeError(format!("{error:?}")))?;

                assert_eq!(first.as_ref().unwrap().revision, 1);
                assert_eq!(second.as_ref().unwrap().revision, 1);

                if name == "tenant" {
                    return ok(first.unwrap().value);
                }

                let (first, second) = futures::join!(
                    storage::get_object(first.unwrap().key),
                    storage::get_object(second.unwrap().key),
                );

                assert_eq!(first.unwrap().unwrap().revision, 1);
                assert_eq!(second.unwrap().unwrap().revision, 1);

                ok("true")
            }
            "app-error" => Err(PluginError::Status(PluginStatus {
                code: 3,
                message: "invalid state".into(),
                details: Some(r#"{"reason":"invalid_state"}"#.into()),
            })),
            "runtime-error" => Err(PluginError::RuntimeError("harness failure".into())),
            "emit" => Ok(InvokeResponse {
                data: "null".into(),
                events: vec![PluginEvent {
                    name: "todo.created".into(),
                    payload: r#"{"id":"a","title":"Write storage tests"}"#.into(),
                }],
            }),
            "emit-invalid" => Ok(InvokeResponse {
                data: "null".into(),
                events: vec![PluginEvent {
                    name: "todo.created".into(),
                    payload: "not json".into(),
                }],
            }),
            "emit-empty-name" => Ok(InvokeResponse {
                data: "null".into(),
                events: vec![PluginEvent {
                    name: String::new(),
                    payload: "{}".into(),
                }],
            }),
            _ => Err(PluginError::Status(PluginStatus {
                code: 12,
                message: format!("unknown function: {name}"),
                details: None,
            })),
        }
    }
}

canopy_plugin::canopy_server_plugin!(Plugin);
