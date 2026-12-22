use axum::{
    Json,
    body::{Body, Bytes},
    extract::{FromRequest, FromRequestParts, Path, Request},
    http::{StatusCode, header},
};
use canopy_services::webhook::WebhookToken;
use serde_json::{Map, Value};

use crate::routes::ApiError;

/// Extracts a webhook path token into a zeroizing [`WebhookToken`] and parses the JSON body
/// (defaulting empty bodies to `{}`).
pub(crate) struct WebhookRequest {
    pub(crate) token: WebhookToken,
    pub(crate) payload: Value,
}

impl<S> FromRequest<S> for WebhookRequest
where
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let (mut parts, body) = req.into_parts();

        let Path(raw_token) = Path::<String>::from_request_parts(&mut parts, state)
            .await
            .map_err(|_| ApiError::new(StatusCode::NOT_FOUND, "Webhook not found"))?;

        if raw_token.is_empty() {
            return Err(ApiError::new(StatusCode::NOT_FOUND, "Webhook not found"));
        }

        let token = WebhookToken::from(raw_token);
        let content_type = parts.headers.get(header::CONTENT_TYPE).cloned();

        let bytes = Bytes::from_request(Request::from_parts(parts, body), state)
            .await
            .map_err(|error| {
                let message = if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
                    "Body too large"
                } else {
                    "Invalid request body"
                };

                ApiError::new(error.status(), message)
            })?;

        if bytes.is_empty() {
            return Ok(Self {
                token,
                payload: Value::Object(Map::new()),
            });
        }

        let mut rebuilt = Request::new(Body::from(bytes));

        if let Some(content_type) = content_type {
            rebuilt
                .headers_mut()
                .insert(header::CONTENT_TYPE, content_type);
        }

        let Json(payload) = Json::<Value>::from_request(rebuilt, state)
            .await
            .map_err(ApiError::from)?;

        Ok(Self { token, payload })
    }
}

#[cfg(test)]
mod tests {
    use axum::{
        Json, Router,
        body::Body,
        http::{Request, StatusCode, header},
        routing::post,
    };
    use http_body_util::BodyExt;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use super::WebhookRequest;

    async fn echo(request: WebhookRequest) -> Json<Value> {
        Json(json!({
            "token": request.token.as_str(),
            "token_debug": format!("{:?}", request.token),
            "payload": request.payload,
        }))
    }

    fn test_router() -> Router {
        Router::new().route("/webhooks/{token}", post(echo))
    }

    #[tokio::test]
    async fn extracts_zeroizing_token_and_defaults_empty_body_to_empty_object() {
        let response = test_router()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/webhooks/cwh_secret_123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body: Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();

        assert_eq!(
            body,
            json!({
                "token": "cwh_secret_123",
                "token_debug": "WebhookToken([redacted])",
                "payload": {},
            })
        );
    }

    #[tokio::test]
    async fn parses_valid_json_and_json_suffix_content_types() {
        for content_type in [
            "application/json",
            "application/json; charset=utf-8",
            "application/vnd.custom+json",
        ] {
            let response = test_router()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/webhooks/cwh_secret_123")
                        .header(header::CONTENT_TYPE, content_type)
                        .body(Body::from(r#"{"text":"hello"}"#))
                        .unwrap(),
                )
                .await
                .unwrap();

            assert_eq!(response.status(), StatusCode::OK);

            let body: Value =
                serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();

            assert_eq!(body["payload"], json!({ "text": "hello" }));
        }
    }

    #[tokio::test]
    async fn rejects_missing_path_param_with_not_found() {
        let app = Router::new().route("/webhooks", post(echo));

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/webhooks")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn rejects_non_json_missing_content_type_and_malformed_json() {
        let missing_ct = test_router()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/webhooks/cwh_secret_123")
                    .body(Body::from(r#"{"text":"hello"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(missing_ct.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

        let wrong_ct = test_router()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/webhooks/cwh_secret_123")
                    .header(header::CONTENT_TYPE, "text/plain")
                    .body(Body::from("hello"))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(wrong_ct.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

        let bad_json = test_router()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/webhooks/cwh_secret_123")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("{not json"))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(bad_json.status(), StatusCode::BAD_REQUEST);
    }
}
