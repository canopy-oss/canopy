//! Embedded ACP HTTP test agent server with live MCP callback verification.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use agent_client_protocol::{
    Agent,
    v1::schema::{
        AgentCapabilities, CancelNotification, ContentBlock, ContentChunk, InitializeRequest,
        InitializeResponse, LoadSessionRequest, LoadSessionResponse, McpServer, NewSessionRequest,
        NewSessionResponse, PromptRequest, PromptResponse, SessionId, SessionNotification,
        SessionUpdate, StopReason,
    },
};
use agent_client_protocol_http::AcpHttpServer;
use serde_json::json;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct SessionRecord {
    mcp_servers: Vec<McpServer>,
    history: Vec<SessionUpdate>,
    live_tx: broadcast::Sender<SessionUpdate>,
    cancelled: bool,
}

type SessionStore = Arc<Mutex<HashMap<SessionId, SessionRecord>>>;

/// Running local ACP HTTP server bound to an ephemeral loopback port.
pub struct EmbeddedAcpHttpAgent {
    endpoint_url: String,
    store: SessionStore,
    shutdown: CancellationToken,
}

impl EmbeddedAcpHttpAgent {
    /// Starts an embedded ACP HTTP agent server on `127.0.0.1:0`.
    pub async fn start() -> anyhow::Result<Self> {
        let store: SessionStore = Arc::new(Mutex::new(HashMap::new()));
        let store_ref = Arc::clone(&store);

        let app = AcpHttpServer::new(move || {
            let store_new = Arc::clone(&store_ref);
            let store_load = Arc::clone(&store_ref);
            let store_prompt = Arc::clone(&store_ref);
            let store_cancel = Arc::clone(&store_ref);

            Agent
                .v1()
                .on_receive_request(
                    async move |init: InitializeRequest, responder, _cx| {
                        let mut response = InitializeResponse::new(init.protocol_version);
                        response.agent_capabilities = AgentCapabilities::new().load_session(true);

                        responder.respond(response)
                    },
                    agent_client_protocol::on_receive_request!(),
                )
                .on_receive_request(
                    async move |req: NewSessionRequest, responder, _cx| {
                        let session_id = SessionId::new(format!("e2e_{}", Uuid::new_v4().simple()));
                        let (live_tx, _) = broadcast::channel(64);

                        store_new.lock().unwrap().insert(
                            session_id.clone(),
                            SessionRecord {
                                mcp_servers: req.mcp_servers,
                                history: Vec::new(),
                                live_tx,
                                cancelled: false,
                            },
                        );

                        responder.respond(NewSessionResponse::new(session_id))
                    },
                    agent_client_protocol::on_receive_request!(),
                )
                .on_receive_request(
                    async move |req: LoadSessionRequest, responder, cx| {
                        let session_id = req.session_id.clone();

                        let (history, mut live_rx) = {
                            let mut guard = store_load.lock().unwrap();
                            let Some(record) = guard.get_mut(&session_id) else {
                                return responder.respond_with_error(
                                    agent_client_protocol::Error::invalid_params(),
                                );
                            };

                            if !req.mcp_servers.is_empty() {
                                record.mcp_servers = req.mcp_servers;
                            }

                            (record.history.clone(), record.live_tx.subscribe())
                        };

                        for update in history {
                            cx.send_notification(SessionNotification::new(
                                session_id.clone(),
                                update,
                            ))?;
                        }

                        let forward_cx = cx.clone();
                        let forward_session_id = session_id.clone();

                        tokio::spawn(async move {
                            while let Ok(update) = live_rx.recv().await {
                                if forward_cx
                                    .send_notification(SessionNotification::new(
                                        forward_session_id.clone(),
                                        update,
                                    ))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        });

                        responder.respond(LoadSessionResponse::new())
                    },
                    agent_client_protocol::on_receive_request!(),
                )
                .on_receive_notification(
                    async move |req: CancelNotification, _cx| {
                        if let Some(record) = store_cancel.lock().unwrap().get_mut(&req.session_id)
                        {
                            record.cancelled = true;
                        }

                        Ok(())
                    },
                    agent_client_protocol::on_receive_notification!(),
                )
                .on_receive_request(
                    async move |req: PromptRequest, responder, _cx| {
                        let session_id = req.session_id.clone();
                        let text = req
                            .prompt
                            .iter()
                            .filter_map(|block| match block {
                                ContentBlock::Text(t) => Some(t.text.as_str()),
                                _ => None,
                            })
                            .collect::<Vec<_>>()
                            .join("\n");

                        let mcp_servers = store_prompt
                            .lock()
                            .unwrap()
                            .get(&session_id)
                            .map(|record| record.mcp_servers.clone())
                            .unwrap_or_default();

                        let mcp_note = if text.contains("mcp-probe") {
                            probe_mcp(&mcp_servers).await
                        } else {
                            String::new()
                        };

                        let reply_text = if mcp_note.is_empty() {
                            format!("e2e-agent-reply: {text}")
                        } else {
                            format!("e2e-agent-reply: {text} [{mcp_note}]")
                        };

                        let reply = SessionUpdate::AgentMessageChunk(ContentChunk::new(
                            ContentBlock::from(reply_text),
                        ));

                        {
                            let mut guard = store_prompt.lock().unwrap();

                            if let Some(record) = guard.get_mut(&session_id) {
                                record.history.push(reply.clone());

                                let _ = record.live_tx.send(reply);
                            }
                        }

                        responder.respond(PromptResponse::new(StopReason::EndTurn))
                    },
                    agent_client_protocol::on_receive_request!(),
                )
        })
        .into_router();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let shutdown = CancellationToken::new();
        let shutdown_signal = shutdown.clone();

        tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    shutdown_signal.cancelled().await;
                })
                .await;
        });

        Ok(Self {
            endpoint_url: format!("http://localhost:{}/acp", addr.port()),
            store,
            shutdown,
        })
    }

    pub fn endpoint_url(&self) -> &str {
        &self.endpoint_url
    }

    /// Returns the number of ACP sessions created on this test server.
    pub fn session_count(&self) -> usize {
        self.store.lock().unwrap().len()
    }

    /// Returns whether any session has received an ACP cancel notification.
    pub fn any_cancelled(&self) -> bool {
        self.store
            .lock()
            .unwrap()
            .values()
            .any(|record| record.cancelled)
    }
}

impl Drop for EmbeddedAcpHttpAgent {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

async fn probe_mcp(servers: &[McpServer]) -> String {
    let Some(McpServer::Http(http)) = servers.first() else {
        return "mcp=none".into();
    };

    let client = reqwest::Client::new();
    let mut req = client
        .post(&http.url)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json");

    for header in &http.headers {
        req = req.header(&header.name, &header.value);
    }

    let init_body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "e2e-acp-agent", "version": "0.1.0" }
        }
    });

    let Ok(resp) = req.json(&init_body).send().await else {
        return "mcp=connect_error".into();
    };

    let status = resp.status().as_u16();
    let session_header = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);

    if status != 200 {
        return format!("mcp=init_http_{status}");
    }

    let mut list_req = client
        .post(&http.url)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json");

    for header in &http.headers {
        list_req = list_req.header(&header.name, &header.value);
    }

    if let Some(sid) = session_header {
        list_req = list_req.header("Mcp-Session-Id", sid);
    }

    let list_body = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list",
        "params": {}
    });

    match list_req.json(&list_body).send().await {
        Ok(list_resp) if list_resp.status().is_success() => {
            let text = list_resp.text().await.unwrap_or_default();
            let has_tools = text.contains("\"tools\"");

            format!("mcp=ok tools_present={has_tools}")
        }
        Ok(list_resp) => format!("mcp=list_http_{}", list_resp.status().as_u16()),
        Err(_) => "mcp=list_error".into(),
    }
}
