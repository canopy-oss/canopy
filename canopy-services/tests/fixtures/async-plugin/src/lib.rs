use canopy_plugin::canopy::server_plugin::storage::{self, CompositeKey, Key};
use canopy_plugin::{CanopyServerPlugin, PluginError, RequestContext};

struct Plugin;

impl CanopyServerPlugin for Plugin {
    async fn invoke(
        context: RequestContext,
        name: String,
        args: String,
    ) -> Result<String, PluginError> {
        match name.as_str() {
            "echo" => Ok(args),
            "request-context" => Ok(format!(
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
                    return Ok(first.unwrap().value);
                }

                let (first, second) = futures::join!(
                    storage::get_object(first.unwrap().key),
                    storage::get_object(second.unwrap().key),
                );

                assert_eq!(first.unwrap().unwrap().revision, 1);
                assert_eq!(second.unwrap().unwrap().revision, 1);

                Ok("true".into())
            }
            "invalid-args" => Err(PluginError::IncompatibleArgs("bad arguments".into())),
            _ => Err(PluginError::InvalidName(name)),
        }
    }
}

canopy_plugin::canopy_server_plugin!(Plugin);
