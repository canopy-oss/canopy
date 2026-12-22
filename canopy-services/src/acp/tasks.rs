use std::sync::Arc;

use async_trait::async_trait;
use canopy_protocol::{AcpSessionId, UserId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::tasks::{Task, TaskContext, TaskError, TaskHandler};

use super::{AcpService, AcpServiceError};

pub(crate) fn map_acp_error(error: AcpServiceError) -> TaskError {
    match error {
        AcpServiceError::NotFound
        | AcpServiceError::Forbidden
        | AcpServiceError::InsufficientScope(_)
        | AcpServiceError::InvalidAgentTransport(_)
        | AcpServiceError::Conflict => TaskError::Permanent(error.into()),
        AcpServiceError::Transport(_) | AcpServiceError::Internal(_) => {
            TaskError::Retryable(error.into())
        }
    }
}

/// Returns the FIFO ordering key for tasks scoped to a single ACP session.
pub fn acp_session_ordering_key(session_id: AcpSessionId) -> String {
    format!("acp_session:{session_id}")
}

/// Durable request to start an ACP agent session with its initial prompt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpStartSessionTask {
    pub session_id: AcpSessionId,
    pub triggered_by: UserId,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Value>,
}

impl Task for AcpStartSessionTask {
    const KIND: &'static str = "acp_start_session";

    fn ordering_key(&self) -> Option<String> {
        Some(acp_session_ordering_key(self.session_id))
    }
}

/// Executes a durable [`AcpStartSessionTask`] via [`AcpService`].
pub struct AcpStartSessionHandler {
    acp: Arc<AcpService>,
}

impl AcpStartSessionHandler {
    pub fn new(acp: Arc<AcpService>) -> Self {
        Self { acp }
    }
}

#[async_trait]
impl TaskHandler<AcpStartSessionTask> for AcpStartSessionHandler {
    async fn handle(&self, ctx: TaskContext, task: AcpStartSessionTask) -> Result<(), TaskError> {
        self.acp
            .execute_start_session(
                ctx.tenant_id,
                task.session_id,
                task.triggered_by,
                &task.prompt,
                task.context.as_ref(),
            )
            .await
            .map_err(map_acp_error)
    }

    async fn on_exhausted(&self, ctx: TaskContext, task: AcpStartSessionTask) {
        self.acp
            .mark_session_failed(ctx.tenant_id, task.session_id)
            .await;
    }
}

/// Durable request to deliver a prompt to an existing ACP agent session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpPromptTask {
    pub session_id: AcpSessionId,
    pub triggered_by: UserId,
    pub prompt: String,
}

impl Task for AcpPromptTask {
    const KIND: &'static str = "acp_prompt";

    fn ordering_key(&self) -> Option<String> {
        Some(acp_session_ordering_key(self.session_id))
    }
}

/// Executes a durable [`AcpPromptTask`] via [`AcpService`].
pub struct AcpPromptHandler {
    acp: Arc<AcpService>,
}

impl AcpPromptHandler {
    pub fn new(acp: Arc<AcpService>) -> Self {
        Self { acp }
    }
}

#[async_trait]
impl TaskHandler<AcpPromptTask> for AcpPromptHandler {
    async fn handle(&self, ctx: TaskContext, task: AcpPromptTask) -> Result<(), TaskError> {
        self.acp
            .execute_prompt(
                ctx.tenant_id,
                task.session_id,
                task.triggered_by,
                &task.prompt,
            )
            .await
            .map_err(map_acp_error)
    }
}

#[cfg(test)]
mod tests {
    use canopy_protocol::TenantId;
    use chrono::Utc;
    use serde_json::json;
    use uuid::Uuid;

    use crate::tasks::into_new_task;

    use super::*;

    #[test]
    fn acp_tasks_share_session_ordering_key_and_round_trip() {
        let tenant_id = TenantId::from(Uuid::from_u128(1));
        let user_id = UserId::from(Uuid::from_u128(3));
        let session_id = AcpSessionId::from(Uuid::from_u128(4));
        let now = Utc::now();

        let start = AcpStartSessionTask {
            session_id,
            triggered_by: user_id,
            prompt: "hello".into(),
            context: Some(json!({ "source": "rpc" })),
        };

        let start_task = into_new_task(tenant_id, &start, now).unwrap();

        assert_eq!(start_task.kind, "acp_start_session");
        assert_eq!(
            start_task.ordering_key.as_deref(),
            Some(acp_session_ordering_key(session_id).as_str()),
        );

        assert_eq!(
            serde_json::from_value::<AcpStartSessionTask>(start_task.payload).unwrap(),
            start,
        );

        let prompt = AcpPromptTask {
            session_id,
            triggered_by: user_id,
            prompt: "follow up".into(),
        };

        let prompt_task = into_new_task(tenant_id, &prompt, now).unwrap();

        assert_eq!(prompt_task.kind, "acp_prompt");
        assert_eq!(prompt_task.ordering_key, start_task.ordering_key);

        assert_eq!(
            serde_json::from_value::<AcpPromptTask>(prompt_task.payload).unwrap(),
            prompt,
        );
    }
}
