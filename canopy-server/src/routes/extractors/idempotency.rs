use axum::{
    extract::FromRequestParts,
    http::{HeaderMap, StatusCode, request::Parts},
};
use canopy_services::rpc::{IdempotencyKey, InvalidIdempotencyKey};
use serde_json::Value;

use crate::routes::ApiError;

pub(crate) const IDEMPOTENCY_KEY_HEADER: &str = "idempotency-key";

const THIRD_PARTY_WEBHOOK_HEADERS: &[&str] = &[
    "webhook-id",
    "svix-id",
    "x-github-delivery",
    "x-gitlab-event-uuid",
    "linear-delivery",
    "x-shopify-webhook-id",
    "x-atlassian-webhook-identifier",
    "i-twilio-idempotency-token",
];

const SLACK_SIGNATURE_HEADER: &str = "x-slack-signature";
const SLACK_TIMESTAMP_HEADER: &str = "x-slack-request-timestamp";

/// Axum extractor requiring a valid `Idempotency-Key` request header.
pub(crate) struct RequiredIdempotencyKey(pub(crate) IdempotencyKey);

impl<S: Send + Sync> FromRequestParts<S> for RequiredIdempotencyKey {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let key = extract_header_key(&parts.headers, IDEMPOTENCY_KEY_HEADER)?.ok_or_else(|| {
            ApiError::new(StatusCode::BAD_REQUEST, "Missing Idempotency-Key header")
        })?;

        Ok(Self(key))
    }
}

/// Axum extractor for an optional `Idempotency-Key` or hashed third-party webhook delivery header.
pub(crate) struct WebhookIdempotencyKey(pub(crate) Option<IdempotencyKey>);

impl<S: Send + Sync> FromRequestParts<S> for WebhookIdempotencyKey {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        if let Some(key) = extract_header_key(&parts.headers, IDEMPOTENCY_KEY_HEADER)? {
            return Ok(Self(Some(key)));
        }

        for &name in THIRD_PARTY_WEBHOOK_HEADERS {
            if let Some(raw) = parts.headers.get(name) {
                let trimmed = raw.as_bytes().trim_ascii();

                if !trimmed.is_empty() {
                    return Ok(Self(Some(IdempotencyKey::from_string("webhook", trimmed))));
                }
            }
        }

        Ok(Self(None))
    }
}

/// Extracts and hashes Slack's top-level `event_id` when Slack webhook headers are present.
pub(crate) fn extract_slack_event_id(
    headers: &HeaderMap,
    payload: &Value,
) -> Option<IdempotencyKey> {
    let is_slack = headers.contains_key(SLACK_SIGNATURE_HEADER)
        || headers.contains_key(SLACK_TIMESTAMP_HEADER);

    if !is_slack {
        return None;
    }

    let event_id = payload.get("event_id")?.as_str()?.trim();

    if event_id.is_empty() {
        return None;
    }

    Some(IdempotencyKey::from_string("webhook", event_id))
}

fn extract_header_key(
    headers: &HeaderMap,
    name: &'static str,
) -> Result<Option<IdempotencyKey>, ApiError> {
    let mut values = headers.get_all(name).iter();

    let Some(raw) = values.next() else {
        return Ok(None);
    };

    if values.next().is_some() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "Multiple idempotency headers are not allowed",
        ));
    }

    let text = raw.to_str().map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "Invalid idempotency header encoding",
        )
    })?;

    let key = IdempotencyKey::try_from(text).map_err(|error| {
        let message = match error {
            InvalidIdempotencyKey::Empty => "Idempotency header must not be empty",
            InvalidIdempotencyKey::TooLong => "Idempotency header exceeds maximum length",
            InvalidIdempotencyKey::InvalidCharacters => {
                "Idempotency header contains invalid characters"
            }
        };

        ApiError::new(StatusCode::BAD_REQUEST, message)
    })?;

    Ok(Some(key))
}

#[cfg(test)]
mod tests {
    use axum::{
        Json, Router,
        body::Body,
        http::{HeaderValue, Request, StatusCode},
        routing::post,
    };
    use http_body_util::BodyExt;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use super::{
        IdempotencyKey, RequiredIdempotencyKey, WebhookIdempotencyKey, extract_slack_event_id,
    };

    async fn echo_webhook(WebhookIdempotencyKey(key): WebhookIdempotencyKey) -> Json<Value> {
        Json(json!({ "key": key.as_ref().map(ToString::to_string) }))
    }

    async fn echo_required(RequiredIdempotencyKey(key): RequiredIdempotencyKey) -> Json<Value> {
        Json(json!({ "key": key.as_str() }))
    }

    #[tokio::test]
    async fn webhook_extractor_prefers_idempotency_key_and_hashes_third_party_headers() {
        let app = Router::new().route("/", post(echo_webhook));

        let none = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(none.status(), StatusCode::OK);

        let body: Value =
            serde_json::from_slice(&none.into_body().collect().await.unwrap().to_bytes()).unwrap();

        assert_eq!(body["key"], Value::Null);

        let both = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .header("Idempotency-Key", "explicit-key")
                    .header("webhook-id", "msg_123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(both.status(), StatusCode::OK);

        let body: Value =
            serde_json::from_slice(&both.into_body().collect().await.unwrap().to_bytes()).unwrap();

        assert_eq!(body["key"], "explicit-key");

        // Explicit Idempotency-Key is strictly validated.
        for invalid in ["", "has space", &"a".repeat(256)] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/")
                        .header("Idempotency-Key", invalid)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();

            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{invalid:?}");
        }

        // Third-party headers with spaces, oversized values, or non-ASCII bytes are hashed cleanly.
        let weird_value = format!("  {} with spaces  ", "x".repeat(300));

        let weird = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .header("webhook-id", &weird_value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(weird.status(), StatusCode::OK);

        let body: Value =
            serde_json::from_slice(&weird.into_body().collect().await.unwrap().to_bytes()).unwrap();

        assert_eq!(
            body["key"],
            IdempotencyKey::from_string("webhook", weird_value.trim()).as_str()
        );

        let non_utf8 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .header(
                        "webhook-id",
                        HeaderValue::from_bytes(&[0xff, 0xfe]).unwrap(),
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(non_utf8.status(), StatusCode::OK);

        let body: Value =
            serde_json::from_slice(&non_utf8.into_body().collect().await.unwrap().to_bytes())
                .unwrap();

        assert_eq!(
            body["key"],
            IdempotencyKey::from_string("webhook", [0xff, 0xfe]).as_str()
        );

        // Empty third-party header is ignored rather than failing the webhook.
        let empty_third_party = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .header("webhook-id", "   ")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(empty_third_party.status(), StatusCode::OK);

        let body: Value = serde_json::from_slice(
            &empty_third_party
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes(),
        )
        .unwrap();

        assert_eq!(body["key"], Value::Null);
    }

    #[tokio::test]
    async fn required_extractor_rejects_missing_provider_only_and_invalid_headers() {
        let app = Router::new().route("/", post(echo_required));

        let missing = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(missing.status(), StatusCode::BAD_REQUEST);

        let webhook_only = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .header("webhook-id", "msg_123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(webhook_only.status(), StatusCode::BAD_REQUEST);

        for invalid in ["", "has space", &"a".repeat(256)] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/")
                        .header("Idempotency-Key", invalid)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();

            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{invalid:?}");
        }

        let non_utf8 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .header(
                        "Idempotency-Key",
                        HeaderValue::from_bytes(&[0xff, 0xfe]).unwrap(),
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(non_utf8.status(), StatusCode::BAD_REQUEST);

        let duplicate = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .header("Idempotency-Key", "key-1")
                    .header("Idempotency-Key", "key-2")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(duplicate.status(), StatusCode::BAD_REQUEST);

        let ok = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .header("Idempotency-Key", "key-123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(ok.status(), StatusCode::OK);

        let body: Value =
            serde_json::from_slice(&ok.into_body().collect().await.unwrap().to_bytes()).unwrap();

        assert_eq!(body["key"], "key-123");
    }

    #[tokio::test]
    async fn webhook_extractor_hashes_all_major_provider_delivery_headers_deterministically() {
        let app = Router::new().route("/", post(echo_webhook));

        for (header, raw) in [
            ("webhook-id", "msg_456"),
            ("svix-id", "msg_svix_1"),
            ("X-GitHub-Delivery", "72d3162e-cc78-11e3-81ab-4c9367dc0958"),
            (
                "X-Gitlab-Event-UUID",
                "11111111-2222-3333-4444-555555555555",
            ),
            ("Linear-Delivery", "lin_delivery_1"),
            ("X-Shopify-Webhook-Id", "shop_wh_1"),
            ("X-Atlassian-Webhook-Identifier", "atl_1"),
            ("I-Twilio-Idempotency-Token", "tw_1"),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/")
                        .header(header, raw)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();

            assert_eq!(response.status(), StatusCode::OK, "{header}");

            let body: Value =
                serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();

            let expected = IdempotencyKey::from_string("webhook", raw);

            assert_eq!(body["key"], expected.as_str(), "{header}");
            assert_eq!(expected.as_str().len(), 36);
        }
    }

    #[test]
    fn extracts_and_hashes_slack_event_id_only_when_slack_headers_are_present() {
        let payload = json!({ "event_id": "Ev0123456789", "type": "event_callback" });
        let empty = axum::http::HeaderMap::new();

        assert_eq!(extract_slack_event_id(&empty, &payload), None);

        let expected = IdempotencyKey::from_string("webhook", "Ev0123456789");

        for (header, value) in [
            ("x-slack-request-timestamp", "1700000000"),
            ("x-slack-signature", "v0=deadbeef"),
        ] {
            let mut slack_headers = axum::http::HeaderMap::new();
            slack_headers.insert(header, value.parse().unwrap());

            assert_eq!(
                extract_slack_event_id(&slack_headers, &payload),
                Some(expected.clone()),
                "{header}"
            );

            for bad_payload in [
                json!({}),
                json!({ "event_id": 123 }),
                json!({ "event_id": "" }),
                json!({ "event_id": "   " }),
            ] {
                assert_eq!(
                    extract_slack_event_id(&slack_headers, &bad_payload),
                    None,
                    "{header} {bad_payload}"
                );
            }
        }
    }
}
