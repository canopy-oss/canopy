use canopy_protocol::rpc::RpcResponse;
use futures::{Stream, StreamExt};

use crate::{InboundRpcRequest, RpcOutboundConnection};

/// Dispatches inbound plugin RPC requests to an [`RpcOutboundConnection`].
#[derive(Clone)]
pub struct CanopyRpcHandler<O: RpcOutboundConnection> {
    outbound_connection: O,
}

impl<O> CanopyRpcHandler<O>
where
    O: RpcOutboundConnection,
{
    pub fn new(outbound_connection: O) -> Self {
        Self {
            outbound_connection,
        }
    }

    /// Serves an inbound request stream until it closes, dispatching requests concurrently.
    pub async fn serve_connection<S>(&self, requests: S)
    where
        S: Stream<Item = InboundRpcRequest>,
    {
        requests
            .for_each_concurrent(None, |inbound| async move {
                let request_id = inbound.request.request_id;

                let response = self
                    .outbound_connection
                    .send_request(&inbound.connection_id, inbound.request)
                    .await
                    .unwrap_or_else(|error| RpcResponse {
                        request_id,
                        code: None,
                        data: serde_json::json!({ "error": error.to_string() }),
                    });

                let _ = inbound.respond.send(response);
            })
            .await;
    }
}

#[cfg(test)]
mod tests {
    use anyhow::anyhow;
    use futures::{channel::oneshot, stream};
    use mockall::predicate::eq;
    use serde_json::json;
    use uuid::Uuid;

    use super::CanopyRpcHandler;
    use crate::{InboundRpcRequest, MockRpcOutboundConnection, RpcError, RpcRequest, RpcResponse};

    fn inbound_request(
        connection_id: &str,
        request_id: Uuid,
        function: &str,
        data: serde_json::Value,
    ) -> (InboundRpcRequest, oneshot::Receiver<RpcResponse>) {
        let (respond, rx) = oneshot::channel();

        let request = InboundRpcRequest {
            connection_id: connection_id.into(),
            request: RpcRequest {
                request_id,
                function: function.into(),
                data,
            },
            respond,
        };

        (request, rx)
    }

    #[tokio::test]
    async fn routes_multiple_requests_and_preserves_connection_ids() {
        let first_id = Uuid::new_v4();
        let second_id = Uuid::new_v4();

        let (first_req, resp_rx_1) = inbound_request(
            "instance-a",
            first_id,
            "create",
            json!({ "title": "first" }),
        );

        let (second_req, resp_rx_2) = inbound_request("instance-b", second_id, "list", json!(null));

        let mut outbound = MockRpcOutboundConnection::new();

        outbound
            .expect_send_request()
            .withf(move |connection_id, request| {
                connection_id == "instance-a"
                    && request.request_id == first_id
                    && request.function == "create"
            })
            .once()
            .returning(|connection_id, request| {
                let connection_id = connection_id.to_owned();

                Box::pin(async move {
                    Ok(RpcResponse {
                        request_id: request.request_id,
                        code: Some(200),
                        data: json!({
                            "connection_id": connection_id,
                            "echo": request.data,
                        }),
                    })
                })
            });

        outbound
            .expect_send_request()
            .withf(move |connection_id, request| {
                connection_id == "instance-b"
                    && request.request_id == second_id
                    && request.function == "list"
            })
            .once()
            .returning(|connection_id, request| {
                let connection_id = connection_id.to_owned();

                Box::pin(async move {
                    Ok(RpcResponse {
                        request_id: request.request_id,
                        code: Some(200),
                        data: json!({
                            "connection_id": connection_id,
                            "echo": request.data,
                        }),
                    })
                })
            });

        let handler = CanopyRpcHandler::new(outbound);

        handler
            .serve_connection(stream::iter([first_req, second_req]))
            .await;

        let first = resp_rx_1.await.unwrap();
        let second = resp_rx_2.await.unwrap();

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
    }

    #[tokio::test]
    async fn maps_outbound_transport_errors_to_error_responses() {
        let request_id = Uuid::new_v4();
        let (req, resp_rx) = inbound_request("instance-a", request_id, "create", json!(null));
        let mut outbound = MockRpcOutboundConnection::new();

        outbound
            .expect_send_request()
            .with(eq("instance-a"), mockall::predicate::always())
            .once()
            .returning(|_, _| {
                Box::pin(async { Err(RpcError::Transport(anyhow!("backend unreachable"))) })
            });

        let handler = CanopyRpcHandler::new(outbound);

        handler.serve_connection(stream::iter([req])).await;

        let response = resp_rx.await.unwrap();

        assert_eq!(response.request_id, request_id);
        assert_eq!(response.code, None);

        assert_eq!(
            response.data,
            json!({ "error": "transport error: backend unreachable" })
        );
    }

    #[tokio::test]
    async fn dropped_response_channel_does_not_abort_subsequent_requests() {
        let (first_req, dropped_rx) =
            inbound_request("instance-a", Uuid::new_v4(), "first", json!(null));
        drop(dropped_rx);

        let ok_id = Uuid::new_v4();
        let (second_req, ok_rx) = inbound_request("instance-a", ok_id, "second", json!("ok"));
        let mut outbound = MockRpcOutboundConnection::new();

        outbound
            .expect_send_request()
            .times(2)
            .returning(|_, request| {
                Box::pin(async move {
                    Ok(RpcResponse {
                        request_id: request.request_id,
                        code: Some(200),
                        data: request.data,
                    })
                })
            });

        let handler = CanopyRpcHandler::new(outbound);

        handler
            .serve_connection(stream::iter([first_req, second_req]))
            .await;

        let response = ok_rx.await.unwrap();

        assert_eq!(response.request_id, ok_id);
        assert_eq!(response.code, Some(200));
    }

    #[tokio::test]
    async fn dispatches_requests_concurrently() {
        let (gate_tx, gate_rx) = oneshot::channel::<()>();
        let slow_id = Uuid::new_v4();
        let fast_id = Uuid::new_v4();
        let (slow_req, slow_rx) = inbound_request("instance-a", slow_id, "slow", json!(null));
        let (fast_req, fast_rx) = inbound_request("instance-a", fast_id, "fast", json!(null));
        let mut outbound = MockRpcOutboundConnection::new();

        outbound
            .expect_send_request()
            .withf(|_, request| request.function == "slow")
            .once()
            .return_once(move |_, request| {
                Box::pin(async move {
                    let _ = gate_rx.await;

                    Ok(RpcResponse {
                        request_id: request.request_id,
                        code: Some(200),
                        data: json!("slow"),
                    })
                })
            });

        outbound
            .expect_send_request()
            .withf(|_, request| request.function == "fast")
            .once()
            .return_once(|_, request| {
                Box::pin(async move {
                    Ok(RpcResponse {
                        request_id: request.request_id,
                        code: Some(200),
                        data: json!("fast"),
                    })
                })
            });

        let handler = CanopyRpcHandler::new(outbound);

        let ((), (fast_response, slow_response)) = tokio::join!(
            handler.serve_connection(stream::iter([slow_req, fast_req])),
            async move {
                let fast_response = fast_rx.await.unwrap();

                gate_tx.send(()).unwrap();

                let slow_response = slow_rx.await.unwrap();

                (fast_response, slow_response)
            }
        );

        assert_eq!(fast_response.request_id, fast_id);
        assert_eq!(fast_response.data, json!("fast"));
        assert_eq!(slow_response.request_id, slow_id);
        assert_eq!(slow_response.data, json!("slow"));
    }
}
