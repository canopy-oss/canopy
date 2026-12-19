use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use agent_client_protocol::{
    Agent,
    v1::schema::{
        AgentCapabilities, ContentBlock, ContentChunk, InitializeRequest, InitializeResponse,
        LoadSessionRequest, LoadSessionResponse, McpServer, NewSessionRequest, NewSessionResponse,
        PromptRequest, PromptResponse, SessionId, SessionNotification, SessionUpdate, StopReason,
    },
};
use agent_client_protocol_http::AcpHttpServer;
use canopy_acp::{
    AcpClient, AcpEndpoint, AcpSdkClient, AgentStreamMessage, HttpHeader, McpServerHttp,
};
use futures::StreamExt;
use tokio::sync::broadcast;
use url::Url;
use uuid::Uuid;

struct SessionRecord {
    mcp_servers: Vec<McpServer>,
    history: Vec<SessionUpdate>,
    live_tx: broadcast::Sender<SessionUpdate>,
}

type SessionStore = Arc<Mutex<HashMap<SessionId, SessionRecord>>>;

async fn spawn_test_acp_server() -> (String, SessionStore) {
    let store: SessionStore = Arc::new(Mutex::new(HashMap::new()));
    let store_ref = Arc::clone(&store);

    let app = AcpHttpServer::new(move || {
        let store_new = Arc::clone(&store_ref);
        let store_load = Arc::clone(&store_ref);
        let store_prompt = Arc::clone(&store_ref);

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
                    let session_id = SessionId::new(format!("test_{}", Uuid::new_v4()));
                    let (live_tx, _) = broadcast::channel(32);

                    store_new.lock().unwrap().insert(
                        session_id.clone(),
                        SessionRecord {
                            mcp_servers: req.mcp_servers,
                            history: Vec::new(),
                            live_tx,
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
                        let record = guard.get_mut(&session_id).expect("session exists");

                        if !req.mcp_servers.is_empty() {
                            record.mcp_servers = req.mcp_servers;
                        }

                        (record.history.clone(), record.live_tx.subscribe())
                    };

                    for update in history {
                        cx.send_notification(SessionNotification::new(session_id.clone(), update))?;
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

                    let reply = SessionUpdate::AgentMessageChunk(ContentChunk::new(
                        ContentBlock::from(format!("echo: {text}")),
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

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    (format!("http://{addr}/acp"), store)
}

#[tokio::test]
async fn acp_http_transport_round_trips_session_transcript_and_live_stream() {
    let (endpoint_url, store) = spawn_test_acp_server().await;

    let transport = AcpSdkClient::default();

    let config = AcpEndpoint::Http {
        endpoint_url: Url::parse(&endpoint_url).unwrap(),
        bearer_token: Some("outbound-secret".into()),
        headers: vec![("X-Canopy-Test".into(), "1".into())],
    };

    let mcp = vec![McpServer::Http(
        McpServerHttp::new("canopy", "http://localhost:3000/mcp").headers(vec![HttpHeader::new(
            "Authorization",
            "Bearer cnp_ephemeral_test_token",
        )]),
    )];

    let remote_session_id = transport.new_session(&config, mcp.clone()).await.unwrap();

    {
        let guard = store.lock().unwrap();

        let record = guard.get(&remote_session_id).expect("session stored");

        assert_eq!(record.mcp_servers.len(), 1);

        let McpServer::Http(http) = &record.mcp_servers[0] else {
            panic!("expected HTTP MCP server");
        };

        assert_eq!(http.url, "http://localhost:3000/mcp");
        assert_eq!(http.headers[0].name, "Authorization");
        assert_eq!(http.headers[0].value, "Bearer cnp_ephemeral_test_token");
    }

    transport
        .prompt(
            &config,
            &remote_session_id,
            mcp.clone(),
            vec![ContentBlock::from("hello world")],
        )
        .await
        .unwrap();

    let events = transport
        .get_transcript(&config, &remote_session_id)
        .await
        .unwrap();

    assert_eq!(events.len(), 1);
    assert!(matches!(events[0], SessionUpdate::AgentMessageChunk(_)));

    let mut session_stream = transport
        .stream_session(&config, &remote_session_id)
        .await
        .unwrap();

    let first = tokio::time::timeout(std::time::Duration::from_secs(5), session_stream.next())
        .await
        .expect("timed out waiting for replayed event")
        .expect("stream ended before replayed event")
        .expect("replayed event error");

    let AgentStreamMessage::Event { update: replayed } = first else {
        panic!("expected replayed event first, got {first:?}");
    };

    assert!(matches!(*replayed, SessionUpdate::AgentMessageChunk(_)));

    let second = tokio::time::timeout(std::time::Duration::from_secs(5), session_stream.next())
        .await
        .expect("timed out waiting for replay_complete")
        .expect("stream ended before replay_complete")
        .expect("replay_complete error");

    assert_eq!(second, AgentStreamMessage::ReplayComplete);

    transport
        .prompt(
            &config,
            &remote_session_id,
            mcp,
            vec![ContentBlock::from("follow-up message")],
        )
        .await
        .unwrap();

    let live_item = tokio::time::timeout(std::time::Duration::from_secs(5), session_stream.next())
        .await
        .expect("timed out waiting for live ACP update")
        .expect("stream ended unexpectedly")
        .expect("live update error");

    let AgentStreamMessage::Event { update: live_event } = live_item else {
        panic!("expected live event, got {live_item:?}");
    };

    let SessionUpdate::AgentMessageChunk(chunk) = *live_event else {
        panic!("expected agent message chunk");
    };

    assert!(
        serde_json::to_string(&chunk)
            .unwrap()
            .contains("echo: follow-up message")
    );
}
