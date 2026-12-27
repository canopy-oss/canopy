//! WebSocket transport implementation for [`EventService`].

use std::{
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::Bytes,
    extract::ws::{CloseFrame, Message, WebSocket, close_code},
};
use canopy_services::events::{ClientMessage, ServerMessage, Transport, TransportError};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use tokio::{
    sync::{Notify, mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, MissedTickBehavior, timeout},
};
use tracing::Instrument;

/// Default interval between outbound ping frames.
const DEFAULT_PING_INTERVAL: Duration = Duration::from_secs(30);

/// Default timeout for outbound frame writes.
const DEFAULT_SEND_TIMEOUT: Duration = Duration::from_secs(10);

/// Default bounded outbound queue depth.
const DEFAULT_OUTBOUND_CAPACITY: usize = 64;

/// Configuration for [`WebSocketTransport`].
#[derive(Clone, Debug)]
pub struct WebSocketTransportConfig {
    pub ping_interval: Duration,
    pub send_timeout: Duration,
    pub outbound_capacity: usize,
}

impl Default for WebSocketTransportConfig {
    fn default() -> Self {
        Self {
            ping_interval: DEFAULT_PING_INTERVAL,
            send_timeout: DEFAULT_SEND_TIMEOUT,
            outbound_capacity: DEFAULT_OUTBOUND_CAPACITY,
        }
    }
}

enum Outbound {
    Frame(Message),
    Close(Option<CloseFrame>, oneshot::Sender<()>),
}

/// Split read/write WebSocket [`Transport`] with heartbeats and send timeouts.
pub struct WebSocketTransport {
    inbound: Pin<Box<dyn Stream<Item = Result<Message, axum::Error>> + Send>>,
    outbound: mpsc::Sender<Outbound>,
    awaiting_pong: Arc<AtomicBool>,
    closed: Arc<Notify>,
    send_timeout: Duration,
    writer: JoinHandle<()>,
}

impl WebSocketTransport {
    pub fn new(socket: WebSocket, config: WebSocketTransportConfig) -> Self {
        Self::from_socket(socket, config)
    }

    fn from_socket<S>(socket: S, config: WebSocketTransportConfig) -> Self
    where
        S: Stream<Item = Result<Message, axum::Error>>
            + Sink<Message, Error = axum::Error>
            + Send
            + Unpin
            + 'static,
    {
        let (sink, inbound) = socket.split();
        let (outbound, outbound_rx) = mpsc::channel(config.outbound_capacity);
        let awaiting_pong = Arc::new(AtomicBool::new(false));
        let closed = Arc::new(Notify::new());

        let writer = tokio::spawn(
            run_writer(
                sink,
                outbound_rx,
                awaiting_pong.clone(),
                closed.clone(),
                config.ping_interval,
                config.send_timeout,
            )
            .in_current_span(),
        );

        Self {
            inbound: Box::pin(inbound),
            outbound,
            awaiting_pong,
            closed,
            send_timeout: config.send_timeout,
            writer,
        }
    }

    async fn send_close(&mut self, frame: Option<CloseFrame>) {
        let (ack_tx, ack_rx) = oneshot::channel();

        if timeout(
            self.send_timeout,
            self.outbound.send(Outbound::Close(frame, ack_tx)),
        )
        .await
        .is_ok_and(|result| result.is_ok())
        {
            let _ = timeout(self.send_timeout, ack_rx).await;
        }
    }
}

impl Drop for WebSocketTransport {
    fn drop(&mut self) {
        self.writer.abort();
    }
}

async fn run_writer<S>(
    mut sink: S,
    mut outbound: mpsc::Receiver<Outbound>,
    awaiting_pong: Arc<AtomicBool>,
    closed: Arc<Notify>,
    ping_interval: Duration,
    send_timeout: Duration,
) where
    S: Sink<Message, Error = axum::Error> + Unpin,
{
    let mut heartbeat = tokio::time::interval_at(Instant::now() + ping_interval, ping_interval);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            _ = heartbeat.tick() => {
                if awaiting_pong.load(Ordering::Acquire) {
                    break;
                }

                if !write_frame(&mut sink, Message::Ping(Bytes::new()), send_timeout).await {
                    break;
                }

                awaiting_pong.store(true, Ordering::Release);
            }

            outbound = outbound.recv() => match outbound {
                Some(Outbound::Frame(frame)) => {
                    if !write_frame(&mut sink, frame, send_timeout).await {
                        break;
                    }
                }

                Some(Outbound::Close(frame, ack)) => {
                    let _ = write_frame(&mut sink, Message::Close(frame), send_timeout).await;
                    let _ = ack.send(());

                    break;
                }

                None => break,
            },
        }
    }

    closed.notify_waiters();
}

async fn write_frame<S>(sink: &mut S, frame: Message, send_timeout: Duration) -> bool
where
    S: Sink<Message, Error = axum::Error> + Unpin,
{
    matches!(timeout(send_timeout, sink.send(frame)).await, Ok(Ok(())))
}

#[async_trait]
impl Transport for WebSocketTransport {
    async fn send(&mut self, message: ServerMessage) -> Result<(), TransportError> {
        let text =
            serde_json::to_string(&message).map_err(|error| TransportError::Io(error.into()))?;

        match timeout(
            self.send_timeout,
            self.outbound
                .send(Outbound::Frame(Message::Text(text.into()))),
        )
        .await
        {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) | Err(_) => Err(TransportError::Closed),
        }
    }

    async fn recv(&mut self) -> Option<Result<ClientMessage, TransportError>> {
        loop {
            tokio::select! {
                _ = self.closed.notified() => return None,

                frame = self.inbound.next() => match frame {
                    Some(Ok(Message::Text(text))) => {
                        self.awaiting_pong.store(false, Ordering::Release);

                        match serde_json::from_str::<ClientMessage>(&text) {
                            Ok(command) => return Some(Ok(command)),

                            Err(_) => {
                                self.send_close(Some(CloseFrame {
                                    code: close_code::PROTOCOL,
                                    reason: "invalid message".into(),
                                }))
                                .await;

                                return None;
                            }
                        }
                    }

                    Some(Ok(Message::Binary(_))) => {
                        self.send_close(Some(CloseFrame {
                            code: close_code::UNSUPPORTED,
                            reason: "binary messages are not supported".into(),
                        }))
                        .await;

                        return None;
                    }

                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {
                        self.awaiting_pong.store(false, Ordering::Release);
                    }

                    Some(Ok(Message::Close(_))) | None => return None,

                    Some(Err(error)) => return Some(Err(TransportError::Io(error.into()))),
                },
            }
        }
    }

    async fn close(&mut self) {
        self.send_close(None).await;
    }
}

#[cfg(test)]
mod tests {
    use std::task::{Context, Poll};

    use canopy_server_repositories::plugin::PluginInstanceId;
    use canopy_services::events::{Event, EventSource};
    use serde_json::{Value, json};
    use uuid::Uuid;

    use super::*;

    struct FakeSocket {
        inbound: mpsc::UnboundedReceiver<Result<Message, axum::Error>>,
        outbound: mpsc::UnboundedSender<Message>,
        stall_send: bool,
    }

    impl FakeSocket {
        fn pair() -> (
            Self,
            mpsc::UnboundedSender<Result<Message, axum::Error>>,
            mpsc::UnboundedReceiver<Message>,
        ) {
            let (in_tx, inbound) = mpsc::unbounded_channel();
            let (outbound, out_rx) = mpsc::unbounded_channel();

            (
                Self {
                    inbound,
                    outbound,
                    stall_send: false,
                },
                in_tx,
                out_rx,
            )
        }
    }

    impl Stream for FakeSocket {
        type Item = Result<Message, axum::Error>;

        fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            self.inbound.poll_recv(cx)
        }
    }

    impl Sink<Message> for FakeSocket {
        type Error = axum::Error;

        fn poll_ready(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            if self.stall_send {
                Poll::Pending
            } else {
                Poll::Ready(Ok(()))
            }
        }

        fn start_send(self: Pin<&mut Self>, item: Message) -> Result<(), Self::Error> {
            self.outbound
                .send(item)
                .map_err(|_| axum::Error::new(std::io::Error::other("socket closed")))
        }

        fn poll_flush(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn poll_close(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn server_and_client_messages_round_trip_as_json_text_frames() {
        let instance_id = PluginInstanceId::from(Uuid::from_u128(2));
        let (socket, in_tx, mut out_rx) = FakeSocket::pair();
        let mut transport =
            WebSocketTransport::from_socket(socket, WebSocketTransportConfig::default());

        transport
            .send(ServerMessage::Event(Event {
                name: "todo.created".into(),
                source: EventSource::PluginInstance { instance_id },
                payload: json!({ "id": "a" }),
            }))
            .await
            .unwrap();

        let Some(Message::Text(text)) = out_rx.recv().await else {
            panic!("expected a text frame");
        };

        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!({
                "type": "event",
                "name": "todo.created",
                "source": {
                    "type": "plugin_instance",
                    "instance_id": instance_id.to_string(),
                },
                "payload": { "id": "a" },
            })
        );

        let subscribe = json!({
            "type": "subscribe",
            "instance_id": instance_id.to_string(),
        });

        in_tx
            .send(Ok(Message::Text(subscribe.to_string().into())))
            .unwrap();

        assert_eq!(
            transport.recv().await.unwrap().unwrap(),
            ClientMessage::Subscribe { instance_id }
        );
    }

    #[tokio::test]
    async fn invalid_json_closes_with_protocol_error() {
        let (socket, in_tx, mut out_rx) = FakeSocket::pair();
        let mut transport =
            WebSocketTransport::from_socket(socket, WebSocketTransportConfig::default());

        in_tx
            .send(Ok(Message::Text("not valid json".into())))
            .unwrap();

        assert!(transport.recv().await.is_none());

        let Some(Message::Close(Some(frame))) = out_rx.recv().await else {
            panic!("expected a close frame");
        };

        assert_eq!(frame.code, close_code::PROTOCOL);
    }

    #[tokio::test]
    async fn binary_frame_closes_with_unsupported_data() {
        let (socket, in_tx, mut out_rx) = FakeSocket::pair();
        let mut transport =
            WebSocketTransport::from_socket(socket, WebSocketTransportConfig::default());

        in_tx
            .send(Ok(Message::Binary(Bytes::from_static(b"hi"))))
            .unwrap();

        assert!(transport.recv().await.is_none());

        let Some(Message::Close(Some(frame))) = out_rx.recv().await else {
            panic!("expected a close frame");
        };

        assert_eq!(frame.code, close_code::UNSUPPORTED);
    }

    #[tokio::test(start_paused = true)]
    async fn heartbeat_pings_keep_responsive_clients_alive_and_drop_silent_ones() {
        let (socket, in_tx, mut out_rx) = FakeSocket::pair();
        let mut transport =
            WebSocketTransport::from_socket(socket, WebSocketTransportConfig::default());

        let started = Instant::now();

        let reader = tokio::spawn(async move { transport.recv().await });

        assert_eq!(out_rx.recv().await, Some(Message::Ping(Bytes::new())));

        in_tx.send(Ok(Message::Pong(Bytes::new()))).unwrap();

        assert_eq!(out_rx.recv().await, Some(Message::Ping(Bytes::new())));

        assert!(reader.await.unwrap().is_none());
        assert_eq!(started.elapsed(), DEFAULT_PING_INTERVAL * 3);
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_send_times_out_and_ends_transport() {
        let (mut socket, _in_tx, _out_rx) = FakeSocket::pair();
        socket.stall_send = true;

        let mut transport =
            WebSocketTransport::from_socket(socket, WebSocketTransportConfig::default());

        let started = Instant::now();

        assert!(transport.recv().await.is_none());
        assert_eq!(
            started.elapsed(),
            DEFAULT_PING_INTERVAL + DEFAULT_SEND_TIMEOUT
        );
    }

    #[tokio::test]
    async fn close_sends_websocket_close_frame() {
        let (socket, _in_tx, mut out_rx) = FakeSocket::pair();
        let mut transport =
            WebSocketTransport::from_socket(socket, WebSocketTransportConfig::default());

        transport.close().await;

        assert_eq!(out_rx.recv().await, Some(Message::Close(None)));
    }
}
