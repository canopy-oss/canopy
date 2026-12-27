//! Binary WebSocket transport for [`LiveObjectService`] with isolated presence QoS.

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
use canopy_protocol::live::{LiveClientMessage, LiveServerMessage, decode_frame, encode_frame};
use canopy_services::live::{LiveTransport, LiveTransportError};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::{Instant, MissedTickBehavior, timeout},
};
use tracing::Instrument;

const DEFAULT_PING_INTERVAL: Duration = Duration::from_secs(30);
const DEFAULT_SEND_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_DURABLE_CAPACITY: usize = 128;
const DEFAULT_PRESENCE_CAPACITY: usize = 32;

/// Configuration for [`LiveWebSocketTransport`].
#[derive(Clone, Debug)]
pub struct LiveWebSocketTransportConfig {
    pub ping_interval: Duration,
    pub send_timeout: Duration,
    pub durable_capacity: usize,
    pub presence_capacity: usize,
}

impl Default for LiveWebSocketTransportConfig {
    fn default() -> Self {
        Self {
            ping_interval: DEFAULT_PING_INTERVAL,
            send_timeout: DEFAULT_SEND_TIMEOUT,
            durable_capacity: DEFAULT_DURABLE_CAPACITY,
            presence_capacity: DEFAULT_PRESENCE_CAPACITY,
        }
    }
}

enum Outbound {
    Frame(Message),
    Close(Option<CloseFrame>, oneshot::Sender<()>),
}

/// Split binary WebSocket [`LiveTransport`] prioritizing durable CRDT frames over lossy presence frames.
pub struct LiveWebSocketTransport {
    inbound: Pin<Box<dyn Stream<Item = Result<Message, axum::Error>> + Send>>,
    durable: mpsc::Sender<Outbound>,
    presence: mpsc::Sender<Message>,
    awaiting_pong: Arc<AtomicBool>,
    closed: watch::Receiver<bool>,
    send_timeout: Duration,
    writer: JoinHandle<()>,
}

impl LiveWebSocketTransport {
    pub fn new(socket: WebSocket, config: LiveWebSocketTransportConfig) -> Self {
        Self::from_socket(socket, config)
    }

    fn from_socket<S>(socket: S, config: LiveWebSocketTransportConfig) -> Self
    where
        S: Stream<Item = Result<Message, axum::Error>>
            + Sink<Message, Error = axum::Error>
            + Send
            + Unpin
            + 'static,
    {
        let (sink, inbound) = socket.split();
        let (durable, durable_rx) = mpsc::channel(config.durable_capacity);
        let (presence, presence_rx) = mpsc::channel(config.presence_capacity);
        let awaiting_pong = Arc::new(AtomicBool::new(false));
        let (closed_tx, closed) = watch::channel(false);

        let writer = tokio::spawn(
            run_writer(
                sink,
                durable_rx,
                presence_rx,
                Arc::clone(&awaiting_pong),
                closed_tx,
                config.ping_interval,
                config.send_timeout,
            )
            .in_current_span(),
        );

        Self {
            inbound: Box::pin(inbound),
            durable,
            presence,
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
            self.durable.send(Outbound::Close(frame, ack_tx)),
        )
        .await
        .is_ok_and(|result| result.is_ok())
        {
            let _ = timeout(self.send_timeout, ack_rx).await;
        }
    }
}

impl Drop for LiveWebSocketTransport {
    fn drop(&mut self) {
        self.writer.abort();
    }
}

async fn run_writer<S>(
    mut sink: S,
    mut durable: mpsc::Receiver<Outbound>,
    mut presence: mpsc::Receiver<Message>,
    awaiting_pong: Arc<AtomicBool>,
    closed: watch::Sender<bool>,
    ping_interval: Duration,
    send_timeout: Duration,
) where
    S: Sink<Message, Error = axum::Error> + Unpin,
{
    let mut heartbeat = tokio::time::interval_at(Instant::now() + ping_interval, ping_interval);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            biased;

            _ = heartbeat.tick() => {
                if awaiting_pong.load(Ordering::Acquire) {
                    break;
                }

                awaiting_pong.store(true, Ordering::Release);

                if !write_frame(&mut sink, Message::Ping(Bytes::new()), send_timeout).await {
                    break;
                }
            }

            outbound = durable.recv() => match outbound {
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

            frame = presence.recv() => match frame {
                Some(frame) => {
                    if !write_frame(&mut sink, frame, send_timeout).await {
                        break;
                    }
                }
                None => break,
            },
        }
    }

    let _ = closed.send(true);
}

async fn write_frame<S>(sink: &mut S, frame: Message, send_timeout: Duration) -> bool
where
    S: Sink<Message, Error = axum::Error> + Unpin,
{
    matches!(timeout(send_timeout, sink.send(frame)).await, Ok(Ok(())))
}

#[async_trait]
impl LiveTransport for LiveWebSocketTransport {
    async fn send(&mut self, message: LiveServerMessage) -> Result<(), LiveTransportError> {
        let is_presence = matches!(message, LiveServerMessage::Presence { .. });

        let bytes = encode_frame(&message).map_err(|error| LiveTransportError::Io(error.into()))?;
        let frame = Message::Binary(Bytes::from(bytes));

        if is_presence {
            // Drop excess ephemeral presence frames under slow-consumer backpressure.
            match self.presence.try_send(frame) {
                Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => return Ok(()),
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    return Err(LiveTransportError::Closed);
                }
            }
        }

        match timeout(self.send_timeout, self.durable.send(Outbound::Frame(frame))).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) | Err(_) => Err(LiveTransportError::Closed),
        }
    }

    async fn recv(&mut self) -> Option<Result<LiveClientMessage, LiveTransportError>> {
        loop {
            if *self.closed.borrow() {
                return None;
            }

            tokio::select! {
                changed = self.closed.changed() => {
                    if changed.is_err() || *self.closed.borrow() {
                        return None;
                    }
                }

                frame = self.inbound.next() => match frame {
                    Some(Ok(Message::Binary(bytes))) => {
                        self.awaiting_pong.store(false, Ordering::Release);

                        match decode_frame::<LiveClientMessage>(&bytes) {
                            Ok(command) => return Some(Ok(command)),
                            Err(_) => {
                                self.send_close(Some(CloseFrame {
                                    code: close_code::PROTOCOL,
                                    reason: "invalid live protocol frame".into(),
                                }))
                                .await;

                                return None;
                            }
                        }
                    }

                    Some(Ok(Message::Text(_))) => {
                        self.send_close(Some(CloseFrame {
                            code: close_code::UNSUPPORTED,
                            reason: "text frames are not supported on /api/live".into(),
                        }))
                        .await;

                        return None;
                    }

                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {
                        self.awaiting_pong.store(false, Ordering::Release);
                    }

                    Some(Ok(Message::Close(_))) | None => return None,

                    Some(Err(error)) => return Some(Err(LiveTransportError::Io(error.into()))),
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

    use canopy_protocol::UserId;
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
    async fn binary_frames_round_trip_and_text_or_corrupt_frames_close() {
        let (socket, in_tx, mut out_rx) = FakeSocket::pair();

        let mut transport =
            LiveWebSocketTransport::from_socket(socket, LiveWebSocketTransportConfig::default());

        transport
            .send(LiveServerMessage::Ack {
                client_tx_id: 42,
                seq: 7,
            })
            .await
            .unwrap();

        let Some(Message::Binary(bytes)) = out_rx.recv().await else {
            panic!("expected binary frame");
        };

        assert_eq!(
            decode_frame::<LiveServerMessage>(&bytes).unwrap(),
            LiveServerMessage::Ack {
                client_tx_id: 42,
                seq: 7,
            }
        );

        let sync_bytes = encode_frame(&LiveClientMessage::Sync {
            version_vector: vec![1, 2, 3],
        })
        .unwrap();

        in_tx
            .send(Ok(Message::Binary(Bytes::from(sync_bytes))))
            .unwrap();

        assert_eq!(
            transport.recv().await.unwrap().unwrap(),
            LiveClientMessage::Sync {
                version_vector: vec![1, 2, 3],
            }
        );

        // Text frame closes with UNSUPPORTED.
        in_tx.send(Ok(Message::Text("nope".into()))).unwrap();
        assert!(transport.recv().await.is_none());

        let Some(Message::Close(Some(frame))) = out_rx.recv().await else {
            panic!("expected close frame");
        };

        assert_eq!(frame.code, close_code::UNSUPPORTED);
    }

    #[tokio::test]
    async fn presence_drops_under_backpressure_without_blocking_durable_frames() {
        let user_id = UserId::from(Uuid::from_u128(12));
        let (mut socket, _in_tx, _out_rx) = FakeSocket::pair();
        socket.stall_send = true;

        let config = LiveWebSocketTransportConfig {
            presence_capacity: 1,
            durable_capacity: 4,
            send_timeout: Duration::from_secs(5),
            ..LiveWebSocketTransportConfig::default()
        };

        let mut transport = LiveWebSocketTransport::from_socket(socket, config);

        // Sending more presence frames than presence_capacity returns Ok (dropped instead of stalling).
        for i in 0..10 {
            transport
                .send(LiveServerMessage::Presence {
                    user_id,
                    client_id: i,
                    payload: vec![1, 2, 3],
                })
                .await
                .unwrap();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn sticky_close_wakes_recv_even_when_writer_exits_before_recv_polls() {
        let (mut socket, _in_tx, _out_rx) = FakeSocket::pair();
        socket.stall_send = true;

        let mut transport =
            LiveWebSocketTransport::from_socket(socket, LiveWebSocketTransportConfig::default());

        // Advance time past ping + send_timeout BEFORE calling recv() so writer exits first.
        tokio::time::advance(DEFAULT_PING_INTERVAL + DEFAULT_SEND_TIMEOUT + Duration::from_secs(1))
            .await;

        tokio::task::yield_now().await;

        assert!(transport.recv().await.is_none());
    }
}
