use canopy_plugin::canopy::server_plugin::storage::{self, CompositeKey, Key};
use canopy_plugin::{CanopyServerPlugin, PluginError};

struct Plugin;

impl CanopyServerPlugin for Plugin {
    async fn invoke(name: String, args: String) -> Result<String, PluginError> {
        match name.as_str() {
            "echo" => Ok(args),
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

                let output = if name == "tenant" {
                    first.as_ref().unwrap().value.clone()
                } else {
                    "true".into()
                };

                drop((first, second));

                Ok(output)
            }
            "invalid-args" => Err(PluginError::IncompatibleArgs("bad arguments".into())),
            _ => Err(PluginError::InvalidName(name)),
        }
    }
}

canopy_plugin::canopy_server_plugin!(Plugin);
