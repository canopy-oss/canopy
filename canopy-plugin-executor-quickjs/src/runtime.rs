use std::{
    num::NonZeroU16,
    sync::{Arc, Mutex},
};

use canopy_plugin::{
    server::{
        AccessPolicyWire, AcpEventSubscriptionWire, ChildCursorWire, ChildPageWire,
        ChildQueryRequest, CompositeKeyWire, NewAgentSessionRequest, NewPluginInstanceRequest,
        ObjectCursorWire, ObjectPageWire, ObjectQueryRequest, PluginIdentityWire,
        PluginInstanceRecord, PutObjectRequest, QueryDirection, RangeFilterWire, StoredObjectWire,
    },
    user::{
        UserCursorWire, UserKindWire, UserPageWire, UserProfileWire, UserQueryRequest,
        UserRoleWire, UserStatusWire,
    },
};
use canopy_plugin_cache::{PluginIdentity, PluginName, PluginVersion};
use canopy_protocol::{JsonObject, PluginInstanceId, PluginPolicy, UserId};
use canopy_server_repositories::plugin::{
    ChildCursor, ChildPage, ChildQuery, CollectionKey, CompositeKey, Direction, NewPluginInstance,
    Object as StoredObject, ObjectCursor, ObjectPage, PluginInstance, Put, Query, RangeFilter,
    RangeKey,
};
use canopy_services::{
    acp::{AcpEventSubscription, NewAgentSession},
    rpc::{
        CanopyPluginRuntime, EmittedPluginEvent, InstanceUserCursor, InstanceUserProfilePage,
        InstanceUserQuery, PluginRuntimeError, UserKind, UserProfile, UserRole, UserStatus,
    },
};
use rquickjs::{Ctx, Function, Object, Value, function::Async};
use serde::{Deserialize, Serialize};

fn parse_composite_key(key: CompositeKeyWire) -> Result<CompositeKey, String> {
    Ok(CompositeKey {
        collection_key: CollectionKey::try_from(key.collection_key)
            .map_err(|error| error.to_string())?,
        range_key: key
            .range_key
            .map(RangeKey::try_from)
            .transpose()
            .map_err(|error| error.to_string())?,
    })
}

fn wire_composite_key(key: CompositeKey) -> CompositeKeyWire {
    CompositeKeyWire {
        collection_key: key.collection_key.into(),
        range_key: key.range_key.map(Into::into),
    }
}

fn parse_put(put: PutObjectRequest) -> Result<Put, String> {
    Ok(Put {
        key: parse_composite_key(put.key)?,
        value: put.value,
    })
}

fn wire_stored_object(object: StoredObject) -> StoredObjectWire {
    StoredObjectWire {
        key: wire_composite_key(object.key),
        revision: object.revision,
        created_at: object.created_at.to_rfc3339(),
        updated_at: object.updated_at.map(|ts| ts.to_rfc3339()),
        created_by: object.created_by.to_string(),
        updated_by: object.updated_by.to_string(),
        value: object.value,
    }
}

fn parse_range_filter(range: RangeFilterWire) -> Result<RangeFilter, String> {
    Ok(RangeFilter {
        start: range
            .start
            .map(RangeKey::try_from)
            .transpose()
            .map_err(|error| error.to_string())?,
        end: range
            .end
            .map(RangeKey::try_from)
            .transpose()
            .map_err(|error| error.to_string())?,
    })
}

fn parse_object_cursor(cursor: ObjectCursorWire) -> Result<ObjectCursor, String> {
    Ok(ObjectCursor {
        range_key: cursor
            .range_key
            .map(RangeKey::try_from)
            .transpose()
            .map_err(|error| error.to_string())?,
    })
}

fn wire_object_cursor(cursor: ObjectCursor) -> ObjectCursorWire {
    ObjectCursorWire {
        range_key: cursor.range_key.map(Into::into),
    }
}

fn parse_object_query(query: ObjectQueryRequest) -> Result<Query, String> {
    let limit =
        NonZeroU16::new(query.limit).ok_or_else(|| "query limit must be positive".to_owned())?;

    let direction = match query.direction.unwrap_or_default() {
        QueryDirection::Asc => Direction::Asc,
        QueryDirection::Desc => Direction::Desc,
    };

    Ok(Query {
        collection_key: CollectionKey::try_from(query.collection_key)
            .map_err(|error| error.to_string())?,
        range: query.range.map(parse_range_filter).transpose()?,
        after: query.after.map(parse_object_cursor).transpose()?,
        limit,
        direction,
    })
}

fn wire_object_page(page: ObjectPage) -> ObjectPageWire {
    ObjectPageWire {
        objects: page.objects.into_iter().map(wire_stored_object).collect(),
        next: page.next.map(wire_object_cursor),
    }
}

fn parse_plugin_identity(identity: PluginIdentityWire) -> Result<PluginIdentity, String> {
    Ok(PluginIdentity::new(
        PluginName::new(identity.name).map_err(|error| error.to_string())?,
        PluginVersion::new(identity.version).map_err(|error| error.to_string())?,
    ))
}

fn wire_plugin_identity(identity: PluginIdentity) -> PluginIdentityWire {
    PluginIdentityWire {
        name: identity.name.to_string(),
        version: identity.version.to_string(),
    }
}

fn parse_new_plugin_instance(
    instance: NewPluginInstanceRequest,
) -> Result<NewPluginInstance, String> {
    Ok(NewPluginInstance {
        plugin: parse_plugin_identity(instance.plugin)?,
        parent: None,
        config: instance.config.unwrap_or_default(),
        metadata: instance.metadata.unwrap_or_default(),
    })
}

fn wire_plugin_instance(instance: PluginInstance) -> PluginInstanceRecord {
    PluginInstanceRecord {
        id: instance.id.to_string(),
        plugin: wire_plugin_identity(instance.identity),
        parent: instance.parent.map(|id| id.to_string()),
        config: instance.config,
        metadata: instance.metadata,
        created_at: instance.created_at.to_rfc3339(),
        updated_at: instance.updated_at.to_rfc3339(),
        created_by: instance.created_by.to_string(),
        updated_by: instance.updated_by.to_string(),
    }
}

fn parse_child_cursor(cursor: ChildCursorWire) -> Result<ChildCursor, String> {
    let created_at = chrono::DateTime::parse_from_rfc3339(&cursor.created_at)
        .map_err(|error| error.to_string())?
        .with_timezone(&chrono::Utc);

    let id = cursor
        .id
        .parse::<PluginInstanceId>()
        .map_err(|error| error.to_string())?;

    Ok(ChildCursor { created_at, id })
}

fn wire_child_cursor(cursor: ChildCursor) -> ChildCursorWire {
    ChildCursorWire {
        created_at: cursor.created_at.to_rfc3339(),
        id: cursor.id.to_string(),
    }
}

fn parse_child_query(query: ChildQueryRequest) -> Result<ChildQuery, String> {
    let limit = NonZeroU16::new(query.limit)
        .ok_or_else(|| "child query limit must be positive".to_owned())?;

    Ok(ChildQuery {
        plugin: query.plugin.map(parse_plugin_identity).transpose()?,
        after: query.after.map(parse_child_cursor).transpose()?,
        limit,
    })
}

fn wire_child_page(page: ChildPage) -> ChildPageWire {
    ChildPageWire {
        children: page
            .children
            .into_iter()
            .map(wire_plugin_instance)
            .collect(),
        next: page.next.map(wire_child_cursor),
    }
}

fn parse_policy_wire(policy: AccessPolicyWire) -> Result<PluginPolicy, String> {
    match policy {
        AccessPolicyWire::Inherited => Ok(PluginPolicy::Inherited),
        AccessPolicyWire::Public => Ok(PluginPolicy::Public),
        AccessPolicyWire::Membership { users, groups } => {
            let users = users
                .unwrap_or_default()
                .into_iter()
                .map(|id| id.parse())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error: uuid::Error| error.to_string())?;

            let groups = groups
                .unwrap_or_default()
                .into_iter()
                .map(|id| id.parse())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error: uuid::Error| error.to_string())?;

            Ok(PluginPolicy::Membership { users, groups })
        }
    }
}

fn parse_acp_subscription(sub: AcpEventSubscriptionWire) -> AcpEventSubscription {
    AcpEventSubscription {
        event_name: sub.event_name,
        filter: sub.filter,
    }
}

fn parse_new_agent_session(session: NewAgentSessionRequest) -> Result<NewAgentSession, String> {
    let agent_id = session
        .agent_id
        .parse::<UserId>()
        .map_err(|err| format!("invalid agentId: {err}"))?;

    Ok(NewAgentSession {
        agent_id,
        prompt: session.prompt,
        context: session.context,
        subscriptions: session
            .subscriptions
            .unwrap_or_default()
            .into_iter()
            .map(parse_acp_subscription)
            .collect(),
    })
}

const DEFAULT_USER_QUERY_LIMIT: u16 = 50;

fn wire_user_kind(kind: UserKind) -> UserKindWire {
    match kind {
        UserKind::Human => UserKindWire::Human,
        UserKind::ServiceAccount => UserKindWire::ServiceAccount,
        UserKind::Agent => UserKindWire::Agent,
    }
}

fn parse_user_kind(kind: UserKindWire) -> UserKind {
    match kind {
        UserKindWire::Human => UserKind::Human,
        UserKindWire::ServiceAccount => UserKind::ServiceAccount,
        UserKindWire::Agent => UserKind::Agent,
    }
}

fn wire_user_role(role: UserRole) -> UserRoleWire {
    match role {
        UserRole::Member => UserRoleWire::Member,
        UserRole::Admin => UserRoleWire::Admin,
        UserRole::Owner => UserRoleWire::Owner,
    }
}

fn wire_user_status(status: UserStatus) -> UserStatusWire {
    match status {
        UserStatus::Active => UserStatusWire::Active,
        UserStatus::Inactive => UserStatusWire::Inactive,
    }
}

fn wire_user_profile(profile: UserProfile) -> UserProfileWire {
    UserProfileWire {
        id: profile.user_id.to_string(),
        kind: wire_user_kind(profile.kind),
        role: wire_user_role(profile.role),
        status: wire_user_status(profile.status),
        display_name: profile.display_name,
        email: profile.email,
        description: profile.description,
    }
}

fn wire_user_cursor(cursor: InstanceUserCursor) -> UserCursorWire {
    UserCursorWire {
        display_name: cursor.display_name,
        id: cursor.id.to_string(),
    }
}

fn parse_user_cursor(cursor: UserCursorWire) -> Result<InstanceUserCursor, String> {
    let id = cursor
        .id
        .parse::<UserId>()
        .map_err(|err| format!("invalid cursor id: {err}"))?;

    Ok(InstanceUserCursor {
        display_name: cursor.display_name,
        id,
    })
}

fn parse_user_query(query: UserQueryRequest) -> Result<InstanceUserQuery, String> {
    let limit = NonZeroU16::new(query.limit.unwrap_or(DEFAULT_USER_QUERY_LIMIT))
        .ok_or_else(|| "user query limit must be positive".to_owned())?;

    let kinds = query
        .kinds
        .unwrap_or_default()
        .into_iter()
        .map(parse_user_kind)
        .collect();

    let after = query.after.map(parse_user_cursor).transpose()?;

    Ok(InstanceUserQuery {
        query: query.query,
        kinds,
        include_inactive: query.include_inactive.unwrap_or(false),
        after,
        limit,
    })
}

fn wire_user_page(page: InstanceUserProfilePage) -> UserPageWire {
    UserPageWire {
        users: page.users.into_iter().map(wire_user_profile).collect(),
        next: page.next.map(wire_user_cursor),
    }
}

fn runtime_err(ctx: &Ctx<'_>, message: impl Into<String>) -> rquickjs::Error {
    rquickjs::Exception::throw_message(ctx, &message.into())
}

fn from_runtime_err(ctx: &Ctx<'_>, error: PluginRuntimeError) -> rquickjs::Error {
    runtime_err(ctx, error.to_string())
}

pub(crate) fn value_to_json<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
) -> rquickjs::Result<serde_json::Value> {
    if value.is_undefined() || value.is_null() {
        return Ok(serde_json::Value::Null);
    }

    let raw = ctx
        .json_stringify(value)?
        .ok_or_else(|| runtime_err(ctx, "value is not JSON-serializable"))?
        .to_string()?;

    serde_json::from_str(&raw).map_err(|error| runtime_err(ctx, error.to_string()))
}

pub(crate) fn json_to_value<'js, T: Serialize>(
    ctx: &Ctx<'js>,
    value: &T,
) -> rquickjs::Result<Value<'js>> {
    let raw = serde_json::to_string(value).map_err(|error| runtime_err(ctx, error.to_string()))?;

    ctx.json_parse(raw)
}

fn parse_arg<'js, T: for<'de> Deserialize<'de>>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
) -> rquickjs::Result<T> {
    let json = value_to_json(ctx, value)?;

    serde_json::from_value(json).map_err(|error| runtime_err(ctx, error.to_string()))
}

pub(crate) fn parse_access_policy<'js>(
    ctx: &Ctx<'js>,
    value: Option<Value<'js>>,
) -> rquickjs::Result<PluginPolicy> {
    let Some(value) = value else {
        return Ok(PluginPolicy::Inherited);
    };

    if value.is_undefined() || value.is_null() {
        return Ok(PluginPolicy::Inherited);
    }

    let parsed: AccessPolicyWire = parse_arg(ctx, value)?;

    parse_policy_wire(parsed).map_err(|message| runtime_err(ctx, message))
}

/// Builds the JS `ctx.runtime` object exposing [`CanopyPluginRuntime`] methods.
pub(crate) fn build_runtime_object<'js>(
    ctx: &Ctx<'js>,
    runtime: Arc<dyn CanopyPluginRuntime>,
) -> rquickjs::Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;

    {
        let rt = runtime.clone();

        obj.set(
            "putObject",
            Function::new(
                ctx.clone(),
                Async(move |ctx: Ctx<'js>, raw: Value<'js>| {
                    let rt = rt.clone();

                    async move {
                        let parsed: PutObjectRequest = parse_arg(&ctx, raw)?;

                        let put = parse_put(parsed).map_err(|msg| runtime_err(&ctx, msg))?;

                        let stored = rt
                            .put_object(put)
                            .await
                            .map_err(|err| from_runtime_err(&ctx, err))?;

                        json_to_value(&ctx, &wire_stored_object(stored))
                    }
                }),
            )?,
        )?;
    }

    {
        let rt = runtime.clone();

        obj.set(
            "getObject",
            Function::new(
                ctx.clone(),
                Async(move |ctx: Ctx<'js>, raw: Value<'js>| {
                    let rt = rt.clone();

                    async move {
                        let parsed: CompositeKeyWire = parse_arg(&ctx, raw)?;

                        let key =
                            parse_composite_key(parsed).map_err(|msg| runtime_err(&ctx, msg))?;

                        let stored = rt
                            .get_object(key)
                            .await
                            .map_err(|err| from_runtime_err(&ctx, err))?;

                        json_to_value(&ctx, &stored.map(wire_stored_object))
                    }
                }),
            )?,
        )?;
    }

    {
        let rt = runtime.clone();

        obj.set(
            "queryObjects",
            Function::new(
                ctx.clone(),
                Async(move |ctx: Ctx<'js>, raw: Value<'js>| {
                    let rt = rt.clone();

                    async move {
                        let parsed: ObjectQueryRequest = parse_arg(&ctx, raw)?;

                        let query =
                            parse_object_query(parsed).map_err(|msg| runtime_err(&ctx, msg))?;

                        let page = rt
                            .query_objects(query)
                            .await
                            .map_err(|err| from_runtime_err(&ctx, err))?;

                        json_to_value(&ctx, &wire_object_page(page))
                    }
                }),
            )?,
        )?;
    }

    {
        let rt = runtime.clone();

        obj.set(
            "deleteObject",
            Function::new(
                ctx.clone(),
                Async(move |ctx: Ctx<'js>, raw: Value<'js>| {
                    let rt = rt.clone();

                    async move {
                        let parsed: CompositeKeyWire = parse_arg(&ctx, raw)?;

                        let key =
                            parse_composite_key(parsed).map_err(|msg| runtime_err(&ctx, msg))?;

                        let deleted = rt
                            .delete_object(key)
                            .await
                            .map_err(|err| from_runtime_err(&ctx, err))?;

                        json_to_value(&ctx, &deleted.map(wire_stored_object))
                    }
                }),
            )?,
        )?;
    }

    {
        let rt = runtime.clone();

        obj.set(
            "createInstance",
            Function::new(
                ctx.clone(),
                Async(move |ctx: Ctx<'js>, raw: Value<'js>| {
                    let rt = rt.clone();

                    async move {
                        let parsed: NewPluginInstanceRequest = parse_arg(&ctx, raw)?;

                        let new_instance = parse_new_plugin_instance(parsed)
                            .map_err(|msg| runtime_err(&ctx, msg))?;

                        let created = rt
                            .create_instance(new_instance)
                            .await
                            .map_err(|err| from_runtime_err(&ctx, err))?;

                        json_to_value(&ctx, &wire_plugin_instance(created))
                    }
                }),
            )?,
        )?;
    }

    {
        let rt = runtime.clone();

        obj.set(
            "listChildren",
            Function::new(
                ctx.clone(),
                Async(move |ctx: Ctx<'js>, raw: Value<'js>| {
                    let rt = rt.clone();

                    async move {
                        let parsed: ChildQueryRequest = parse_arg(&ctx, raw)?;

                        let query =
                            parse_child_query(parsed).map_err(|msg| runtime_err(&ctx, msg))?;

                        let page = rt
                            .list_children(query)
                            .await
                            .map_err(|err| from_runtime_err(&ctx, err))?;

                        json_to_value(&ctx, &wire_child_page(page))
                    }
                }),
            )?,
        )?;
    }

    {
        let rt = runtime.clone();

        obj.set(
            "getChildInstance",
            Function::new(
                ctx.clone(),
                Async(move |ctx: Ctx<'js>, id: String| {
                    let rt = rt.clone();

                    async move {
                        let id = id
                            .parse::<PluginInstanceId>()
                            .map_err(|err| runtime_err(&ctx, err.to_string()))?;

                        let instance = rt
                            .get_child_instance(id)
                            .await
                            .map_err(|err| from_runtime_err(&ctx, err))?;

                        json_to_value(&ctx, &instance.map(wire_plugin_instance))
                    }
                }),
            )?,
        )?;
    }

    {
        let rt = runtime.clone();

        obj.set(
            "deleteChildInstance",
            Function::new(
                ctx.clone(),
                Async(move |ctx: Ctx<'js>, id: String| {
                    let rt = rt.clone();

                    async move {
                        let id = id
                            .parse::<PluginInstanceId>()
                            .map_err(|err| runtime_err(&ctx, err.to_string()))?;

                        let deleted = rt
                            .delete_child_instance(id)
                            .await
                            .map_err(|err| from_runtime_err(&ctx, err))?;

                        json_to_value(&ctx, &deleted.map(wire_plugin_instance))
                    }
                }),
            )?,
        )?;
    }

    {
        let rt = runtime.clone();

        obj.set(
            "updateMetadata",
            Function::new(
                ctx.clone(),
                Async(move |ctx: Ctx<'js>, raw: Value<'js>| {
                    let rt = rt.clone();

                    async move {
                        let patch: JsonObject = parse_arg(&ctx, raw)?;

                        let updated = rt
                            .update_metadata(patch)
                            .await
                            .map_err(|err| from_runtime_err(&ctx, err))?;

                        json_to_value(&ctx, &wire_plugin_instance(updated))
                    }
                }),
            )?,
        )?;
    }

    {
        let rt = runtime.clone();

        obj.set(
            "updateChildConfig",
            Function::new(
                ctx.clone(),
                Async(move |ctx: Ctx<'js>, id: String, raw: Value<'js>| {
                    let rt = rt.clone();

                    async move {
                        let id = id
                            .parse::<PluginInstanceId>()
                            .map_err(|err| runtime_err(&ctx, err.to_string()))?;

                        let patch: JsonObject = parse_arg(&ctx, raw)?;

                        let updated = rt
                            .update_child_config(id, patch)
                            .await
                            .map_err(|err| from_runtime_err(&ctx, err))?;

                        json_to_value(&ctx, &wire_plugin_instance(updated))
                    }
                }),
            )?,
        )?;
    }

    {
        let rt = runtime.clone();

        obj.set(
            "updateChildAccessPolicy",
            Function::new(
                ctx.clone(),
                Async(move |ctx: Ctx<'js>, id: String, raw: Value<'js>| {
                    let rt = rt.clone();

                    async move {
                        let id = id
                            .parse::<PluginInstanceId>()
                            .map_err(|err| runtime_err(&ctx, err.to_string()))?;

                        let policy = parse_access_policy(&ctx, Some(raw))?;

                        let updated = rt
                            .update_child_access_policy(id, policy)
                            .await
                            .map_err(|err| from_runtime_err(&ctx, err))?;

                        json_to_value(&ctx, &wire_plugin_instance(updated))
                    }
                }),
            )?,
        )?;
    }

    {
        let rt = runtime.clone();

        obj.set(
            "createAgentSession",
            Function::new(
                ctx.clone(),
                Async(move |ctx: Ctx<'js>, raw: Value<'js>| {
                    let rt = rt.clone();

                    async move {
                        let js: NewAgentSessionRequest = parse_arg(&ctx, raw)?;

                        let session =
                            parse_new_agent_session(js).map_err(|err| runtime_err(&ctx, err))?;

                        let session_id = rt
                            .create_agent_session(session)
                            .await
                            .map_err(|err| from_runtime_err(&ctx, err))?;

                        Ok::<String, rquickjs::Error>(session_id.to_string())
                    }
                }),
            )?,
        )?;
    }

    {
        let rt = runtime.clone();

        obj.set(
            "getUser",
            Function::new(
                ctx.clone(),
                Async(move |ctx: Ctx<'js>, id: String| {
                    let rt = rt.clone();

                    async move {
                        let id = id
                            .parse::<UserId>()
                            .map_err(|err| runtime_err(&ctx, format!("invalid user id: {err}")))?;

                        let user = rt
                            .get_user(id)
                            .await
                            .map_err(|err| from_runtime_err(&ctx, err))?;

                        json_to_value(&ctx, &user.map(wire_user_profile))
                    }
                }),
            )?,
        )?;
    }

    {
        let rt = runtime.clone();

        obj.set(
            "getUsers",
            Function::new(
                ctx.clone(),
                Async(move |ctx: Ctx<'js>, raw: Value<'js>| {
                    let rt = rt.clone();

                    async move {
                        let raw_ids: Vec<String> = parse_arg(&ctx, raw)?;

                        let ids = raw_ids
                            .into_iter()
                            .map(|id| {
                                id.parse::<UserId>().map_err(|err| {
                                    runtime_err(&ctx, format!("invalid user id: {err}"))
                                })
                            })
                            .collect::<Result<Vec<_>, _>>()?;

                        let users = rt
                            .get_users(ids)
                            .await
                            .map_err(|err| from_runtime_err(&ctx, err))?;

                        let wired: Vec<UserProfileWire> =
                            users.into_iter().map(wire_user_profile).collect();

                        json_to_value(&ctx, &wired)
                    }
                }),
            )?,
        )?;
    }

    {
        let rt = runtime.clone();

        obj.set(
            "listUsers",
            Function::new(
                ctx.clone(),
                Async(
                    move |ctx: Ctx<'js>, raw: rquickjs::function::Opt<Value<'js>>| {
                        let rt = rt.clone();

                        async move {
                            let parsed: UserQueryRequest = match raw.0 {
                                Some(val) if !val.is_null() && !val.is_undefined() => {
                                    parse_arg(&ctx, val)?
                                }
                                _ => UserQueryRequest::default(),
                            };

                            let query =
                                parse_user_query(parsed).map_err(|msg| runtime_err(&ctx, msg))?;

                            let page = rt
                                .list_users(query)
                                .await
                                .map_err(|err| from_runtime_err(&ctx, err))?;

                            json_to_value(&ctx, &wire_user_page(page))
                        }
                    },
                ),
            )?,
        )?;
    }

    {
        let rt = runtime.clone();

        obj.set(
            "describePlugin",
            Function::new(
                ctx.clone(),
                Async(move |ctx: Ctx<'js>, name: String, version: String| {
                    let rt = rt.clone();

                    async move {
                        let identity = PluginIdentity::new(
                            name.try_into()
                                .map_err(|err| runtime_err(&ctx, format!("{err}")))?,
                            version
                                .try_into()
                                .map_err(|err| runtime_err(&ctx, format!("{err}")))?,
                        );

                        let manifest = rt
                            .describe_plugin(identity)
                            .await
                            .map_err(|err| from_runtime_err(&ctx, err))?;

                        json_to_value(&ctx, &manifest)
                    }
                }),
            )?,
        )?;
    }

    Ok(obj)
}

/// Builds the `ctx.emitEvent(name, payload, access?)` helper bound to `events`.
pub(crate) fn build_emit_event<'js>(
    ctx: &Ctx<'js>,
    events: Arc<Mutex<Vec<EmittedPluginEvent>>>,
) -> rquickjs::Result<Function<'js>> {
    Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>,
              name: String,
              payload: Value<'js>,
              access: rquickjs::function::Opt<Value<'js>>| {
            let payload_json = value_to_json(&ctx, payload)?;
            let policy = parse_access_policy(&ctx, access.0)?;

            events
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(EmittedPluginEvent {
                    name,
                    payload: payload_json,
                    access: policy,
                });

            Ok::<(), rquickjs::Error>(())
        },
    )
}
