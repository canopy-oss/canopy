//! Event stream service and transport trait.

use std::time::Duration;

use async_trait::async_trait;
use canopy_server_repositories::{tenant::TenantId, users::UserId};
use serde::{Deserialize, Serialize};
use tokio::time::{Instant, MissedTickBehavior};

#[cfg(test)]
mod tests;

/// Interval between outbound ping frames.
const DEFAULT_PING_INTERVAL: Duration = Duration::from_secs(30);

/// Maximum duration for a single outbound send.
const DEFAULT_SEND_TIMEOUT: Duration = Duration::from_secs(10);

/// Outbound server event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerEvent {
    Hello {
        tenant_id: TenantId,
        user_id: UserId,
    },
}

/// Message exchanged over a [`Transport`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventMessage {
    Event(ServerEvent),
    Text(String),
    Ping,
    Pong,
    Binary,
    Close,
}

/// Bidirectional message transport.
#[async_trait]
pub trait Transport: Send {
    type Message: TryFrom<EventMessage> + Into<EventMessage> + Send;
    type Error: Send;

    async fn send(&mut self, message: Self::Message) -> Result<(), Self::Error>;

    async fn recv(&mut self) -> Option<Result<Self::Message, Self::Error>>;
}

pub struct EventService {
    ping_interval: Duration,
    send_timeout: Duration,
}

impl Default for EventService {
    fn default() -> Self {
        Self::new()
    }
}

impl EventService {
    pub fn new() -> Self {
        Self {
            ping_interval: DEFAULT_PING_INTERVAL,
            send_timeout: DEFAULT_SEND_TIMEOUT,
        }
    }

    /// Serves an event session over `transport` until the peer disconnects or times out.
    pub async fn serve<T: Transport>(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        mut transport: T,
    ) {
        let hello = EventMessage::Event(ServerEvent::Hello { tenant_id, user_id });

        if !self.send_message(&mut transport, hello).await {
            return;
        }

        let mut heartbeat =
            tokio::time::interval_at(Instant::now() + self.ping_interval, self.ping_interval);
        heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);

        let mut awaiting_pong = false;

        loop {
            tokio::select! {
                biased;

                _ = heartbeat.tick() => {
                    if awaiting_pong {
                        return;
                    }

                    if !self.send_message(&mut transport, EventMessage::Ping).await {
                        return;
                    }

                    awaiting_pong = true;
                }

                received = transport.recv() => match received {
                    Some(Ok(message)) => match message.into() {
                        EventMessage::Text(text) => {
                            awaiting_pong = false;

                            if !self.send_message(&mut transport, EventMessage::Text(text)).await {
                                return;
                            }
                        }

                        EventMessage::Ping | EventMessage::Pong => {
                            awaiting_pong = false;
                        }

                        EventMessage::Event(_) | EventMessage::Binary => {}

                        EventMessage::Close => return,
                    },

                    Some(Err(_)) | None => return,
                }
            }
        }
    }

    async fn send_message<T: Transport>(&self, transport: &mut T, message: EventMessage) -> bool {
        let Ok(wire) = T::Message::try_from(message) else {
            return false;
        };

        matches!(
            tokio::time::timeout(self.send_timeout, transport.send(wire)).await,
            Ok(Ok(()))
        )
    }
}
