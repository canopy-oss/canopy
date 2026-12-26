//! Transaction-backed [`CanopyPluginRuntime`] enforcing parent/child authorization policy.

use std::{num::NonZeroU16, sync::Arc};

use async_trait::async_trait;
use canopy_live_crdt::{LiveDoc, LiveOp};
use canopy_protocol::{
    AcpSessionId, JsonObject, LiveObjectId, LiveObjectName, PluginApiManifest, PluginName,
};
use canopy_server_event_bus::LiveObjectControlEvent;
use canopy_server_repositories::{
    acp_session::{NewAcpSession, NewAcpSessionSubscription},
    live_object::{
        LiveObjectPage, LiveObjectQuery, LiveObjectRecord, NewLiveObject, NewNamedLiveObject,
    },
    plugin::{
        AccessScope, ChildPage, ChildQuery, CompositeKey, NewPluginInstance, Object, ObjectPage,
        PluginInstance, PluginInstanceId, PluginPolicy, PluginRepositoryError,
        PluginRepositoryTransaction, Put, Query,
    },
    users::{UserDetails, UserId, UserQuery, UserStatus},
};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::{acp::NewAgentSession, authz::AuthorizationService, live::hydrate_live_doc};

use super::{
    CanopyPluginRuntime, InstalledPluginSummary, InstanceUserProfilePage, InstanceUserQuery,
    LiveObjectMutateResult, LiveObjectReadResult, NewLiveObjectInput, NewNamedLiveObjectInput,
    PluginDescriber, PluginRuntimeError, UserProfile, membership_filter_for_policy,
    validation::ValidatePayload,
};

/// Initial ACP prompt buffered during a plugin transaction until commit succeeds.
pub(super) struct PendingAgentSession {
    pub(super) session_id: AcpSessionId,
    pub(super) prompt: String,
    pub(super) context: Option<serde_json::Value>,
}

/// LiveObject broadcast or control invalidation buffered until SQL commit succeeds.
pub(super) enum PendingLiveEffect {
    Update {
        object_id: LiveObjectId,
        seq: u64,
        update_bytes: Vec<u8>,
    },
    Control {
        object_id: LiveObjectId,
        event: LiveObjectControlEvent,
    },
}

/// Scoped host runtime backed by an active [`PluginRepositoryTransaction`].
pub(super) struct TransactionalPluginRuntime {
    instance_id: PluginInstanceId,
    transaction: Mutex<Box<dyn PluginRepositoryTransaction>>,
    pending_sessions: Mutex<Vec<PendingAgentSession>>,
    pending_live_effects: Mutex<Vec<PendingLiveEffect>>,
    describer: Arc<dyn PluginDescriber>,
    max_payload_bytes: usize,
    max_live_update_bytes: usize,
    max_live_document_bytes: usize,
}

impl TransactionalPluginRuntime {
    pub(super) fn new(
        instance_id: PluginInstanceId,
        transaction: Box<dyn PluginRepositoryTransaction>,
        describer: Arc<dyn PluginDescriber>,
        max_payload_bytes: usize,
        max_live_update_bytes: usize,
        max_live_document_bytes: usize,
    ) -> Self {
        Self {
            instance_id,
            transaction: Mutex::new(transaction),
            pending_sessions: Mutex::new(Vec::new()),
            pending_live_effects: Mutex::new(Vec::new()),
            describer,
            max_payload_bytes,
            max_live_update_bytes,
            max_live_document_bytes,
        }
    }

    pub(super) fn into_parts(
        self,
    ) -> (
        Box<dyn PluginRepositoryTransaction>,
        Vec<PendingAgentSession>,
        Vec<PendingLiveEffect>,
    ) {
        (
            self.transaction.into_inner(),
            self.pending_sessions.into_inner(),
            self.pending_live_effects.into_inner(),
        )
    }
}

fn encode_initial_ops(
    ops: &[LiveOp],
    max_update_bytes: usize,
    max_document_bytes: usize,
) -> Result<Option<Vec<u8>>, PluginRuntimeError> {
    if ops.is_empty() {
        return Ok(None);
    }

    let mut doc = LiveDoc::new();

    let commit = doc
        .apply_local_ops(ops, None)
        .map_err(|error| PluginRuntimeError::InvalidArgument(error.to_string()))?;

    if commit.update_bytes.is_empty() {
        return Ok(None);
    }

    validate_update_size(
        commit.update_bytes.len(),
        0,
        max_update_bytes,
        max_document_bytes,
    )?;

    Ok(Some(commit.update_bytes))
}

fn validate_update_size(
    update_len: usize,
    current_byte_size: u64,
    max_update_bytes: usize,
    max_document_bytes: usize,
) -> Result<(), PluginRuntimeError> {
    if update_len > max_update_bytes {
        return Err(PluginRuntimeError::InvalidArgument(
            "live object update exceeds maximum allowed size".into(),
        ));
    }

    if current_byte_size.saturating_add(update_len as u64) > max_document_bytes as u64 {
        return Err(PluginRuntimeError::InvalidArgument(
            "live object exceeds maximum document size".into(),
        ));
    }

    Ok(())
}

async fn collect_instance_live_objects(
    transaction: &mut Box<dyn PluginRepositoryTransaction>,
    instance_id: PluginInstanceId,
) -> Result<Vec<LiveObjectId>, PluginRuntimeError> {
    let mut ids = Vec::new();
    let mut after = None;
    let page_limit = NonZeroU16::new(100).expect("non-zero");

    loop {
        let page = transaction
            .list_live_objects(
                instance_id,
                LiveObjectQuery {
                    kind: None,
                    after,
                    limit: page_limit,
                },
            )
            .await?;

        ids.extend(page.objects.iter().map(|record| record.id));

        match page.next {
            Some(cursor) => after = Some(cursor),
            None => break,
        }
    }

    Ok(ids)
}

async fn direct_child(
    transaction: &mut Box<dyn PluginRepositoryTransaction>,
    caller: PluginInstanceId,
    id: PluginInstanceId,
) -> Result<Option<PluginInstance>, PluginRuntimeError> {
    let Some(instance) = transaction.get_instance(id).await? else {
        return Ok(None);
    };

    if instance.parent != Some(caller) {
        return Ok(None);
    }

    let path = transaction.access(id, AccessScope::Ancestors).await?;

    Ok(
        AuthorizationService::evaluate_access(&path, AccessScope::Ancestors)
            .is_ok()
            .then_some(instance),
    )
}

fn not_found() -> PluginRuntimeError {
    PluginRepositoryError::NotFound.into()
}

#[async_trait]
impl CanopyPluginRuntime for TransactionalPluginRuntime {
    async fn put_object(&self, object: Put) -> Result<Object, PluginRuntimeError> {
        Ok(self
            .transaction
            .lock()
            .await
            .put_object(self.instance_id, object)
            .await?)
    }

    async fn get_object(&self, key: CompositeKey) -> Result<Option<Object>, PluginRuntimeError> {
        Ok(self
            .transaction
            .lock()
            .await
            .get_object(self.instance_id, key)
            .await?)
    }

    async fn query_objects(&self, query: Query) -> Result<ObjectPage, PluginRuntimeError> {
        Ok(self
            .transaction
            .lock()
            .await
            .query_objects(self.instance_id, query)
            .await?)
    }

    async fn delete_object(&self, key: CompositeKey) -> Result<Option<Object>, PluginRuntimeError> {
        Ok(self
            .transaction
            .lock()
            .await
            .delete_object(self.instance_id, key)
            .await?)
    }

    async fn create_instance(
        &self,
        mut instance: NewPluginInstance,
    ) -> Result<PluginInstance, PluginRuntimeError> {
        instance.parent = Some(self.instance_id);

        let mut transaction = self.transaction.lock().await;

        if transaction
            .get_installed_plugin(&instance.plugin)
            .await?
            .is_none()
        {
            return Err(PluginRuntimeError::InvalidArgument(format!(
                "plugin {} is not installed",
                instance.plugin
            )));
        }

        Ok(transaction.create_instance(instance).await?)
    }

    async fn list_children(&self, query: ChildQuery) -> Result<ChildPage, PluginRuntimeError> {
        Ok(self
            .transaction
            .lock()
            .await
            .list_children(self.instance_id, query)
            .await?)
    }

    async fn get_child_instance(
        &self,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRuntimeError> {
        let mut transaction = self.transaction.lock().await;

        direct_child(&mut transaction, self.instance_id, id).await
    }

    async fn delete_child_instance(
        &self,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRuntimeError> {
        let mut transaction = self.transaction.lock().await;

        if direct_child(&mut transaction, self.instance_id, id)
            .await?
            .is_none()
        {
            return Err(not_found());
        }

        let subtree = transaction.access(id, AccessScope::Subtree).await?;

        if AuthorizationService::evaluate_access(&subtree, AccessScope::Subtree).is_err() {
            return Err(not_found());
        }

        let mut deleted_live_ids = Vec::new();

        for node in &subtree {
            deleted_live_ids
                .extend(collect_instance_live_objects(&mut transaction, node.id).await?);
        }

        let deleted = transaction.delete_instance(id).await?;
        drop(transaction);

        if deleted.is_some() && !deleted_live_ids.is_empty() {
            let mut effects = self.pending_live_effects.lock().await;

            for object_id in deleted_live_ids {
                effects.push(PendingLiveEffect::Control {
                    object_id,
                    event: LiveObjectControlEvent::Deleted,
                });
            }
        }

        Ok(deleted)
    }

    async fn update_metadata(
        &self,
        patch: JsonObject,
    ) -> Result<PluginInstance, PluginRuntimeError> {
        Ok(self
            .transaction
            .lock()
            .await
            .update_metadata(self.instance_id, patch)
            .await?)
    }

    async fn update_child_config(
        &self,
        id: PluginInstanceId,
        patch: JsonObject,
    ) -> Result<PluginInstance, PluginRuntimeError> {
        let mut transaction = self.transaction.lock().await;

        if direct_child(&mut transaction, self.instance_id, id)
            .await?
            .is_none()
        {
            return Err(not_found());
        }

        Ok(transaction.update_config(id, patch).await?)
    }

    async fn update_child_access_policy(
        &self,
        id: PluginInstanceId,
        policy: PluginPolicy,
    ) -> Result<PluginInstance, PluginRuntimeError> {
        let mut transaction = self.transaction.lock().await;

        if direct_child(&mut transaction, self.instance_id, id)
            .await?
            .is_none()
        {
            return Err(not_found());
        }

        let updated = transaction.update_access_policy(id, policy).await?;
        let subtree = transaction.access(id, AccessScope::Subtree).await?;
        let mut affected_live_ids = Vec::new();

        for node in &subtree {
            affected_live_ids
                .extend(collect_instance_live_objects(&mut transaction, node.id).await?);
        }

        drop(transaction);

        if !affected_live_ids.is_empty() {
            let mut effects = self.pending_live_effects.lock().await;

            for object_id in affected_live_ids {
                effects.push(PendingLiveEffect::Control {
                    object_id,
                    event: LiveObjectControlEvent::AccessChanged,
                });
            }
        }

        Ok(updated)
    }

    async fn create_agent_session(
        &self,
        session: NewAgentSession,
    ) -> Result<AcpSessionId, PluginRuntimeError> {
        let mut transaction = self.transaction.lock().await;

        let agent = transaction
            .get_user(session.agent_id)
            .await?
            .filter(|user| {
                user.status == UserStatus::Active && matches!(user.details, UserDetails::Agent(_))
            })
            .ok_or_else(|| {
                PluginRuntimeError::InvalidArgument(
                    "agent is not authorized for this plugin instance".into(),
                )
            })?;

        let path = transaction
            .access_for_user(agent.id, self.instance_id, AccessScope::Ancestors)
            .await?;

        AuthorizationService::evaluate_access(&path, AccessScope::Ancestors)?;

        let session_id = AcpSessionId::from(Uuid::new_v4());

        let subscriptions = session
            .subscriptions
            .into_iter()
            .map(|sub| NewAcpSessionSubscription {
                session_id,
                plugin_instance_id: self.instance_id,
                event_name: sub.event_name,
                filter: sub.filter,
            })
            .collect();

        transaction
            .create_acp_session(
                NewAcpSession {
                    id: session_id,
                    agent_user_id: session.agent_id,
                },
                subscriptions,
            )
            .await?;

        drop(transaction);

        self.pending_sessions
            .lock()
            .await
            .push(PendingAgentSession {
                session_id,
                prompt: session.prompt,
                context: session.context,
            });

        Ok(session_id)
    }

    async fn get_user(&self, id: UserId) -> Result<Option<UserProfile>, PluginRuntimeError> {
        let user = self.transaction.lock().await.get_user(id).await?;

        Ok(user.map(Into::into))
    }

    async fn get_users(&self, ids: Vec<UserId>) -> Result<Vec<UserProfile>, PluginRuntimeError> {
        let mut unique = Vec::with_capacity(ids.len());

        for id in ids {
            if !unique.contains(&id) {
                unique.push(id);
            }
        }

        if unique.is_empty() {
            return Ok(Vec::new());
        }

        let mut transaction = self.transaction.lock().await;

        let limit = NonZeroU16::new(u16::try_from(unique.len()).unwrap_or(u16::MAX))
            .expect("unique is non-empty");

        let page = transaction
            .query_users(UserQuery {
                ids: Some(unique),
                membership: None,
                search: None,
                kinds: Vec::new(),
                include_inactive: true,
                after: None,
                limit,
            })
            .await?;

        Ok(page.users.into_iter().map(Into::into).collect())
    }

    async fn list_users(
        &self,
        query: InstanceUserQuery,
    ) -> Result<InstanceUserProfilePage, PluginRuntimeError> {
        let mut transaction = self.transaction.lock().await;
        let policy = transaction.effective_policy(self.instance_id).await?;
        let membership =
            membership_filter_for_policy(policy).map_err(PluginRuntimeError::Engine)?;

        let page = transaction
            .query_users(UserQuery {
                ids: None,
                membership,
                search: query.query,
                kinds: query.kinds,
                include_inactive: query.include_inactive,
                after: query.after,
                limit: query.limit,
            })
            .await?;

        Ok(InstanceUserProfilePage {
            users: page.users.into_iter().map(Into::into).collect(),
            next: page.next,
        })
    }

    async fn describe_plugin(
        &self,
        name: PluginName,
    ) -> Result<Option<PluginApiManifest>, PluginRuntimeError> {
        let Some(installed) = self
            .transaction
            .lock()
            .await
            .get_installed_plugin(&name)
            .await?
        else {
            return Ok(None);
        };

        let Ok(data) = self.describer.describe(&installed.digest).await else {
            return Ok(None);
        };

        if data.validate(self.max_payload_bytes).is_err() {
            return Ok(None);
        }

        Ok(Some((*data.value).clone()))
    }

    async fn list_installed_plugins(
        &self,
    ) -> Result<Vec<InstalledPluginSummary>, PluginRuntimeError> {
        let installed = self
            .transaction
            .lock()
            .await
            .list_installed_plugins()
            .await?;

        let mut summaries: Vec<InstalledPluginSummary> =
            installed.into_iter().map(Into::into).collect();

        summaries.sort_by(|a, b| {
            let label_a = a
                .display_name
                .as_deref()
                .unwrap_or(a.name.as_str())
                .to_ascii_lowercase();
            let label_b = b
                .display_name
                .as_deref()
                .unwrap_or(b.name.as_str())
                .to_ascii_lowercase();

            label_a.cmp(&label_b).then_with(|| a.name.cmp(&b.name))
        });

        Ok(summaries)
    }

    async fn create_live_object(
        &self,
        input: NewLiveObjectInput,
    ) -> Result<LiveObjectRecord, PluginRuntimeError> {
        let initial_bytes = encode_initial_ops(
            &input.initial,
            self.max_live_update_bytes,
            self.max_live_document_bytes,
        )?;

        let created = self
            .transaction
            .lock()
            .await
            .create_live_object(NewLiveObject {
                plugin_instance_id: self.instance_id,
                name: input.name,
                kind: input.kind,
                initial_bytes,
            })
            .await?;

        Ok(created)
    }

    async fn get_or_create_live_object(
        &self,
        input: NewNamedLiveObjectInput,
    ) -> Result<LiveObjectRecord, PluginRuntimeError> {
        let initial_bytes = encode_initial_ops(
            &input.initial,
            self.max_live_update_bytes,
            self.max_live_document_bytes,
        )?;

        let (record, _created) = self
            .transaction
            .lock()
            .await
            .get_or_create_live_object(NewNamedLiveObject {
                plugin_instance_id: self.instance_id,
                name: input.name,
                kind: input.kind,
                initial_bytes,
            })
            .await?;

        Ok(record)
    }

    async fn get_live_object(
        &self,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectRecord>, PluginRuntimeError> {
        let record = self.transaction.lock().await.get_live_object(id).await?;

        Ok(record.filter(|entry| entry.plugin_instance_id == self.instance_id))
    }

    async fn get_live_object_by_name(
        &self,
        name: LiveObjectName,
    ) -> Result<Option<LiveObjectRecord>, PluginRuntimeError> {
        Ok(self
            .transaction
            .lock()
            .await
            .get_live_object_by_name(self.instance_id, &name)
            .await?)
    }

    async fn list_live_objects(
        &self,
        query: LiveObjectQuery,
    ) -> Result<LiveObjectPage, PluginRuntimeError> {
        Ok(self
            .transaction
            .lock()
            .await
            .list_live_objects(self.instance_id, query)
            .await?)
    }

    async fn delete_live_object(
        &self,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectRecord>, PluginRuntimeError> {
        let mut transaction = self.transaction.lock().await;

        let Some(existing) = transaction.get_live_object(id).await? else {
            return Ok(None);
        };

        if existing.plugin_instance_id != self.instance_id {
            return Ok(None);
        }

        let deleted = transaction.delete_live_object(id).await?;
        drop(transaction);

        if deleted.is_some() {
            self.pending_live_effects
                .lock()
                .await
                .push(PendingLiveEffect::Control {
                    object_id: id,
                    event: LiveObjectControlEvent::Deleted,
                });
        }

        Ok(deleted)
    }

    async fn read_live_object(
        &self,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectReadResult>, PluginRuntimeError> {
        let Some(state) = self
            .transaction
            .lock()
            .await
            .load_live_object_state(id)
            .await?
        else {
            return Ok(None);
        };

        if state.record.plugin_instance_id != self.instance_id {
            return Ok(None);
        }

        let doc =
            hydrate_live_doc(&state).map_err(|error| PluginRuntimeError::Engine(error.into()))?;

        Ok(Some(LiveObjectReadResult {
            id,
            seq: state.record.latest_seq,
            value: doc.to_json(),
        }))
    }

    async fn mutate_live_object(
        &self,
        id: LiveObjectId,
        ops: Vec<LiveOp>,
    ) -> Result<LiveObjectMutateResult, PluginRuntimeError> {
        let mut transaction = self.transaction.lock().await;

        let Some(state) = transaction.load_live_object_state(id).await? else {
            return Err(not_found());
        };

        if state.record.plugin_instance_id != self.instance_id {
            return Err(not_found());
        }

        let mut doc =
            hydrate_live_doc(&state).map_err(|error| PluginRuntimeError::Engine(error.into()))?;

        let commit = doc
            .apply_local_ops(&ops, None)
            .map_err(|error| PluginRuntimeError::InvalidArgument(error.to_string()))?;

        if commit.update_bytes.is_empty() {
            return Ok(LiveObjectMutateResult {
                seq: state.record.latest_seq,
                created_tree_nodes: commit.meta.created_tree_nodes,
            });
        }

        validate_update_size(
            commit.update_bytes.len(),
            state.record.byte_size,
            self.max_live_update_bytes,
            self.max_live_document_bytes,
        )?;

        let appended = transaction
            .append_live_object_update(id, commit.update_bytes.clone())
            .await?;

        drop(transaction);

        self.pending_live_effects
            .lock()
            .await
            .push(PendingLiveEffect::Update {
                object_id: id,
                seq: appended.seq,
                update_bytes: commit.update_bytes,
            });

        Ok(LiveObjectMutateResult {
            seq: appended.seq,
            created_tree_nodes: commit.meta.created_tree_nodes,
        })
    }
}

#[cfg(test)]
mod tests {
    use canopy_protocol::PluginName;
    use canopy_server_repositories::plugin::{
        AccessMode, InstanceAccess, MockPluginRepositoryTransaction,
    };
    use chrono::Utc;
    use uuid::Uuid;

    use super::*;

    fn sample_instance(id: PluginInstanceId, parent: Option<PluginInstanceId>) -> PluginInstance {
        let now = Utc::now();

        PluginInstance {
            id,
            plugin: PluginName::new("@example/plugin").unwrap(),
            parent,
            config: JsonObject::new(),
            metadata: JsonObject::new(),
            created_at: now,
            updated_at: now,
            created_by: Uuid::from_u128(5).into(),
            updated_by: Uuid::from_u128(5).into(),
        }
    }

    #[tokio::test]
    async fn direct_child_and_not_found_enforce_parent_scope() {
        let caller: PluginInstanceId = Uuid::from_u128(10).into();
        let child: PluginInstanceId = Uuid::from_u128(11).into();
        let stranger: PluginInstanceId = Uuid::from_u128(12).into();

        let child_instance = sample_instance(child, Some(caller));
        let stranger_instance = sample_instance(stranger, Some(Uuid::from_u128(99).into()));

        let mut tx = MockPluginRepositoryTransaction::new();

        tx.expect_access().returning(|id, _| {
            Ok(vec![InstanceAccess {
                id,
                mode: AccessMode::Public,
                member: false,
            }])
        });

        tx.expect_get_instance().returning(move |id| {
            if id == child {
                Ok(Some(child_instance.clone()))
            } else if id == stranger {
                Ok(Some(stranger_instance.clone()))
            } else {
                Ok(None)
            }
        });

        let runtime = TransactionalPluginRuntime::new(
            caller,
            Box::new(tx),
            Arc::new(crate::rpc::MockPluginDescriber::new()),
            64 * 1024,
            crate::live::DEFAULT_MAX_UPDATE_BYTES,
            crate::live::DEFAULT_MAX_DOCUMENT_BYTES,
        );

        let direct = runtime.get_child_instance(child).await.unwrap();

        assert_eq!(direct.map(|instance| instance.id), Some(child));

        assert!(
            runtime
                .get_child_instance(stranger)
                .await
                .unwrap()
                .is_none()
        );

        assert!(matches!(
            not_found(),
            PluginRuntimeError::InvalidArgument(_)
        ));
    }

    #[tokio::test]
    async fn live_object_operations_enforce_instance_isolation_and_limits() {
        use canopy_live_crdt::{ContainerAddress, ContainerKind};
        use canopy_protocol::LiveObjectKind;
        use canopy_server_repositories::live_object::{LiveObjectState, LiveObjectUpdateRecord};

        let caller: PluginInstanceId = Uuid::from_u128(10).into();
        let other: PluginInstanceId = Uuid::from_u128(20).into();
        let owned_id: LiveObjectId = Uuid::from_u128(30).into();
        let foreign_id: LiveObjectId = Uuid::from_u128(31).into();
        let now = Utc::now();

        let owned_record = LiveObjectRecord {
            id: owned_id,
            plugin_instance_id: caller,
            name: None,
            kind: LiveObjectKind::new("doc.v1").unwrap(),
            snapshot_seq: 0,
            latest_seq: 0,
            byte_size: 0,
            created_at: now,
            updated_at: now,
            created_by: Uuid::from_u128(5).into(),
            updated_by: Uuid::from_u128(5).into(),
        };

        let foreign_record = LiveObjectRecord {
            id: foreign_id,
            plugin_instance_id: other,
            ..owned_record.clone()
        };

        let mut tx = MockPluginRepositoryTransaction::new();

        let owned_for_get = owned_record.clone();
        let foreign_for_get = foreign_record.clone();

        tx.expect_get_live_object().returning(move |id| {
            if id == owned_id {
                Ok(Some(owned_for_get.clone()))
            } else if id == foreign_id {
                Ok(Some(foreign_for_get.clone()))
            } else {
                Ok(None)
            }
        });

        let owned_for_state = owned_record.clone();
        let foreign_for_state = foreign_record.clone();

        tx.expect_load_live_object_state().returning(move |id| {
            if id == owned_id {
                Ok(Some(LiveObjectState {
                    record: owned_for_state.clone(),
                    snapshot: None,
                    updates: Vec::new(),
                }))
            } else if id == foreign_id {
                Ok(Some(LiveObjectState {
                    record: foreign_for_state.clone(),
                    snapshot: None,
                    updates: Vec::new(),
                }))
            } else {
                Ok(None)
            }
        });

        tx.expect_append_live_object_update()
            .once()
            .returning(move |_, bytes| {
                Ok(LiveObjectUpdateRecord {
                    seq: 1,
                    author_id: Uuid::from_u128(5).into(),
                    update_bytes: bytes,
                    created_at: now,
                })
            });

        let runtime = TransactionalPluginRuntime::new(
            caller,
            Box::new(tx),
            Arc::new(crate::rpc::MockPluginDescriber::new()),
            64 * 1024,
            256,
            512,
        );

        assert!(runtime.get_live_object(foreign_id).await.unwrap().is_none());
        assert!(
            runtime
                .read_live_object(foreign_id)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            runtime
                .delete_live_object(foreign_id)
                .await
                .unwrap()
                .is_none()
        );

        assert!(matches!(
            runtime
                .mutate_live_object(
                    foreign_id,
                    vec![LiveOp::MapSet {
                        target: ContainerAddress::root("meta", ContainerKind::Map),
                        key: "title".into(),
                        value: "x".into(),
                    }],
                )
                .await,
            Err(PluginRuntimeError::InvalidArgument(_))
        ));

        // Oversized update is rejected before persisting.
        let oversized = runtime
            .mutate_live_object(
                owned_id,
                vec![LiveOp::MapSet {
                    target: ContainerAddress::root("meta", ContainerKind::Map),
                    key: "big".into(),
                    value: "x".repeat(400).into(),
                }],
            )
            .await;

        assert!(matches!(
            oversized,
            Err(PluginRuntimeError::InvalidArgument(_))
        ));

        // Valid update queues one PendingLiveEffect::Update.
        let mutated = runtime
            .mutate_live_object(
                owned_id,
                vec![LiveOp::MapSet {
                    target: ContainerAddress::root("meta", ContainerKind::Map),
                    key: "title".into(),
                    value: "ok".into(),
                }],
            )
            .await
            .unwrap();

        assert_eq!(mutated.seq, 1);

        let (_tx, _sessions, effects) = runtime.into_parts();

        assert_eq!(effects.len(), 1);
        assert!(matches!(
            effects[0],
            PendingLiveEffect::Update {
                object_id,
                seq: 1,
                ..
            } if object_id == owned_id
        ));
    }

    #[tokio::test]
    async fn delete_and_access_update_on_child_instance_queue_live_object_controls() {
        let caller: PluginInstanceId = Uuid::from_u128(10).into();
        let child: PluginInstanceId = Uuid::from_u128(11).into();
        let live_id: LiveObjectId = Uuid::from_u128(40).into();
        let child_instance = sample_instance(child, Some(caller));
        let now = Utc::now();

        let live_record = LiveObjectRecord {
            id: live_id,
            plugin_instance_id: child,
            name: None,
            kind: canopy_protocol::LiveObjectKind::new("doc.v1").unwrap(),
            snapshot_seq: 0,
            latest_seq: 0,
            byte_size: 0,
            created_at: now,
            updated_at: now,
            created_by: Uuid::from_u128(5).into(),
            updated_by: Uuid::from_u128(5).into(),
        };

        let mut tx = MockPluginRepositoryTransaction::new();
        let child_for_get = child_instance.clone();
        let child_for_update = child_instance.clone();
        let child_for_delete = child_instance.clone();

        tx.expect_get_instance()
            .returning(move |_| Ok(Some(child_for_get.clone())));

        tx.expect_access().returning(|id, _| {
            Ok(vec![InstanceAccess {
                id,
                mode: AccessMode::Public,
                member: false,
            }])
        });

        tx.expect_update_access_policy()
            .once()
            .returning(move |_, _| Ok(child_for_update.clone()));

        tx.expect_delete_instance()
            .once()
            .returning(move |_| Ok(Some(child_for_delete.clone())));

        tx.expect_list_live_objects().returning(move |_, _| {
            Ok(LiveObjectPage {
                objects: vec![live_record.clone()],
                next: None,
            })
        });

        let runtime = TransactionalPluginRuntime::new(
            caller,
            Box::new(tx),
            Arc::new(crate::rpc::MockPluginDescriber::new()),
            64 * 1024,
            crate::live::DEFAULT_MAX_UPDATE_BYTES,
            crate::live::DEFAULT_MAX_DOCUMENT_BYTES,
        );

        runtime
            .update_child_access_policy(child, PluginPolicy::Public)
            .await
            .unwrap();

        runtime.delete_child_instance(child).await.unwrap();

        let (_tx, _sessions, effects) = runtime.into_parts();

        assert_eq!(effects.len(), 2);

        assert!(matches!(
            effects[0],
            PendingLiveEffect::Control {
                object_id,
                event: LiveObjectControlEvent::AccessChanged,
            } if object_id == live_id
        ));

        assert!(matches!(
            effects[1],
            PendingLiveEffect::Control {
                object_id,
                event: LiveObjectControlEvent::Deleted,
            } if object_id == live_id
        ));
    }

    #[tokio::test]
    async fn list_installed_plugins_sorts_by_display_name_then_package_name() {
        use canopy_protocol::PluginDigest;
        use canopy_server_repositories::plugin::InstalledPlugin;

        let caller: PluginInstanceId = Uuid::from_u128(10).into();
        let actor = UserId::from(Uuid::from_u128(5));
        let now = Utc::now();

        let installed = vec![
            InstalledPlugin {
                name: "@canopy/plugin-todo".parse().unwrap(),
                version: "1.10.0".parse().unwrap(),
                display_name: Some("Todo List".into()),
                description: Some("Tasks".into()),
                config_schema: None,
                digest: PluginDigest::new("2".repeat(64)).unwrap(),
                installed_at: now,
                installed_by: actor,
            },
            InstalledPlugin {
                name: "@canopy/plugin-chat".parse().unwrap(),
                version: "1.2.0".parse().unwrap(),
                display_name: Some("Channel".into()),
                description: Some("Chat".into()),
                config_schema: None,
                digest: PluginDigest::new("3".repeat(64)).unwrap(),
                installed_at: now,
                installed_by: actor,
            },
        ];

        let mut tx = MockPluginRepositoryTransaction::new();

        tx.expect_list_installed_plugins()
            .once()
            .returning(move || Ok(installed.clone()));

        let runtime = TransactionalPluginRuntime::new(
            caller,
            Box::new(tx),
            Arc::new(crate::rpc::MockPluginDescriber::new()),
            64 * 1024,
            crate::live::DEFAULT_MAX_UPDATE_BYTES,
            crate::live::DEFAULT_MAX_DOCUMENT_BYTES,
        );

        let list = runtime.list_installed_plugins().await.unwrap();

        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name.as_str(), "@canopy/plugin-chat");
        assert_eq!(list[1].name.as_str(), "@canopy/plugin-todo");
        assert_eq!(list[1].version.as_str(), "1.10.0");
        assert_eq!(list[1].description.as_deref(), Some("Tasks"));
    }

    #[tokio::test]
    async fn create_instance_rejects_uninstalled_plugin() {
        let caller: PluginInstanceId = Uuid::from_u128(10).into();
        let mut tx = MockPluginRepositoryTransaction::new();

        tx.expect_get_installed_plugin()
            .once()
            .returning(|_| Ok(None));

        tx.expect_create_instance().never();

        let runtime = TransactionalPluginRuntime::new(
            caller,
            Box::new(tx),
            Arc::new(crate::rpc::MockPluginDescriber::new()),
            64 * 1024,
            crate::live::DEFAULT_MAX_UPDATE_BYTES,
            crate::live::DEFAULT_MAX_DOCUMENT_BYTES,
        );

        let err = runtime
            .create_instance(NewPluginInstance {
                plugin: "@canopy/plugin-missing".parse().unwrap(),
                parent: None,
                config: JsonObject::new(),
                metadata: JsonObject::new(),
            })
            .await
            .unwrap_err();

        assert!(matches!(err, PluginRuntimeError::InvalidArgument(_)));
    }
}
