use canopy_plugin::canopy::server_plugin::plugin_runtime_service::{
    self, AccessPolicy, ChildQuery, CompositeKey, NewPluginInstance, PluginIdentity, Put,
};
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
            "config" => ok(context.config),
            "concurrent" | "tenant" => {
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
                    plugin_runtime_service::get_object(first.unwrap().key),
                    plugin_runtime_service::get_object(second.unwrap().key),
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
                    access: AccessPolicy::Inherited,
                }],
            }),
            "emit-invalid" => Ok(InvokeResponse {
                data: "null".into(),
                events: vec![PluginEvent {
                    name: "todo.created".into(),
                    payload: "not json".into(),
                    access: AccessPolicy::Inherited,
                }],
            }),
            "emit-empty-name" => Ok(InvokeResponse {
                data: "null".into(),
                events: vec![PluginEvent {
                    name: String::new(),
                    payload: "{}".into(),
                    access: AccessPolicy::Inherited,
                }],
            }),
            "page-limits" => {
                use plugin_runtime_service::{Direction, Query, RuntimeError};

                let mut child_cursor = None;
                let mut object_cursor = None;

                for limit in [0, u16::MAX, 7] {
                    let children = plugin_runtime_service::list_children(ChildQuery {
                        plugin: None,
                        after: child_cursor.take(),
                        limit,
                    })
                    .await;

                    let objects = plugin_runtime_service::query_objects(Query {
                        collection_key: "tasks".into(),
                        range: None,
                        after: object_cursor.take(),
                        limit,
                        direction: Direction::Desc,
                    })
                    .await;

                    if limit == 0 {
                        assert!(matches!(children, Err(RuntimeError::InvalidArgument(_))));
                        assert!(matches!(objects, Err(RuntimeError::InvalidArgument(_))));

                        continue;
                    }

                    child_cursor = children.unwrap().next;
                    object_cursor = objects.unwrap().next;
                }

                ok("true")
            }
            "visible-children" => {
                let page = plugin_runtime_service::list_children(ChildQuery {
                    plugin: Some(PluginIdentity {
                        name: "example/child".into(),
                        version: "1".into(),
                    }),
                    after: None,
                    limit: 1,
                })
                .await
                .unwrap();

                let hidden = args.trim_matches('"').to_owned();

                assert!(
                    plugin_runtime_service::get_child_instance(hidden.clone())
                        .await
                        .unwrap()
                        .is_none()
                );

                assert!(
                    plugin_runtime_service::update_child_config(hidden.clone(), "{}".into())
                        .await
                        .is_err()
                );

                assert!(
                    plugin_runtime_service::delete_child_instance(hidden)
                        .await
                        .is_err()
                );

                assert_eq!(page.children.len(), 1);
                assert!(page.next.is_none());

                ok(page.children[0].metadata.clone())
            }
            "manage-child" => {
                let created = plugin_runtime_service::create_instance(NewPluginInstance {
                    plugin: PluginIdentity {
                        name: "example/child".into(),
                        version: "1.0.0".into(),
                    },
                    metadata: r#"{"title":"Example"}"#.into(),
                    config: r#"{"enabled":true}"#.into(),
                })
                .await
                .map_err(|error| PluginError::RuntimeError(format!("{error:?}")))?;

                let fetched = plugin_runtime_service::get_child_instance(created.id.clone())
                    .await
                    .map_err(|error| PluginError::RuntimeError(format!("{error:?}")))?
                    .expect("created child instance");

                assert_eq!(fetched.id, created.id);
                assert_eq!(
                    fetched.parent.as_deref(),
                    Some(context.instance_id.as_str())
                );

                plugin_runtime_service::put_object(Put {
                    key: CompositeKey {
                        collection_key: "children".into(),
                        range_key: Some(created.id.clone()),
                    },
                    value: r#"{"active":true}"#.into(),
                })
                .await
                .map_err(|error| PluginError::RuntimeError(format!("{error:?}")))?;

                let deleted = plugin_runtime_service::delete_child_instance(created.id.clone())
                    .await
                    .map_err(|error| PluginError::RuntimeError(format!("{error:?}")))?
                    .expect("deleted child instance");

                assert_eq!(deleted.id, created.id);

                ok(format!(r#"{{"child_id":"{}"}}"#, created.id))
            }
            _ => Err(PluginError::Status(PluginStatus {
                code: 12,
                message: format!("unknown function: {name}"),
                details: None,
            })),
        }
    }
}

canopy_plugin::canopy_server_plugin!(Plugin);
