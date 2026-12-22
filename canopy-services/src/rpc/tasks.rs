use std::sync::Arc;

use async_trait::async_trait;
use canopy_protocol::{PluginInstanceId, PluginPolicy, UserId};
use canopy_server_event_bus::{Event, EventBus, EventBusMessage, EventSource};
use canopy_server_repositories::task::TaskRepository;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Notify;

use crate::{
    acp::{
        AcpService,
        tasks::{AcpPromptTask, map_acp_error},
    },
    tasks::{Task, TaskContext, TaskError, TaskHandler, into_new_task},
};

/// Committed plugin event awaiting event-bus publication and ACP subscription fan-out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginEventTask {
    pub instance_id: PluginInstanceId,
    pub triggered_by: UserId,
    pub name: String,
    pub payload: Value,
    pub access: PluginPolicy,
}

impl Task for PluginEventTask {
    const KIND: &'static str = "plugin_event";
}

/// Publishes a committed plugin event to the [`EventBus`] and fans out matching ACP prompts.
pub struct PluginEventHandler {
    events: Arc<dyn EventBus>,
    acp: Arc<AcpService>,
    tasks: Arc<dyn TaskRepository>,
    wakeup: Option<Arc<Notify>>,
}

impl PluginEventHandler {
    pub fn new(
        events: Arc<dyn EventBus>,
        acp: Arc<AcpService>,
        tasks: Arc<dyn TaskRepository>,
        wakeup: Option<Arc<Notify>>,
    ) -> Self {
        Self {
            events,
            acp,
            tasks,
            wakeup,
        }
    }
}

#[async_trait]
impl TaskHandler<PluginEventTask> for PluginEventHandler {
    async fn handle(&self, ctx: TaskContext, task: PluginEventTask) -> Result<(), TaskError> {
        let tenant_id = ctx.tenant_id;

        let source = EventSource::PluginInstance {
            instance_id: task.instance_id,
        };

        let published = EventBusMessage {
            event: Event {
                name: task.name.clone(),
                source,
                payload: task.payload.clone(),
            },
            access: task.access.clone(),
        };

        self.events
            .publish(tenant_id, published)
            .await
            .map_err(|error| TaskError::Retryable(error.into()))?;

        let matches = self
            .acp
            .matching_event_prompts(
                tenant_id,
                task.instance_id,
                task.triggered_by,
                &task.name,
                &task.payload,
                &task.access,
            )
            .await
            .map_err(map_acp_error)?;

        if !matches.is_empty() {
            let now = Utc::now();
            let mut new_tasks = Vec::with_capacity(matches.len());

            for (session_id, prompt) in matches {
                let prompt_task = AcpPromptTask {
                    session_id,
                    triggered_by: task.triggered_by,
                    prompt,
                };

                let mut new_task = into_new_task(tenant_id, &prompt_task, now)
                    .map_err(|error| TaskError::Permanent(error.into()))?;

                new_task.dedupe_key = Some(format!("plugin_event:{}:session:{session_id}", ctx.id));

                new_tasks.push(new_task);
            }

            self.tasks
                .enqueue(new_tasks)
                .await
                .map_err(|error| TaskError::Retryable(error.into()))?;

            if let Some(notify) = &self.wakeup {
                notify.notify_one();
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use canopy_protocol::TenantId;
    use serde_json::json;
    use uuid::Uuid;

    use crate::tasks::DEFAULT_TASK_MAX_ATTEMPTS;

    use super::*;

    #[test]
    fn plugin_event_task_round_trips_through_new_task() {
        let tenant_id = TenantId::from(Uuid::from_u128(1));
        let instance_id = PluginInstanceId::from(Uuid::from_u128(2));
        let user_id = UserId::from(Uuid::from_u128(3));
        let now = Utc::now();

        let event = PluginEventTask {
            instance_id,
            triggered_by: user_id,
            name: "item.created".into(),
            payload: json!({ "id": 1 }),
            access: PluginPolicy::Public,
        };

        let new_task = into_new_task(tenant_id, &event, now).unwrap();

        assert_eq!(new_task.kind, "plugin_event");
        assert_eq!(new_task.ordering_key, None);
        assert_eq!(new_task.max_attempts, DEFAULT_TASK_MAX_ATTEMPTS);

        assert_eq!(
            serde_json::from_value::<PluginEventTask>(new_task.payload).unwrap(),
            event,
        );
    }
}
