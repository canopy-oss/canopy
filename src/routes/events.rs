//! WebSocket event endpoint.

use std::sync::Arc;

use async_trait::async_trait;
use axum::{
    Router,
    body::Bytes,
    extract::{
        FromRef, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    response::Response,
    routing::any,
};
use canopy_services::events::{EventMessage, EventService, Transport};

use super::{
    auth::http::AuthHttpError,
    extractors::{
        origin::{RequestOrigins, VerifiedOrigin},
        session::AuthenticatedSession,
    },
};

/// Maximum inbound WebSocket frame and message size in bytes.
const MAX_FRAME_BYTES: usize = 64 * 1024;

#[derive(Clone)]
struct EventsState {
    service: Arc<EventService>,
    origins: RequestOrigins,
}

impl FromRef<EventsState> for Arc<EventService> {
    fn from_ref(state: &EventsState) -> Self {
        state.service.clone()
    }
}

impl FromRef<EventsState> for RequestOrigins {
    fn from_ref(state: &EventsState) -> Self {
        state.origins.clone()
    }
}

struct WebSocketMessage(Message);

impl TryFrom<EventMessage> for WebSocketMessage {
    type Error = serde_json::Error;

    fn try_from(message: EventMessage) -> Result<Self, Self::Error> {
        let frame = match message {
            EventMessage::Event(event) => Message::Text(serde_json::to_string(&event)?.into()),
            EventMessage::Text(text) => Message::Text(text.into()),
            EventMessage::Ping => Message::Ping(Bytes::new()),
            EventMessage::Pong => Message::Pong(Bytes::new()),
            EventMessage::Binary => Message::Binary(Bytes::new()),
            EventMessage::Close => Message::Close(None),
        };

        Ok(Self(frame))
    }
}

impl From<WebSocketMessage> for EventMessage {
    fn from(WebSocketMessage(message): WebSocketMessage) -> Self {
        match message {
            Message::Text(text) => Self::Text(text.to_string()),
            Message::Ping(_) => Self::Ping,
            Message::Pong(_) => Self::Pong,
            Message::Binary(_) => Self::Binary,
            Message::Close(_) => Self::Close,
        }
    }
}

struct WebSocketTransport(WebSocket);

#[async_trait]
impl Transport for WebSocketTransport {
    type Message = WebSocketMessage;
    type Error = axum::Error;

    async fn send(&mut self, message: Self::Message) -> Result<(), Self::Error> {
        self.0.send(message.0).await
    }

    async fn recv(&mut self) -> Option<Result<Self::Message, Self::Error>> {
        self.0
            .recv()
            .await
            .map(|result| result.map(WebSocketMessage))
    }
}

pub fn router(service: Arc<EventService>, origins: RequestOrigins) -> Router {
    if !origins.is_configured() {
        tracing::warn!("no public origin configured; browser event sockets will be refused");
    }

    Router::new()
        .route("/api/events", any(events))
        .with_state(EventsState { service, origins })
}

/// Upgrades an authenticated request to an event WebSocket.
async fn events(
    State(service): State<Arc<EventService>>,
    session: AuthenticatedSession,
    _origin: VerifiedOrigin,
    ws: WebSocketUpgrade,
) -> Result<Response, AuthHttpError> {
    let tenant_id = session.tenant_id();
    let user_id = session.user_id();

    Ok(ws
        .max_frame_size(MAX_FRAME_BYTES)
        .max_message_size(MAX_FRAME_BYTES)
        .on_upgrade(move |socket| async move {
            service
                .serve(tenant_id, user_id, WebSocketTransport(socket))
                .await;
        }))
}

#[cfg(test)]
mod tests {
    use canopy_server_repositories::{tenant::TenantId, users::UserId};
    use canopy_services::events::ServerEvent;
    use serde_json::{Value, json};
    use uuid::Uuid;

    use super::*;

    #[test]
    fn server_events_serialize_to_tagged_json_text_frames() {
        let tenant_id = TenantId::from(Uuid::from_u128(1));
        let user_id = UserId::from(Uuid::from_u128(2));

        let WebSocketMessage(Message::Text(text)) =
            WebSocketMessage::try_from(EventMessage::Event(ServerEvent::Hello {
                tenant_id,
                user_id,
            }))
            .unwrap()
        else {
            panic!("expected a text frame");
        };

        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!({
                "type": "hello",
                "tenant_id": tenant_id.to_string(),
                "user_id": user_id.to_string(),
            })
        );
    }

    #[test]
    fn websocket_control_frames_round_trip_through_event_messages() {
        for frame in [
            EventMessage::Text("hi".into()),
            EventMessage::Ping,
            EventMessage::Pong,
            EventMessage::Binary,
            EventMessage::Close,
        ] {
            let wire = WebSocketMessage::try_from(frame.clone()).unwrap();

            assert_eq!(EventMessage::from(wire), frame);
        }
    }
}
