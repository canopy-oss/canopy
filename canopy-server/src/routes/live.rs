//! Binary WebSocket (`/api/live/{id}/ws`) and snapshot HTTP (`/api/live/{id}`) endpoints.

use std::sync::Arc;

use axum::{
    Router,
    extract::{FromRef, FromRequestParts, Path, State, ws::WebSocketUpgrade},
    http::{HeaderValue, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
    routing::any,
};
use axum_extra::extract::WithRejection;
use canopy_protocol::LiveObjectId;
use canopy_services::{
    authn::AuthenticationContext,
    live::{LiveObjectService, LiveObjectServiceError},
};
use tracing::Instrument;
use utoipa_axum::{router::OpenApiRouter, routes};

use super::{
    ApiError, ErrorResponse,
    extractors::{
        origin::{RequestOrigins, VerifiedOrigin},
        session::{ApiPrincipal, ApiRead},
    },
    no_store,
};

mod websocket;

use websocket::{LiveWebSocketTransport, LiveWebSocketTransportConfig};

/// Framing overhead reserved on top of `max_update_bytes` for WebSocket envelope bytes.
const LIVE_FRAME_HEADROOM_BYTES: usize = 64 * 1024;

#[allow(dead_code)]
#[derive(utoipa::ToSchema)]
#[schema(value_type = String, format = Binary)]
struct LiveSnapshotBody(Vec<u8>);

#[derive(Clone)]
struct LiveState {
    service: Arc<LiveObjectService>,
    origins: RequestOrigins,
}

impl FromRef<LiveState> for Arc<LiveObjectService> {
    fn from_ref(state: &LiveState) -> Self {
        Arc::clone(&state.service)
    }
}

impl FromRef<LiveState> for RequestOrigins {
    fn from_ref(state: &LiveState) -> Self {
        state.origins.clone()
    }
}

/// Builds the `/api/live/{id}/ws` binary WebSocket router.
pub fn router(service: Arc<LiveObjectService>, origins: RequestOrigins) -> Router {
    if !origins.is_configured() {
        tracing::warn!("no public origin configured; browser live sockets will be refused");
    }

    Router::new()
        .route("/api/live/{id}/ws", any(live_socket))
        .with_state(LiveState { service, origins })
}

/// Builds the OpenAPI-documented LiveObject snapshot HTTP router (`/api/live/{id}`).
pub(super) fn api_router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Arc<LiveObjectService>: FromRef<S>,
{
    no_store(OpenApiRouter::default().routes(routes!(get_live_snapshot)))
}

struct LivePrincipal(ApiPrincipal<ApiRead>);

impl FromRequestParts<LiveState> for LivePrincipal {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &LiveState) -> Result<Self, ApiError> {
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

async fn live_socket(
    State(service): State<Arc<LiveObjectService>>,
    LivePrincipal(principal): LivePrincipal,
    WithRejection(Path(object_id), _): WithRejection<Path<LiveObjectId>, ApiError>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let max_frame_bytes = service
        .config()
        .max_update_bytes
        .max(service.config().max_presence_bytes)
        .saturating_add(LIVE_FRAME_HEADROOM_BYTES);

    let request_span = tracing::Span::current();

    Ok(ws
        .max_frame_size(max_frame_bytes)
        .max_message_size(max_frame_bytes)
        .on_upgrade(move |socket| {
            let ws_span = tracing::info_span!(
                parent: None,
                "ws_live",
                tenant_id = %principal.tenant_id,
                user_id = %principal.user_id,
                %object_id,
            );

            ws_span.follows_from(&request_span);

            async move {
                let started = std::time::Instant::now();

                tracing::debug!("live websocket connected");

                let transport =
                    LiveWebSocketTransport::new(socket, LiveWebSocketTransportConfig::default());

                service.serve(&principal, object_id, transport).await;

                tracing::debug!(
                    duration_ms = started.elapsed().as_millis() as u64,
                    "live websocket disconnected"
                );
            }
            .instrument(ws_span)
        }))
}

/// Read a binary LiveObject CRDT snapshot by ID within the signed-in tenant.
#[utoipa::path(
    get,
    path = "/api/live/{id}",
    tag = "live",
    operation_id = "get_live_snapshot",
    params(("id" = Uuid, Path, description = "LiveObject identifier")),
    security(("session" = []), ("bearer" = [])),
    responses(
        (
            status = 200,
            description = "Binary LiveObject CRDT snapshot",
            body = inline(LiveSnapshotBody),
            content_type = "application/octet-stream",
            headers(
                ("x-canopy-live-seq" = u64, description = "Persisted LiveObject update sequence number at snapshot time"),
            ),
        ),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Access denied", body = ErrorResponse),
        (status = 404, description = "LiveObject not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn get_live_snapshot(
    principal: ApiPrincipal<ApiRead>,
    State(service): State<Arc<LiveObjectService>>,
    WithRejection(Path(id), _): WithRejection<Path<LiveObjectId>, ApiError>,
) -> Result<Response, ApiError> {
    let (seq, bytes) = service.snapshot_bytes(&principal, id).await?;

    let mut response = (StatusCode::OK, bytes).into_response();

    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );

    if let Ok(value) = HeaderValue::from_str(&seq.to_string()) {
        response.headers_mut().insert("x-canopy-live-seq", value);
    }

    Ok(response)
}

impl From<LiveObjectServiceError> for ApiError {
    fn from(error: LiveObjectServiceError) -> Self {
        match error {
            LiveObjectServiceError::NotFound => Self::new(StatusCode::NOT_FOUND, "Not found"),
            LiveObjectServiceError::Forbidden => Self::new(StatusCode::FORBIDDEN, "Forbidden"),
            LiveObjectServiceError::InvalidPayload(_) => {
                Self::new(StatusCode::BAD_REQUEST, "Invalid live object state")
            }
            LiveObjectServiceError::Internal(error) => {
                tracing::error!(%error, "live object request failed");

                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::{
        Extension,
        body::Body,
        http::{Request, StatusCode, header},
    };
    use canopy_live_crdt::{ContainerAddress, ContainerKind, LiveDoc, LiveOp};
    use canopy_protocol::{LiveObjectId, LiveObjectKind, PluginInstanceId, UserId};
    use canopy_server_event_bus::MockLiveObjectBus;
    use canopy_server_repositories::{
        live_object::{
            LiveObjectRecord, LiveObjectState, LiveObjectUpdateRecord, MockLiveObjectRepository,
        },
        plugin::{AccessMode, InstanceAccess, MockPluginRepository},
        tenant::MockTenantRepository,
        users::MockUserRepository,
    };
    use canopy_services::{
        authz::AuthorizationService,
        live::{LiveObjectService, LiveObjectServiceConfig},
    };
    use chrono::Utc;
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    use uuid::Uuid;

    use crate::routes::extractors::session::tests::{cookie, scoped_tenant, verifier};

    use super::*;

    fn test_service(object_id: LiveObjectId, allow_access: bool) -> Arc<LiveObjectService> {
        let user_id = UserId::from(Uuid::from_u128(2));
        let instance_id = PluginInstanceId::from(Uuid::from_u128(3));
        let now = Utc::now();

        let mut doc = LiveDoc::new();

        let seed = doc
            .apply_local_ops(
                &[LiveOp::MapSet {
                    target: ContainerAddress::root("meta", ContainerKind::Map),
                    key: "title".into(),
                    value: "Snapshot Test".into(),
                }],
                None,
            )
            .unwrap()
            .update_bytes;

        let record = LiveObjectRecord {
            id: object_id,
            plugin_instance_id: instance_id,
            name: None,
            kind: LiveObjectKind::new("doc.v1").unwrap(),
            snapshot_seq: 0,
            latest_seq: 1,
            byte_size: seed.len() as u64,
            created_at: now,
            updated_at: now,
            created_by: user_id,
            updated_by: user_id,
        };

        let mut plugins = MockPluginRepository::new();

        plugins.expect_access_path().returning(move |_, _, id| {
            if allow_access {
                Ok(vec![InstanceAccess {
                    id,
                    mode: AccessMode::Public,
                    member: false,
                }])
            } else {
                Ok(Vec::new())
            }
        });

        let authz = Arc::new(AuthorizationService::new(
            Arc::new(MockUserRepository::new()),
            Arc::new(MockTenantRepository::new()),
            Arc::new(plugins),
        ));

        let mut repo = MockLiveObjectRepository::new();
        let rec_get = record.clone();
        let rec_state = record.clone();

        repo.expect_get().returning(move |_, id| {
            if id == object_id {
                Ok(Some(rec_get.clone()))
            } else {
                Ok(None)
            }
        });

        repo.expect_load_state().returning(move |_, id| {
            if id == object_id {
                Ok(Some(LiveObjectState {
                    record: rec_state.clone(),
                    snapshot: None,
                    updates: vec![LiveObjectUpdateRecord {
                        seq: 1,
                        author_id: user_id,
                        update_bytes: seed.clone(),
                        created_at: now,
                    }],
                }))
            } else {
                Ok(None)
            }
        });

        Arc::new(LiveObjectService::new(
            Arc::new(repo),
            Arc::new(MockLiveObjectBus::new()),
            authz,
            None,
            None,
            LiveObjectServiceConfig::default(),
        ))
    }

    #[tokio::test]
    async fn snapshot_route_returns_binary_body_seq_header_and_error_statuses() {
        let user_uuid = Uuid::from_u128(2);
        let object_id = LiveObjectId::from(Uuid::from_u128(4));
        let missing_id = LiveObjectId::from(Uuid::from_u128(5));

        let app: Router = api_router::<Arc<LiveObjectService>>()
            .with_state(test_service(object_id, true))
            .layer(Extension(verifier()))
            .layer(Extension(scoped_tenant()))
            .into();

        // Unauthenticated request returns 401.
        let unauth_req = Request::builder()
            .uri(format!("/api/live/{object_id}"))
            .body(Body::empty())
            .unwrap();

        let unauth_res = app.clone().oneshot(unauth_req).await.unwrap();

        assert_eq!(unauth_res.status(), StatusCode::UNAUTHORIZED);

        // Authenticated 200 OK returns octet-stream, no-store, and x-canopy-live-seq.
        let req = Request::builder()
            .uri(format!("/api/live/{object_id}"))
            .header(header::COOKIE, cookie(user_uuid))
            .body(Body::empty())
            .unwrap();

        let res = app.clone().oneshot(req).await.unwrap();

        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/octet-stream"
        );
        assert_eq!(
            res.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        assert_eq!(res.headers().get("x-canopy-live-seq").unwrap(), "1");

        let body = res.into_body().collect().await.unwrap().to_bytes();

        assert_eq!(
            body.first().copied(),
            Some(canopy_live_crdt::ENGINE_TAG_LORO_V1)
        );

        // Missing ID returns 404.
        let missing_req = Request::builder()
            .uri(format!("/api/live/{missing_id}"))
            .header(header::COOKIE, cookie(user_uuid))
            .body(Body::empty())
            .unwrap();

        let missing_res = app.clone().oneshot(missing_req).await.unwrap();

        assert_eq!(missing_res.status(), StatusCode::NOT_FOUND);

        // Forbidden object returns 403.
        let forbidden_app: Router = api_router::<Arc<LiveObjectService>>()
            .with_state(test_service(object_id, false))
            .layer(Extension(verifier()))
            .layer(Extension(scoped_tenant()))
            .into();

        let forbidden_req = Request::builder()
            .uri(format!("/api/live/{object_id}"))
            .header(header::COOKIE, cookie(user_uuid))
            .body(Body::empty())
            .unwrap();

        let forbidden_res = forbidden_app.oneshot(forbidden_req).await.unwrap();

        assert_eq!(forbidden_res.status(), StatusCode::FORBIDDEN);
    }
}
