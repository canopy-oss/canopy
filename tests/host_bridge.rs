#![cfg(all(target_arch = "wasm32", feature = "web"))]

use anyhow::anyhow;
use canopy::PluginInboundRequestHandler;
use canopy_host_bridge::{CanopyRpcHandler, MockRpcOutboundConnection, RpcError, RpcResponse};
use canopy_plugin::PluginRpcClient;
use futures_util::future::{AbortHandle, Abortable};
use serde_json::{Value, json};
use uuid::Uuid;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};

wasm_bindgen_test_configure!(run_in_browser);

fn test_window() -> (web_sys::Window, String) {
    let window = web_sys::window().expect("test must run in a browser window");
    let origin = window.location().origin().expect("window origin");

    (window, origin)
}

fn spawn_host(window: web_sys::Window, outbound: MockRpcOutboundConnection) -> AbortHandle {
    let handler = CanopyRpcHandler::new(outbound);
    let inbound = PluginInboundRequestHandler::listen(window).expect("listen on window");
    let (abort_handle, abort_reg) = AbortHandle::new_pair();

    wasm_bindgen_futures::spawn_local(async move {
        let _ = Abortable::new(handler.serve_connection(inbound), abort_reg).await;
    });

    abort_handle
}

#[wasm_bindgen_test]
async fn handshake_and_rpc_round_trip() {
    let (window, origin) = test_window();
    let instance_id = Uuid::new_v4();
    let expected_connection_id = instance_id.to_string();
    let mut outbound = MockRpcOutboundConnection::new();

    outbound
        .expect_send_request()
        .withf(move |connection_id, request| {
            connection_id == expected_connection_id && request.function == "echo"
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
                        "payload": request.data,
                    }),
                })
            })
        });

    let host = spawn_host(window.clone(), outbound);

    let client = PluginRpcClient::connect(instance_id, origin, window)
        .await
        .expect("plugin handshake should succeed");

    let response: Value = client
        .send_request("echo", json!({ "hello": "world" }))
        .await
        .expect("rpc call should succeed");

    host.abort();

    assert_eq!(
        response,
        json!({
            "connection_id": instance_id.to_string(),
            "payload": { "hello": "world" },
        })
    );
}

#[wasm_bindgen_test]
async fn routes_requests_across_multiple_plugins() {
    let (window, origin) = test_window();
    let first_id = Uuid::new_v4();
    let second_id = Uuid::new_v4();
    let mut outbound = MockRpcOutboundConnection::new();

    outbound
        .expect_send_request()
        .times(2)
        .returning(|connection_id, request| {
            let connection_id = connection_id.to_owned();

            Box::pin(async move {
                Ok(RpcResponse {
                    request_id: request.request_id,
                    code: Some(200),
                    data: json!({
                        "connection_id": connection_id,
                        "function": request.function,
                    }),
                })
            })
        });

    let host = spawn_host(window.clone(), outbound);

    let first_client = PluginRpcClient::connect(first_id, origin.clone(), window.clone())
        .await
        .expect("first plugin handshake");

    let second_client = PluginRpcClient::connect(second_id, origin, window)
        .await
        .expect("second plugin handshake");

    let (first_res, second_res) = futures_util::future::join(
        first_client.send_request::<_, Value>("first_fn", json!(null)),
        second_client.send_request::<_, Value>("second_fn", json!(null)),
    )
    .await;

    host.abort();

    assert_eq!(
        first_res.unwrap(),
        json!({ "connection_id": first_id.to_string(), "function": "first_fn" })
    );

    assert_eq!(
        second_res.unwrap(),
        json!({ "connection_id": second_id.to_string(), "function": "second_fn" })
    );
}

#[wasm_bindgen_test]
async fn surfaces_remote_and_transport_errors_to_plugin() {
    let (window, origin) = test_window();
    let instance_id = Uuid::new_v4();
    let mut outbound = MockRpcOutboundConnection::new();

    outbound
        .expect_send_request()
        .withf(|_, request| request.function == "missing")
        .once()
        .returning(|_, request| {
            Box::pin(async move {
                Ok(RpcResponse {
                    request_id: request.request_id,
                    code: Some(404),
                    data: json!("not found"),
                })
            })
        });

    outbound
        .expect_send_request()
        .withf(|_, request| request.function == "boom")
        .once()
        .returning(|_, _| Box::pin(async { Err(RpcError::Transport(anyhow!("backend down"))) }));

    let host = spawn_host(window.clone(), outbound);

    let client = PluginRpcClient::connect(instance_id, origin, window)
        .await
        .expect("plugin handshake");

    let remote_err = client
        .send_request::<_, Value>("missing", json!(null))
        .await
        .unwrap_err();

    let transport_err = client
        .send_request::<_, Value>("boom", json!(null))
        .await
        .unwrap_err();

    host.abort();

    assert!(matches!(remote_err, RpcError::Remote { code: 404, .. }));
    assert!(matches!(transport_err, RpcError::Transport(_)));
}

#[wasm_bindgen_test]
async fn ignores_unrelated_window_messages_before_handshake() {
    let (window, origin) = test_window();
    let instance_id = Uuid::new_v4();
    let mut outbound = MockRpcOutboundConnection::new();

    outbound
        .expect_send_request()
        .once()
        .returning(|_, request| {
            Box::pin(async move {
                Ok(RpcResponse {
                    request_id: request.request_id,
                    code: Some(200),
                    data: json!("ok"),
                })
            })
        });

    let host = spawn_host(window.clone(), outbound);

    window
        .post_message(&"unrelated".into(), &origin)
        .expect("post unrelated message");

    let client = PluginRpcClient::connect(instance_id, origin, window)
        .await
        .expect("plugin handshake should ignore unrelated messages");

    let response: String = client
        .send_request("ping", json!(null))
        .await
        .expect("rpc call should succeed");

    host.abort();

    assert_eq!(response, "ok");
}
