use std::{collections::BTreeSet, sync::Arc};

use canopy_protocol::{
    AcpSessionId, AcpSubscriptionId, ApiScope, JsonObject, McpScope, PluginInstanceId,
    PluginPolicy, Scope, TenantId, UserId,
};
use canopy_server_repositories::{
    acp_session::{
        AcpSessionRepository, AcpSessionState, AcpSessionSubscriptionFilter,
        NewAcpSessionSubscription,
    },
    users::{
        AgentDetails, NewUser, User, UserDetails, UserDetailsPatch, UserKind, UserPatch,
        UserRepository, UserStatus,
    },
};
use chrono::{Duration as ChronoDuration, Utc};

use crate::{
    authn::AuthenticatedPrincipal,
    user::{ApiTokenName, CreateApiToken},
};

use super::{
    AcpAuthorizer, AcpClient, AcpClientError, AcpEndpoint, AcpEventSubscription, AcpServiceConfig,
    AcpServiceError, AcpSessionSummary, AcpSubscriptionSummary, AcpTokenIssuer, Agent,
    AgentEventStream, AgentTransport, ContentBlock, CreateAgent, HttpHeader, McpServer,
    McpServerHttp, SessionId, SessionUpdate, UpdateAgent,
};

/// Manages ACP agent sessions, event subscriptions, and Admin/Owner transcript observability.
pub struct AcpService {
    client: Arc<dyn AcpClient>,
    sessions: Arc<dyn AcpSessionRepository>,
    users: Arc<dyn UserRepository>,
    token_issuer: Arc<dyn AcpTokenIssuer>,
    authorizer: Arc<dyn AcpAuthorizer>,
    config: AcpServiceConfig,
}

impl AcpService {
    pub fn new(
        client: Arc<dyn AcpClient>,
        sessions: Arc<dyn AcpSessionRepository>,
        users: Arc<dyn UserRepository>,
        token_issuer: Arc<dyn AcpTokenIssuer>,
        authorizer: Arc<dyn AcpAuthorizer>,
        config: AcpServiceConfig,
    ) -> Self {
        Self {
            client,
            sessions,
            users,
            token_issuer,
            authorizer,
            config,
        }
    }

    async fn require_owned_agent_session(
        &self,
        principal: &AuthenticatedPrincipal,
    ) -> Result<AcpSessionId, AcpServiceError> {
        let session_id = principal
            .acp_session_id()
            .ok_or(AcpServiceError::Forbidden)?;

        let session = self
            .sessions
            .get(principal.tenant_id, session_id)
            .await?
            .ok_or(AcpServiceError::NotFound)?;

        if session.agent_user_id != principal.user_id {
            return Err(AcpServiceError::Forbidden);
        }

        Ok(session_id)
    }

    async fn load_agent_profile(
        &self,
        tenant_id: TenantId,
        agent_id: UserId,
    ) -> Result<Option<(User, Option<String>, AgentTransport)>, AcpServiceError> {
        let Some(user) = self.users.get(tenant_id, agent_id).await? else {
            return Ok(None);
        };

        let UserDetails::Agent(details) = user.details.clone() else {
            return Ok(None);
        };

        let transport = AgentTransport::try_from(details.transport)?;

        self.config.transport_policy.validate(&transport)?;

        Ok(Some((user, details.system_prompt, transport)))
    }

    async fn mint_mcp_server(
        &self,
        tenant_id: TenantId,
        triggered_by: UserId,
        agent: &User,
        transport: &AgentTransport,
        session_id: AcpSessionId,
    ) -> Result<McpServer, AcpServiceError> {
        let ttl = ChronoDuration::from_std(transport.mcp_token_ttl())
            .map_err(|error| AcpServiceError::Internal(error.into()))?;

        let expires_at = Utc::now() + ttl;

        let name = ApiTokenName::try_from(format!("acp-{session_id}"))
            .map_err(|error| AcpServiceError::Internal(error.into()))?;

        let issued = self
            .token_issuer
            .issue_agent_token(
                tenant_id,
                agent,
                Some(triggered_by),
                session_id,
                CreateApiToken {
                    name,
                    scopes: BTreeSet::from([Scope::Mcp(McpScope::Access)]),
                    expires_at: Some(expires_at),
                },
            )
            .await?;

        Ok(McpServer::Http(
            McpServerHttp::new("canopy", self.config.mcp_endpoint_url()).headers(vec![
                HttpHeader::new("Authorization", format!("Bearer {}", issued.token.as_str())),
            ]),
        ))
    }

    async fn resolve_admin_ready_session(
        &self,
        principal: &AuthenticatedPrincipal,
        session_id: AcpSessionId,
    ) -> Result<(String, AgentTransport), AcpServiceError> {
        self.authorizer
            .authorize_tenant_manager(principal, ApiScope::AdminRead)
            .await?;

        let session = self
            .sessions
            .get(principal.tenant_id, session_id)
            .await?
            .ok_or(AcpServiceError::NotFound)?;

        let AcpSessionState::Ready { remote_session_id } = session.state else {
            return Err(AcpServiceError::NotFound);
        };

        let (_, _, transport) = self
            .load_agent_profile(principal.tenant_id, session.agent_user_id)
            .await?
            .ok_or(AcpServiceError::NotFound)?;

        Ok((remote_session_id, transport))
    }

    async fn load_agent(
        &self,
        principal: &AuthenticatedPrincipal,
        id: UserId,
    ) -> Result<User, AcpServiceError> {
        let user = self
            .users
            .get(principal.tenant_id, id)
            .await?
            .filter(|user| matches!(user.details, UserDetails::Agent(_)))
            .ok_or(AcpServiceError::NotFound)?;

        Ok(user)
    }

    /// Creates a new active agent user in the caller's tenant.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id)
    )]
    pub async fn create_agent(
        &self,
        principal: &AuthenticatedPrincipal,
        request: CreateAgent,
    ) -> Result<Agent, AcpServiceError> {
        self.authorizer
            .authorize_tenant_manager(principal, ApiScope::AdminWrite)
            .await?;

        self.config.transport_policy.validate(&request.transport)?;

        let new_agent = NewUser {
            display_name: request.display_name.into(),
            role: request.role.into(),
            details: UserDetails::Agent(AgentDetails {
                description: request.description.map(Into::into),
                system_prompt: request.system_prompt.map(Into::into),
                transport: request.transport.into(),
                created_by: Some(principal.user_id),
            }),
        };

        let created = self.users.create(principal.tenant_id, new_agent).await?;

        tracing::info!(
            tenant_id = %principal.tenant_id,
            agent_id = %created.id,
            "created agent"
        );

        created.try_into().map_err(AcpServiceError::Internal)
    }

    /// Lists all agent users in the caller's tenant.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id)
    )]
    pub async fn list_agents(
        &self,
        principal: &AuthenticatedPrincipal,
    ) -> Result<Vec<Agent>, AcpServiceError> {
        self.authorizer
            .authorize_tenant_manager(principal, ApiScope::AdminRead)
            .await?;

        let rows = self
            .users
            .list(principal.tenant_id, Some(UserKind::Agent))
            .await?;

        rows.into_iter()
            .map(TryInto::try_into)
            .collect::<anyhow::Result<Vec<_>>>()
            .map_err(AcpServiceError::Internal)
    }

    /// Reads one agent user in the caller's tenant.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, agent_id = %id)
    )]
    pub async fn get_agent(
        &self,
        principal: &AuthenticatedPrincipal,
        id: UserId,
    ) -> Result<Agent, AcpServiceError> {
        self.authorizer
            .authorize_tenant_manager(principal, ApiScope::AdminRead)
            .await?;

        let user = self.load_agent(principal, id).await?;

        user.try_into().map_err(AcpServiceError::Internal)
    }

    /// Updates mutable fields on an agent user in the caller's tenant.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, agent_id = %id)
    )]
    pub async fn update_agent(
        &self,
        principal: &AuthenticatedPrincipal,
        id: UserId,
        update: UpdateAgent,
    ) -> Result<Agent, AcpServiceError> {
        self.authorizer
            .authorize_tenant_manager(principal, ApiScope::AdminWrite)
            .await?;

        if let Some(transport) = &update.transport {
            self.config.transport_policy.validate(transport)?;
        }

        self.load_agent(principal, id).await?;

        let description = update.description.map(|value| value.map(Into::into));
        let system_prompt = update.system_prompt.map(|value| value.map(Into::into));
        let transport = update.transport.map(Into::into);

        let details = if description.is_some() || system_prompt.is_some() || transport.is_some() {
            Some(UserDetailsPatch::Agent {
                description,
                system_prompt,
                transport,
            })
        } else {
            None
        };

        let patch = UserPatch {
            display_name: update.display_name.map(Into::into),
            role: update.role.map(Into::into),
            status: update.status,
            details,
        };

        let updated = self.users.update(principal.tenant_id, id, patch).await?;

        updated.try_into().map_err(AcpServiceError::Internal)
    }

    /// Deletes an agent user and cascades its tokens, sessions, and memberships.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, agent_id = %id)
    )]
    pub async fn delete_agent(
        &self,
        principal: &AuthenticatedPrincipal,
        id: UserId,
    ) -> Result<(), AcpServiceError> {
        self.authorizer
            .authorize_tenant_manager(principal, ApiScope::AdminWrite)
            .await?;

        self.load_agent(principal, id).await?;

        self.users
            .delete(principal.tenant_id, id)
            .await?
            .ok_or(AcpServiceError::NotFound)?;

        tracing::info!(
            tenant_id = %principal.tenant_id,
            agent_id = %id,
            "deleted agent"
        );

        Ok(())
    }

    /// Lists all ACP sessions for `agent_id` (Admin/Owner only).
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, %agent_id)
    )]
    pub async fn list_sessions(
        &self,
        principal: &AuthenticatedPrincipal,
        agent_id: UserId,
    ) -> Result<Vec<AcpSessionSummary>, AcpServiceError> {
        self.authorizer
            .authorize_tenant_manager(principal, ApiScope::AdminRead)
            .await?;

        self.load_agent_profile(principal.tenant_id, agent_id)
            .await?
            .ok_or(AcpServiceError::NotFound)?;

        let rows = self
            .sessions
            .list(principal.tenant_id, Some(agent_id))
            .await?;

        Ok(rows.into_iter().map(Into::into).collect())
    }

    /// Loads the current transcript snapshot for an ACP session (Admin/Owner only).
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, %session_id)
    )]
    pub async fn get_transcript(
        &self,
        principal: &AuthenticatedPrincipal,
        session_id: AcpSessionId,
    ) -> Result<Vec<SessionUpdate>, AcpServiceError> {
        let (remote_session_id, transport) = self
            .resolve_admin_ready_session(principal, session_id)
            .await?;

        let endpoint = AcpEndpoint::from(&transport);
        let remote_id = SessionId::new(remote_session_id);

        Ok(self.client.get_transcript(&endpoint, &remote_id).await?)
    }

    /// Opens a live stream of transcript updates for an ACP session (Admin/Owner only).
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, %session_id)
    )]
    pub async fn stream_transcript(
        &self,
        principal: &AuthenticatedPrincipal,
        session_id: AcpSessionId,
    ) -> Result<AgentEventStream, AcpServiceError> {
        let (remote_session_id, transport) = self
            .resolve_admin_ready_session(principal, session_id)
            .await?;

        let endpoint = AcpEndpoint::from(&transport);
        let remote_id = SessionId::new(remote_session_id);

        Ok(self.client.stream_session(&endpoint, &remote_id).await?)
    }

    /// Cancels an active ACP session turn and clears all of its event subscriptions (Admin/Owner only).
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, %session_id)
    )]
    pub async fn cancel_session(
        &self,
        principal: &AuthenticatedPrincipal,
        session_id: AcpSessionId,
    ) -> Result<(), AcpServiceError> {
        self.authorizer
            .authorize_tenant_manager(principal, ApiScope::AdminWrite)
            .await?;

        let session = self
            .sessions
            .get(principal.tenant_id, session_id)
            .await?
            .ok_or(AcpServiceError::NotFound)?;

        self.sessions
            .delete_subscriptions(principal.tenant_id, session_id, None)
            .await?;

        if let AcpSessionState::Ready { remote_session_id } = session.state
            && let Some((_, _, transport)) = self
                .load_agent_profile(principal.tenant_id, session.agent_user_id)
                .await?
        {
            let endpoint = AcpEndpoint::from(&transport);
            let remote_id = SessionId::new(remote_session_id);

            self.client.cancel(&endpoint, &remote_id).await?;
        }

        Ok(())
    }

    /// Registers an event subscription for the caller's active ACP agent session.
    #[tracing::instrument(
        skip_all,
        fields(
            tenant_id = %principal.tenant_id,
            user_id = %principal.user_id,
            instance_id = %plugin_instance_id,
            event_name = subscription.event_name.as_deref(),
        )
    )]
    pub async fn subscribe_events(
        &self,
        principal: &AuthenticatedPrincipal,
        plugin_instance_id: PluginInstanceId,
        subscription: AcpEventSubscription,
    ) -> Result<AcpSubscriptionSummary, AcpServiceError> {
        let session_id = self.require_owned_agent_session(principal).await?;

        self.authorizer
            .authorize_plugin_instance(principal.tenant_id, principal.user_id, plugin_instance_id)
            .await?;

        let created = self
            .sessions
            .create_subscription(
                principal.tenant_id,
                NewAcpSessionSubscription {
                    session_id,
                    plugin_instance_id,
                    event_name: subscription.event_name,
                    filter: subscription.filter,
                },
            )
            .await?;

        Ok(created.into())
    }

    /// Lists active event subscriptions for the caller's active ACP agent session, optionally filtered by `plugin_instance_id`.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id)
    )]
    pub async fn list_subscriptions(
        &self,
        principal: &AuthenticatedPrincipal,
        plugin_instance_id: Option<PluginInstanceId>,
    ) -> Result<Vec<AcpSubscriptionSummary>, AcpServiceError> {
        let session_id = self.require_owned_agent_session(principal).await?;

        let rows = self
            .sessions
            .list_subscriptions(
                principal.tenant_id,
                AcpSessionSubscriptionFilter {
                    session_id: Some(session_id),
                    plugin_instance_id,
                    event_name: None,
                },
            )
            .await?;

        Ok(rows.into_iter().map(Into::into).collect())
    }

    /// Removes one event subscription owned by the caller's active ACP agent session.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, %subscription_id)
    )]
    pub async fn unsubscribe_events(
        &self,
        principal: &AuthenticatedPrincipal,
        subscription_id: AcpSubscriptionId,
    ) -> Result<bool, AcpServiceError> {
        let session_id = self.require_owned_agent_session(principal).await?;

        Ok(self
            .sessions
            .delete_subscriptions(principal.tenant_id, session_id, Some(subscription_id))
            .await?
            > 0)
    }

    /// Starts an ACP session (creating the remote session if needed) and sends its initial prompt.
    #[tracing::instrument(
        skip_all,
        fields(%tenant_id, %session_id, %triggered_by)
    )]
    pub async fn execute_start_session(
        &self,
        tenant_id: TenantId,
        session_id: AcpSessionId,
        triggered_by: UserId,
        prompt: &str,
        context: Option<&serde_json::Value>,
    ) -> Result<(), AcpServiceError> {
        let session = self
            .sessions
            .get(tenant_id, session_id)
            .await?
            .ok_or(AcpServiceError::NotFound)?;

        if matches!(session.state, AcpSessionState::Failed) {
            return Err(AcpServiceError::NotFound);
        }

        let (agent, system_prompt, transport) = self
            .load_agent_profile(tenant_id, session.agent_user_id)
            .await?
            .ok_or(AcpServiceError::NotFound)?;

        if agent.status != UserStatus::Active {
            return Err(AcpServiceError::Forbidden);
        }

        let endpoint = AcpEndpoint::from(&transport);

        let mcp_server = self
            .mint_mcp_server(tenant_id, triggered_by, &agent, &transport, session_id)
            .await?;

        let rendered_prompt = format_prompt(system_prompt.as_deref(), prompt, context);
        let mcp_servers = vec![mcp_server];
        let content = vec![ContentBlock::from(rendered_prompt)];

        match session.state {
            AcpSessionState::Creating => {
                match self
                    .client
                    .new_session_and_prompt(&endpoint, mcp_servers, content)
                    .await
                {
                    Ok(remote_id) => {
                        self.sessions
                            .update_state(
                                tenant_id,
                                session_id,
                                AcpSessionState::Ready {
                                    remote_session_id: remote_id.0.to_string(),
                                },
                            )
                            .await?;
                    }
                    Err(error) => {
                        if !matches!(error, AcpClientError::Unavailable(_)) {
                            self.mark_session_failed(tenant_id, session_id).await;
                        }

                        return Err(error.into());
                    }
                }
            }
            AcpSessionState::Ready { remote_session_id } => {
                let remote_id = SessionId::new(remote_session_id);

                self.client
                    .prompt(&endpoint, &remote_id, mcp_servers, content)
                    .await?;
            }
            AcpSessionState::Failed => return Err(AcpServiceError::NotFound),
        }

        Ok(())
    }

    /// Marks an ACP session as failed and removes its event subscriptions.
    #[tracing::instrument(skip_all, fields(%tenant_id, %session_id))]
    pub async fn mark_session_failed(&self, tenant_id: TenantId, session_id: AcpSessionId) {
        if let Err(mark_error) = self
            .sessions
            .update_state(tenant_id, session_id, AcpSessionState::Failed)
            .await
        {
            tracing::warn!(
                %session_id,
                %mark_error,
                "failed to mark acp session as failed"
            );
        }

        if let Err(cleanup_error) = self
            .sessions
            .delete_subscriptions(tenant_id, session_id, None)
            .await
        {
            tracing::warn!(
                %session_id,
                %cleanup_error,
                "failed to clear subscriptions for failed acp session"
            );
        }
    }

    /// Delivers a prompt to an existing ready ACP session.
    #[tracing::instrument(
        skip_all,
        fields(%tenant_id, %session_id, %triggered_by)
    )]
    pub async fn execute_prompt(
        &self,
        tenant_id: TenantId,
        session_id: AcpSessionId,
        triggered_by: UserId,
        prompt: &str,
    ) -> Result<(), AcpServiceError> {
        let session = self
            .sessions
            .get(tenant_id, session_id)
            .await?
            .ok_or(AcpServiceError::NotFound)?;

        let AcpSessionState::Ready { remote_session_id } = session.state else {
            return Err(AcpServiceError::NotFound);
        };

        let (agent, _, transport) = self
            .load_agent_profile(tenant_id, session.agent_user_id)
            .await?
            .ok_or(AcpServiceError::NotFound)?;

        if agent.status != UserStatus::Active {
            return Err(AcpServiceError::Forbidden);
        }

        let endpoint = AcpEndpoint::from(&transport);

        let mcp_server = self
            .mint_mcp_server(tenant_id, triggered_by, &agent, &transport, session_id)
            .await?;

        self.client
            .prompt(
                &endpoint,
                &SessionId::new(remote_session_id),
                vec![mcp_server],
                vec![ContentBlock::from(prompt.to_owned())],
            )
            .await?;

        Ok(())
    }

    /// Evaluates matching subscriptions for a committed plugin event and returns `(session_id, prompt)` pairs.
    #[tracing::instrument(
        skip_all,
        level = "debug",
        fields(%tenant_id, %instance_id, %event_name)
    )]
    pub async fn matching_event_prompts(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        triggered_by: UserId,
        event_name: &str,
        payload: &serde_json::Value,
        access: &PluginPolicy,
    ) -> Result<Vec<(AcpSessionId, String)>, AcpServiceError> {
        let matches = self
            .sessions
            .find_matching_subscriptions(tenant_id, instance_id, event_name)
            .await?;

        let mut prompts = Vec::new();

        for matched in matches {
            let session = matched.session;
            let sub = matched.subscription;

            if session.agent_user_id == triggered_by
                || matches!(session.state, AcpSessionState::Failed)
                || !matches_filter(sub.filter.as_ref(), payload)
            {
                continue;
            }

            let Some((agent, _, _)) = self
                .load_agent_profile(tenant_id, session.agent_user_id)
                .await?
            else {
                continue;
            };

            if agent.status != UserStatus::Active {
                continue;
            }

            if self
                .authorizer
                .authorize_plugin_instance(tenant_id, agent.id, instance_id)
                .await
                .is_err()
            {
                continue;
            }

            if self
                .authorizer
                .authorize_policy(tenant_id, agent.id, access)
                .await
                .is_err()
            {
                continue;
            }

            prompts.push((
                session.id,
                format_event_prompt(event_name, instance_id, payload),
            ));
        }

        Ok(prompts)
    }
}

fn matches_filter(filter: Option<&JsonObject>, payload: &serde_json::Value) -> bool {
    let Some(filter) = filter else {
        return true;
    };

    let Some(object) = payload.as_object() else {
        return filter.is_empty();
    };

    filter
        .iter()
        .all(|(key, expected)| object.get(key) == Some(expected))
}

fn format_prompt(
    system_prompt: Option<&str>,
    prompt: &str,
    context: Option<&serde_json::Value>,
) -> String {
    let mut parts = Vec::new();

    if let Some(system_prompt) = system_prompt {
        parts.push(system_prompt.to_owned());
    }

    if let Some(context) = context
        && let Ok(serialized) = serde_json::to_string_pretty(context)
    {
        parts.push(format!("Context:\n```json\n{serialized}\n```"));
    }

    parts.push(prompt.to_owned());

    parts.join("\n\n")
}

fn format_event_prompt(
    event_name: &str,
    instance_id: PluginInstanceId,
    payload: &serde_json::Value,
) -> String {
    let serialized = serde_json::to_string_pretty(payload).unwrap_or_else(|_| payload.to_string());

    format!(
        "Event `{event_name}` received from plugin instance `{instance_id}`:\n```json\n{serialized}\n```"
    )
}

#[cfg(test)]
mod tests;
