//! WebSocket event endpoint.

use std::sync::Arc;

use axum::{
    Router,
    extract::{FromRef, State, ws::WebSocketUpgrade},
    response::Response,
    routing::any,
};
use canopy_services::events::EventService;

use super::{
    auth::http::AuthHttpError,
    extractors::{
        origin::{RequestOrigins, VerifiedOrigin},
        session::AuthenticatedSession,
    },
};

mod websocket;

use websocket::{WebSocketTransport, WebSocketTransportConfig};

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
            let transport = WebSocketTransport::new(socket, WebSocketTransportConfig::default());

            service.serve(tenant_id, user_id, transport).await;
        }))
}
