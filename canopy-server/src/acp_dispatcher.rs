//! Server-side in-memory ACP dispatcher adapter.

use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

use async_trait::async_trait;
use canopy_acp::{AcpClient, SessionId};
use canopy_protocol::AcpSessionId;
use canopy_server_repositories::acp_session::{AcpSessionRepository, AcpSessionState};
use canopy_services::acp::{AcpDispatch, AcpDispatchError, AcpDispatchKind, AcpDispatcher};
use tokio::sync::{Semaphore, mpsc};

const DEFAULT_QUEUE_CAPACITY: usize = 256;
const DEFAULT_MAX_CONCURRENCY: usize = 16;
const DEFAULT_SESSION_QUEUE_CAPACITY: usize = 64;

/// Bounded asynchronous [`AcpDispatcher`] backed by per-session FIFO queues.
#[derive(Clone)]
pub struct InMemoryAcpDispatcher {
    sender: mpsc::Sender<AcpDispatch>,
}

impl InMemoryAcpDispatcher {
    /// Spawns a background router executing pre-approved ACP jobs in FIFO order per session.
    pub fn spawn(client: Arc<dyn AcpClient>, sessions: Arc<dyn AcpSessionRepository>) -> Self {
        Self::spawn_with_limits(
            client,
            sessions,
            DEFAULT_QUEUE_CAPACITY,
            DEFAULT_MAX_CONCURRENCY,
            DEFAULT_SESSION_QUEUE_CAPACITY,
        )
    }

    /// Spawns a background router with custom queue capacity, concurrency limit, and per-session queue cap.
    pub fn spawn_with_limits(
        client: Arc<dyn AcpClient>,
        sessions: Arc<dyn AcpSessionRepository>,
        capacity: usize,
        max_concurrency: usize,
        max_session_queue: usize,
    ) -> Self {
        let (sender, mut inbound_rx) = mpsc::channel::<AcpDispatch>(capacity.max(1));
        let (done_tx, mut done_rx) = mpsc::unbounded_channel::<AcpSessionId>();
        let semaphore = Arc::new(Semaphore::new(max_concurrency.max(1)));
        let max_session_queue = max_session_queue.max(1);

        tokio::spawn(async move {
            let mut queues: HashMap<AcpSessionId, VecDeque<AcpDispatch>> = HashMap::new();

            loop {
                tokio::select! {
                    work = inbound_rx.recv() => {
                        let Some(job) = work else {
                            break;
                        };

                        let session_id = job.session_id;

                        if let Some(queue) = queues.get_mut(&session_id) {
                            if queue.len() < max_session_queue {
                                queue.push_back(job);
                            } else {
                                tracing::warn!(
                                    %session_id,
                                    "dropping acp work; session queue full"
                                );
                            }
                        } else {
                            queues.insert(session_id, VecDeque::new());

                            spawn_job(
                                Arc::clone(&client),
                                Arc::clone(&sessions),
                                Arc::clone(&semaphore),
                                done_tx.clone(),
                                job,
                            );
                        }
                    }
                    Some(session_id) = done_rx.recv() => {
                        let next = queues.get_mut(&session_id).and_then(VecDeque::pop_front);

                        if let Some(job) = next {
                            spawn_job(
                                Arc::clone(&client),
                                Arc::clone(&sessions),
                                Arc::clone(&semaphore),
                                done_tx.clone(),
                                job,
                            );
                        } else {
                            queues.remove(&session_id);
                        }
                    }
                }
            }
        });

        Self { sender }
    }
}

fn spawn_job(
    client: Arc<dyn AcpClient>,
    sessions: Arc<dyn AcpSessionRepository>,
    semaphore: Arc<Semaphore>,
    done_tx: mpsc::UnboundedSender<AcpSessionId>,
    job: AcpDispatch,
) {
    let session_id = job.session_id;

    tokio::spawn(async move {
        if let Ok(_permit) = semaphore.acquire_owned().await
            && let Err(error) = execute_job(client.as_ref(), sessions.as_ref(), job).await
        {
            tracing::warn!(%session_id, %error, "acp session job failed");
        }

        let _ = done_tx.send(session_id);
    });
}

async fn execute_job(
    client: &dyn AcpClient,
    sessions: &dyn AcpSessionRepository,
    job: AcpDispatch,
) -> anyhow::Result<()> {
    match job.kind {
        AcpDispatchKind::StartSession => {
            let remote_id = match client
                .new_session(&job.endpoint, job.mcp_servers.clone())
                .await
            {
                Ok(remote_id) => {
                    sessions
                        .update_state(
                            job.tenant_id,
                            job.session_id,
                            AcpSessionState::Ready {
                                remote_session_id: remote_id.0.to_string(),
                            },
                        )
                        .await?;

                    remote_id
                }
                Err(error) => {
                    if let Err(mark_error) = sessions
                        .update_state(job.tenant_id, job.session_id, AcpSessionState::Failed)
                        .await
                    {
                        tracing::warn!(
                            session_id = %job.session_id,
                            %mark_error,
                            "failed to mark acp session as failed"
                        );
                    }

                    if let Err(cleanup_error) = sessions
                        .delete_subscriptions(job.tenant_id, job.session_id, None)
                        .await
                    {
                        tracing::warn!(
                            session_id = %job.session_id,
                            %cleanup_error,
                            "failed to clear subscriptions for failed acp session"
                        );
                    }

                    return Err(error.into());
                }
            };

            client
                .prompt(&job.endpoint, &remote_id, job.mcp_servers, job.prompt)
                .await?;
        }
        AcpDispatchKind::Prompt => {
            let session = sessions
                .get(job.tenant_id, job.session_id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("acp session not found"))?;

            let AcpSessionState::Ready { remote_session_id } = session.state else {
                anyhow::bail!("acp session is not ready");
            };

            client
                .prompt(
                    &job.endpoint,
                    &SessionId::new(remote_session_id),
                    job.mcp_servers,
                    job.prompt,
                )
                .await?;
        }
    }

    Ok(())
}

#[async_trait]
impl AcpDispatcher for InMemoryAcpDispatcher {
    async fn dispatch(&self, work: AcpDispatch) -> Result<(), AcpDispatchError> {
        self.sender
            .send(work)
            .await
            .map_err(|error| AcpDispatchError::Internal(error.into()))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use canopy_acp::{AcpClientError, AcpEndpoint, ContentBlock, MockAcpClient, SessionId};
    use canopy_protocol::{AcpSessionId, TenantId};
    use canopy_server_repositories::acp_session::{
        AcpSession, AcpSessionState, MockAcpSessionRepository,
    };
    use canopy_services::acp::{AcpDispatch, AcpDispatchKind, AcpDispatcher};
    use chrono::Utc;
    use tokio::sync::Notify;
    use url::Url;
    use uuid::Uuid;

    use super::InMemoryAcpDispatcher;

    fn sample_endpoint() -> AcpEndpoint {
        AcpEndpoint::Http {
            endpoint_url: Url::parse("https://agent.example.com/acp").unwrap(),
            bearer_token: None,
            headers: vec![],
        }
    }

    #[tokio::test]
    async fn serializes_start_session_before_prompt_for_same_session() {
        let tenant_id = TenantId::from(Uuid::from_u128(1));
        let session_id = AcpSessionId::from(Uuid::from_u128(2));
        let agent_id = canopy_protocol::UserId::from(Uuid::from_u128(3));

        let session_state = Arc::new(Mutex::new(AcpSessionState::Creating));
        let state_for_get = Arc::clone(&session_state);
        let state_for_update = Arc::clone(&session_state);

        let mut sessions = MockAcpSessionRepository::new();

        sessions.expect_get().once().returning(move |_, _| {
            Ok(Some(AcpSession {
                tenant_id,
                id: session_id,
                agent_user_id: agent_id,
                state: state_for_get.lock().unwrap().clone(),
                created_at: Utc::now(),
            }))
        });

        sessions
            .expect_update_state()
            .once()
            .returning(move |_, _, state| {
                *state_for_update.lock().unwrap() = state.clone();

                Ok(AcpSession {
                    tenant_id,
                    id: session_id,
                    agent_user_id: agent_id,
                    state,
                    created_at: Utc::now(),
                })
            });

        let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let done = Arc::new(Notify::new());

        let order_new = Arc::clone(&order);
        let order_prompt = Arc::clone(&order);
        let done_prompt = Arc::clone(&done);

        let mut client = MockAcpClient::new();

        client.expect_new_session().once().returning(move |_, _| {
            std::thread::sleep(std::time::Duration::from_millis(25));
            order_new.lock().unwrap().push("new_session");

            Ok(SessionId::new("remote-1"))
        });

        client
            .expect_prompt()
            .times(2)
            .returning(move |_, _, _, blocks| {
                let text = serde_json::to_string(&blocks[0]).unwrap();

                if text.contains("initial") {
                    order_prompt.lock().unwrap().push("initial_prompt");
                } else {
                    order_prompt.lock().unwrap().push("event_prompt");
                    done_prompt.notify_one();
                }

                Ok(())
            });

        let dispatcher = InMemoryAcpDispatcher::spawn(Arc::new(client), Arc::new(sessions));

        dispatcher
            .dispatch(AcpDispatch {
                tenant_id,
                session_id,
                endpoint: sample_endpoint(),
                mcp_servers: vec![],
                prompt: vec![ContentBlock::from("initial")],
                kind: AcpDispatchKind::StartSession,
            })
            .await
            .unwrap();

        dispatcher
            .dispatch(AcpDispatch {
                tenant_id,
                session_id,
                endpoint: sample_endpoint(),
                mcp_servers: vec![],
                prompt: vec![ContentBlock::from("event")],
                kind: AcpDispatchKind::Prompt,
            })
            .await
            .unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(2), done.notified())
            .await
            .expect("timed out waiting for event prompt");

        assert_eq!(
            *order.lock().unwrap(),
            vec!["new_session", "initial_prompt", "event_prompt"]
        );
    }

    #[tokio::test]
    async fn marks_session_failed_and_clears_subscriptions_when_new_session_fails() {
        let tenant_id = TenantId::from(Uuid::from_u128(1));
        let session_id = AcpSessionId::from(Uuid::from_u128(2));
        let agent_id = canopy_protocol::UserId::from(Uuid::from_u128(3));

        let done = Arc::new(Notify::new());
        let done_cleanup = Arc::clone(&done);

        let mut sessions = MockAcpSessionRepository::new();

        sessions
            .expect_update_state()
            .once()
            .returning(move |_, _, state| {
                assert_eq!(state, AcpSessionState::Failed);

                Ok(AcpSession {
                    tenant_id,
                    id: session_id,
                    agent_user_id: agent_id,
                    state,
                    created_at: Utc::now(),
                })
            });

        sessions
            .expect_delete_subscriptions()
            .once()
            .returning(move |_, _, _| {
                done_cleanup.notify_one();

                Ok(1)
            });

        let mut client = MockAcpClient::new();

        client
            .expect_new_session()
            .once()
            .returning(|_, _| Err(AcpClientError::Unavailable(anyhow::anyhow!("offline"))));

        let dispatcher = InMemoryAcpDispatcher::spawn(Arc::new(client), Arc::new(sessions));

        dispatcher
            .dispatch(AcpDispatch {
                tenant_id,
                session_id,
                endpoint: sample_endpoint(),
                mcp_servers: vec![],
                prompt: vec![ContentBlock::from("initial")],
                kind: AcpDispatchKind::StartSession,
            })
            .await
            .unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(2), done.notified())
            .await
            .expect("timed out waiting for failed cleanup");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn executes_distinct_sessions_concurrently() {
        let tenant_id = TenantId::from(Uuid::from_u128(1));
        let session_a = AcpSessionId::from(Uuid::from_u128(10));
        let session_b = AcpSessionId::from(Uuid::from_u128(20));
        let agent_id = canopy_protocol::UserId::from(Uuid::from_u128(3));

        let mut sessions = MockAcpSessionRepository::new();

        sessions.expect_get().once().returning(move |_, id| {
            assert_eq!(id, session_b);

            Ok(Some(AcpSession {
                tenant_id,
                id,
                agent_user_id: agent_id,
                state: AcpSessionState::Ready {
                    remote_session_id: "remote-b".into(),
                },
                created_at: Utc::now(),
            }))
        });

        sessions
            .expect_update_state()
            .once()
            .returning(move |_, id, state| {
                assert_eq!(id, session_a);

                Ok(AcpSession {
                    tenant_id,
                    id,
                    agent_user_id: agent_id,
                    state,
                    created_at: Utc::now(),
                })
            });

        let a_started = Arc::new(Notify::new());
        let a_finished = Arc::new(Notify::new());
        let (b_tx, b_rx) = std::sync::mpsc::channel::<()>();
        let b_rx = Arc::new(Mutex::new(b_rx));

        let a_started_cb = Arc::clone(&a_started);
        let a_finished_cb = Arc::clone(&a_finished);

        let mut client = MockAcpClient::new();

        client.expect_new_session().once().returning(move |_, _| {
            a_started_cb.notify_one();

            // Block session A's StartSession until session B's Prompt has completed.
            b_rx.lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(2))
                .expect("session B did not complete while session A was in flight");

            Ok(SessionId::new("remote-a"))
        });

        client
            .expect_prompt()
            .times(2)
            .returning(move |_, remote_id, _, _| {
                if remote_id.0.as_ref() == "remote-b" {
                    let _ = b_tx.send(());
                } else {
                    a_finished_cb.notify_one();
                }

                Ok(())
            });

        let dispatcher = InMemoryAcpDispatcher::spawn(Arc::new(client), Arc::new(sessions));

        dispatcher
            .dispatch(AcpDispatch {
                tenant_id,
                session_id: session_a,
                endpoint: sample_endpoint(),
                mcp_servers: vec![],
                prompt: vec![ContentBlock::from("job-a")],
                kind: AcpDispatchKind::StartSession,
            })
            .await
            .unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(2), a_started.notified())
            .await
            .expect("session A did not start");

        dispatcher
            .dispatch(AcpDispatch {
                tenant_id,
                session_id: session_b,
                endpoint: sample_endpoint(),
                mcp_servers: vec![],
                prompt: vec![ContentBlock::from("job-b")],
                kind: AcpDispatchKind::Prompt,
            })
            .await
            .unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(2), a_finished.notified())
            .await
            .expect("session A and B did not run concurrently");
    }

    #[tokio::test]
    async fn preserves_fifo_order_across_multiple_queued_prompts_and_subsequent_reuse() {
        let tenant_id = TenantId::from(Uuid::from_u128(1));
        let session_id = AcpSessionId::from(Uuid::from_u128(2));
        let agent_id = canopy_protocol::UserId::from(Uuid::from_u128(3));

        let session_state = Arc::new(Mutex::new(AcpSessionState::Creating));
        let state_for_get = Arc::clone(&session_state);
        let state_for_update = Arc::clone(&session_state);

        let mut sessions = MockAcpSessionRepository::new();

        sessions.expect_get().times(4).returning(move |_, _| {
            Ok(Some(AcpSession {
                tenant_id,
                id: session_id,
                agent_user_id: agent_id,
                state: state_for_get.lock().unwrap().clone(),
                created_at: Utc::now(),
            }))
        });

        sessions
            .expect_update_state()
            .once()
            .returning(move |_, _, state| {
                *state_for_update.lock().unwrap() = state.clone();

                Ok(AcpSession {
                    tenant_id,
                    id: session_id,
                    agent_user_id: agent_id,
                    state,
                    created_at: Utc::now(),
                })
            });

        let order = Arc::new(Mutex::new(Vec::<String>::new()));
        let first_batch_done = Arc::new(Notify::new());
        let reuse_done = Arc::new(Notify::new());

        let order_prompt = Arc::clone(&order);
        let first_batch_done_cb = Arc::clone(&first_batch_done);
        let reuse_done_cb = Arc::clone(&reuse_done);

        let mut client = MockAcpClient::new();

        client.expect_new_session().once().returning(|_, _| {
            std::thread::sleep(std::time::Duration::from_millis(20));

            Ok(SessionId::new("remote-1"))
        });

        client
            .expect_prompt()
            .times(5)
            .returning(move |_, _, _, blocks| {
                let text = serde_json::to_string(&blocks[0]).unwrap();
                let mut log = order_prompt.lock().unwrap();

                for label in ["initial", "p1", "p2", "p3", "p4"] {
                    if text.contains(label) {
                        log.push(label.to_owned());

                        if label == "p3" {
                            first_batch_done_cb.notify_one();
                        } else if label == "p4" {
                            reuse_done_cb.notify_one();
                        }
                    }
                }

                Ok(())
            });

        let dispatcher = InMemoryAcpDispatcher::spawn(Arc::new(client), Arc::new(sessions));

        dispatcher
            .dispatch(AcpDispatch {
                tenant_id,
                session_id,
                endpoint: sample_endpoint(),
                mcp_servers: vec![],
                prompt: vec![ContentBlock::from("initial")],
                kind: AcpDispatchKind::StartSession,
            })
            .await
            .unwrap();

        for label in ["p1", "p2", "p3"] {
            dispatcher
                .dispatch(AcpDispatch {
                    tenant_id,
                    session_id,
                    endpoint: sample_endpoint(),
                    mcp_servers: vec![],
                    prompt: vec![ContentBlock::from(label)],
                    kind: AcpDispatchKind::Prompt,
                })
                .await
                .unwrap();
        }

        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            first_batch_done.notified(),
        )
        .await
        .expect("timed out waiting for first batch");

        // Dispatch another prompt after the session queue has drained to verify clean reuse.
        dispatcher
            .dispatch(AcpDispatch {
                tenant_id,
                session_id,
                endpoint: sample_endpoint(),
                mcp_servers: vec![],
                prompt: vec![ContentBlock::from("p4")],
                kind: AcpDispatchKind::Prompt,
            })
            .await
            .unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(2), reuse_done.notified())
            .await
            .expect("timed out waiting for reuse prompt");

        assert_eq!(
            *order.lock().unwrap(),
            vec!["initial", "p1", "p2", "p3", "p4"]
        );
    }

    #[tokio::test]
    async fn queued_prompt_behind_failed_start_session_does_not_call_prompt() {
        let tenant_id = TenantId::from(Uuid::from_u128(1));
        let session_id = AcpSessionId::from(Uuid::from_u128(2));
        let agent_id = canopy_protocol::UserId::from(Uuid::from_u128(3));

        let session_state = Arc::new(Mutex::new(AcpSessionState::Creating));
        let state_for_get = Arc::clone(&session_state);
        let state_for_update = Arc::clone(&session_state);
        let prompt_checked = Arc::new(Notify::new());
        let prompt_checked_cb = Arc::clone(&prompt_checked);

        let mut sessions = MockAcpSessionRepository::new();

        sessions
            .expect_update_state()
            .once()
            .returning(move |_, _, state| {
                *state_for_update.lock().unwrap() = state.clone();

                Ok(AcpSession {
                    tenant_id,
                    id: session_id,
                    agent_user_id: agent_id,
                    state,
                    created_at: Utc::now(),
                })
            });

        sessions
            .expect_delete_subscriptions()
            .once()
            .returning(|_, _, _| Ok(1));

        sessions.expect_get().once().returning(move |_, _| {
            let state = state_for_get.lock().unwrap().clone();

            assert_eq!(state, AcpSessionState::Failed);
            prompt_checked_cb.notify_one();

            Ok(Some(AcpSession {
                tenant_id,
                id: session_id,
                agent_user_id: agent_id,
                state,
                created_at: Utc::now(),
            }))
        });

        let mut client = MockAcpClient::new();

        client.expect_new_session().once().returning(|_, _| {
            std::thread::sleep(std::time::Duration::from_millis(20));

            Err(AcpClientError::Unavailable(anyhow::anyhow!("offline")))
        });

        client.expect_prompt().never();

        let dispatcher = InMemoryAcpDispatcher::spawn(Arc::new(client), Arc::new(sessions));

        dispatcher
            .dispatch(AcpDispatch {
                tenant_id,
                session_id,
                endpoint: sample_endpoint(),
                mcp_servers: vec![],
                prompt: vec![ContentBlock::from("initial")],
                kind: AcpDispatchKind::StartSession,
            })
            .await
            .unwrap();

        dispatcher
            .dispatch(AcpDispatch {
                tenant_id,
                session_id,
                endpoint: sample_endpoint(),
                mcp_servers: vec![],
                prompt: vec![ContentBlock::from("followup")],
                kind: AcpDispatchKind::Prompt,
            })
            .await
            .unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(2), prompt_checked.notified())
            .await
            .expect("timed out waiting for queued prompt to observe failed state");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn drops_overflow_when_per_session_queue_is_full() {
        let tenant_id = TenantId::from(Uuid::from_u128(1));
        let session_id = AcpSessionId::from(Uuid::from_u128(2));
        let agent_id = canopy_protocol::UserId::from(Uuid::from_u128(3));

        let mut sessions = MockAcpSessionRepository::new();

        sessions.expect_get().times(2).returning(move |_, _| {
            Ok(Some(AcpSession {
                tenant_id,
                id: session_id,
                agent_user_id: agent_id,
                state: AcpSessionState::Ready {
                    remote_session_id: "remote-1".into(),
                },
                created_at: Utc::now(),
            }))
        });

        let first_started = Arc::new(Notify::new());
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let second_done = Arc::new(Notify::new());
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));

        let first_started_cb = Arc::clone(&first_started);
        let second_done_cb = Arc::clone(&second_done);
        let seen_cb = Arc::clone(&seen);

        let mut client = MockAcpClient::new();

        client
            .expect_prompt()
            .times(2)
            .returning(move |_, _, _, blocks| {
                let text = serde_json::to_string(&blocks[0]).unwrap();

                if text.contains("first") {
                    seen_cb.lock().unwrap().push("first".into());
                    first_started_cb.notify_one();

                    release_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(std::time::Duration::from_secs(2))
                        .expect("first job was not released");
                } else if text.contains("second") {
                    seen_cb.lock().unwrap().push("second".into());
                    second_done_cb.notify_one();
                } else {
                    panic!("overflow job should have been dropped: {text}");
                }

                Ok(())
            });

        // Allow at most 1 queued item per session while 1 item is in flight.
        let dispatcher = InMemoryAcpDispatcher::spawn_with_limits(
            Arc::new(client),
            Arc::new(sessions),
            16,
            4,
            1,
        );

        dispatcher
            .dispatch(AcpDispatch {
                tenant_id,
                session_id,
                endpoint: sample_endpoint(),
                mcp_servers: vec![],
                prompt: vec![ContentBlock::from("first")],
                kind: AcpDispatchKind::Prompt,
            })
            .await
            .unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(2), first_started.notified())
            .await
            .expect("first job did not start");

        // Fills the 1-slot per-session queue.
        dispatcher
            .dispatch(AcpDispatch {
                tenant_id,
                session_id,
                endpoint: sample_endpoint(),
                mcp_servers: vec![],
                prompt: vec![ContentBlock::from("second")],
                kind: AcpDispatchKind::Prompt,
            })
            .await
            .unwrap();

        // Exceeds the 1-slot per-session queue and must be dropped.
        dispatcher
            .dispatch(AcpDispatch {
                tenant_id,
                session_id,
                endpoint: sample_endpoint(),
                mcp_servers: vec![],
                prompt: vec![ContentBlock::from("third-overflow")],
                kind: AcpDispatchKind::Prompt,
            })
            .await
            .unwrap();

        // Give the router loop a moment to process both enqueued dispatches before releasing first.
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;

        let _ = release_tx.send(());

        tokio::time::timeout(std::time::Duration::from_secs(2), second_done.notified())
            .await
            .expect("second job did not finish");

        assert_eq!(*seen.lock().unwrap(), vec!["first", "second"]);
    }
}
