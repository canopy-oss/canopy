//! Minimal ACP stdio test agent binary for E2E agent tests.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use agent_client_protocol::{
    Agent,
    v1::schema::{
        AgentCapabilities, CancelNotification, ContentBlock, ContentChunk, InitializeRequest,
        InitializeResponse, LoadSessionRequest, LoadSessionResponse, NewSessionRequest,
        NewSessionResponse, PromptRequest, PromptResponse, SessionId, SessionNotification,
        SessionUpdate, StopReason,
    },
};
use tokio::sync::broadcast;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
use uuid::Uuid;

struct SessionRecord {
    history: Vec<SessionUpdate>,
    live_tx: broadcast::Sender<SessionUpdate>,
}

type Store = Arc<Mutex<HashMap<SessionId, SessionRecord>>>;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let store: Store = Arc::new(Mutex::new(HashMap::new()));
    let store_new = Arc::clone(&store);
    let store_load = Arc::clone(&store);
    let store_prompt = Arc::clone(&store);

    let transport = agent_client_protocol::ByteStreams::new(
        tokio::io::stdout().compat_write(),
        tokio::io::stdin().compat(),
    );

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
            async move |_req: NewSessionRequest, responder, _cx| {
                let session_id = SessionId::new(format!("stdio_{}", Uuid::new_v4().simple()));
                let (live_tx, _) = broadcast::channel(32);

                store_new.lock().unwrap().insert(
                    session_id.clone(),
                    SessionRecord {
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
                    let guard = store_load.lock().unwrap();
                    let Some(record) = guard.get(&session_id) else {
                        return responder
                            .respond_with_error(agent_client_protocol::Error::invalid_params());
                    };

                    (record.history.clone(), record.live_tx.subscribe())
                };

                for update in history {
                    cx.send_notification(SessionNotification::new(session_id.clone(), update))?;
                }

                let forward_cx = cx.clone();
                let forward_id = session_id.clone();

                tokio::spawn(async move {
                    while let Ok(update) = live_rx.recv().await {
                        if forward_cx
                            .send_notification(SessionNotification::new(forward_id.clone(), update))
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
            async move |_req: CancelNotification, _cx| Ok(()),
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

                let reply = SessionUpdate::AgentMessageChunk(ContentChunk::new(
                    ContentBlock::from(format!("stdio-agent-reply: {text}")),
                ));

                if let Some(record) = store_prompt.lock().unwrap().get_mut(&session_id) {
                    record.history.push(reply.clone());

                    let _ = record.live_tx.send(reply);
                }

                responder.respond(PromptResponse::new(StopReason::EndTurn))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_to(transport)
        .await?;

    Ok(())
}
