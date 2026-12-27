//! WebSocket event endpoint.

use std::sync::Arc;

use axum::{
    Router,
    extract::{FromRef, FromRequestParts, State, ws::WebSocketUpgrade},
    http::request::Parts,
    response::Response,
    routing::any,
};
use canopy_services::{authn::AuthenticationContext, events::EventService};
use tracing::Instrument;

use super::{
    ApiError,
    extractors::{
        origin::{RequestOrigins, VerifiedOrigin},
        session::{ApiPrincipal, ApiRead},
    },
};

mod websocket;

#[cfg(test)]
mod tests;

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

/// Authenticated event socket caller. Cookie sessions must also present a permitted `Origin`;
/// bearer credentials cannot be attached by cross-site browser requests.
struct EventsPrincipal(ApiPrincipal<ApiRead>);

impl FromRequestParts<EventsState> for EventsPrincipal {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &EventsState) -> Result<Self, ApiError> {
        let principal = ApiPrincipal::<ApiRead>::from_request_parts(parts, state).await?;

        if matches!(
            principal.authentication,
            AuthenticationContext::Session { .. }
        ) {
            VerifiedOrigin::from_request_parts(parts, state).await?;
        }

        Ok(Self(principal))
    }
}

/// Upgrades an authenticated request to an event WebSocket.
async fn events(
    State(service): State<Arc<EventService>>,
    EventsPrincipal(principal): EventsPrincipal,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let request_span = tracing::Span::current();

    Ok(ws
        .max_frame_size(MAX_FRAME_BYTES)
        .max_message_size(MAX_FRAME_BYTES)
        .on_upgrade(move |socket| {
            let ws_span = tracing::info_span!(
                parent: None,
                "ws_events",
                tenant_id = %principal.tenant_id,
                user_id = %principal.user_id,
            );

            ws_span.follows_from(&request_span);

            async move {
                let started = std::time::Instant::now();

                tracing::debug!("event websocket connected");

                let transport =
                    WebSocketTransport::new(socket, WebSocketTransportConfig::default());

                service.serve(&principal, transport).await;

                tracing::debug!(
                    duration_ms = started.elapsed().as_millis() as u64,
                    "event websocket disconnected"
                );
            }
            .instrument(ws_span)
        }))
}
