use std::sync::{Arc, Mutex};

use anyhow::anyhow;
use canopy_web_host_bridge::{
    CanopyRpcHandler, InboundRpcRequest, RpcError, RpcInboundConnection, RpcOutboundConnection,
    RpcRequest, RpcResponse,
};
use futures::{
    StreamExt,
    channel::{mpsc, oneshot},
};
use serde_json::json;
use uuid::Uuid;

struct ChannelInbound {
    receiver: mpsc::UnboundedReceiver<(InboundRpcRequest, oneshot::Sender<RpcResponse>)>,
}

impl RpcInboundConnection for ChannelInbound {
    async fn next_request(&mut self) -> Option<(InboundRpcRequest, oneshot::Sender<RpcResponse>)> {
        self.receiver.next().await
    }
}

#[derive(Clone)]
struct RecordingOutbound {
    seen: Arc<Mutex<Vec<(String, String)>>>,
    fail: bool,
}

impl RpcOutboundConnection for RecordingOutbound {
    async fn send_request(
        &self,
        connection_id: &str,
        request: RpcRequest,
    ) -> Result<RpcResponse, RpcError> {
        self.seen
            .lock()
            .unwrap()
            .push((connection_id.to_owned(), request.function.clone()));

        if self.fail {
            return Err(RpcError::Transport(anyhow!("backend unreachable")));
        }

        Ok(RpcResponse {
            request_id: request.request_id,
            code: Some(200),
            data: json!({
                "connection_id": connection_id,
                "echo": request.data,
            }),
        })
    }
}

#[tokio::test]
async fn routes_multiple_requests_and_preserves_connection_ids() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let outbound = RecordingOutbound {
        seen: seen.clone(),
        fail: false,
    };

    let handler = CanopyRpcHandler::new(outbound);
    let (tx, rx) = mpsc::unbounded();

    let server = tokio::spawn(async move {
        handler
            .serve_connection(ChannelInbound { receiver: rx })
            .await;
    });

    let first_id = Uuid::new_v4();
    let second_id = Uuid::new_v4();
    let (resp_tx_1, resp_rx_1) = oneshot::channel();
    let (resp_tx_2, resp_rx_2) = oneshot::channel();

    tx.unbounded_send((
        InboundRpcRequest {
            connection_id: "instance-a".into(),
            request: RpcRequest {
                request_id: first_id,
                function: "create".into(),
                data: json!({ "title": "first" }),
            },
        },
        resp_tx_1,
    ))
    .unwrap();

    tx.unbounded_send((
        InboundRpcRequest {
            connection_id: "instance-b".into(),
            request: RpcRequest {
                request_id: second_id,
                function: "list".into(),
                data: json!(null),
            },
        },
        resp_tx_2,
    ))
    .unwrap();

    drop(tx);

    let first = resp_rx_1.await.unwrap();
    let second = resp_rx_2.await.unwrap();

    server.await.unwrap();

    assert_eq!(first.request_id, first_id);
    assert_eq!(first.code, Some(200));
    assert_eq!(
        first.data,
        json!({ "connection_id": "instance-a", "echo": { "title": "first" } })
    );

    assert_eq!(second.request_id, second_id);
    assert_eq!(second.code, Some(200));
    assert_eq!(
        second.data,
        json!({ "connection_id": "instance-b", "echo": null })
    );

    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            ("instance-a".into(), "create".into()),
            ("instance-b".into(), "list".into()),
        ]
    );
}

#[tokio::test]
async fn maps_outbound_transport_errors_to_error_responses() {
    let outbound = RecordingOutbound {
        seen: Arc::new(Mutex::new(Vec::new())),
        fail: true,
    };

    let handler = CanopyRpcHandler::new(outbound);
    let (tx, rx) = mpsc::unbounded();

    let server = tokio::spawn(async move {
        handler
            .serve_connection(ChannelInbound { receiver: rx })
            .await;
    });

    let request_id = Uuid::new_v4();
    let (resp_tx, resp_rx) = oneshot::channel();

    tx.unbounded_send((
        InboundRpcRequest {
            connection_id: "instance-a".into(),
            request: RpcRequest {
                request_id,
                function: "create".into(),
                data: json!(null),
            },
        },
        resp_tx,
    ))
    .unwrap();

    drop(tx);

    let response = resp_rx.await.unwrap();

    server.await.unwrap();

    assert_eq!(response.request_id, request_id);
    assert_eq!(response.code, None);
    assert_eq!(
        response.data,
        json!({ "error": "transport error: backend unreachable" })
    );
}

#[tokio::test]
async fn dropped_response_channel_does_not_abort_subsequent_requests() {
    let outbound = RecordingOutbound {
        seen: Arc::new(Mutex::new(Vec::new())),
        fail: false,
    };

    let handler = CanopyRpcHandler::new(outbound);
    let (tx, rx) = mpsc::unbounded();

    let server = tokio::spawn(async move {
        handler
            .serve_connection(ChannelInbound { receiver: rx })
            .await;
    });

    let (dropped_tx, dropped_rx) = oneshot::channel();
    drop(dropped_rx);

    let (ok_tx, ok_rx) = oneshot::channel();
    let ok_id = Uuid::new_v4();

    tx.unbounded_send((
        InboundRpcRequest {
            connection_id: "instance-a".into(),
            request: RpcRequest {
                request_id: Uuid::new_v4(),
                function: "first".into(),
                data: json!(null),
            },
        },
        dropped_tx,
    ))
    .unwrap();

    tx.unbounded_send((
        InboundRpcRequest {
            connection_id: "instance-a".into(),
            request: RpcRequest {
                request_id: ok_id,
                function: "second".into(),
                data: json!("ok"),
            },
        },
        ok_tx,
    ))
    .unwrap();

    drop(tx);

    let response = ok_rx.await.unwrap();

    server.await.unwrap();

    assert_eq!(response.request_id, ok_id);
    assert_eq!(response.code, Some(200));
}
