use std::sync::Arc;

use axum::{
    Extension,
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use canopy_protocol::chrono::Utc;
use canopy_server_repositories::{
    tenant::{AuthConfig, MockTenantRepository, Tenant, TenantOidcConfig},
    users::{HumanDetails, MockUserRepository, User, UserDetails, UserRole, UserStatus},
};
use canopy_services::{
    authn::AccountVerifier,
    object_storage::{MockObjectStorage, ObjectKey, ObjectStorageError, ObjectStream},
    user::{UserService, UserServiceError},
};
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;
use uuid::Uuid;

use super::*;
use crate::routes::extractors::session::tests as session;

fn app(mut users: MockUserRepository, role: UserRole) -> axum::Router {
    users.expect_get().returning(move |_, id| {
        let now = Utc::now();

        Ok(Some(User {
            id,
            display_name: "Alice".into(),
            status: UserStatus::Active,
            role,
            revision: 1,
            details: UserDetails::Human(HumanDetails {
                email: "alice@example.com".into(),
                email_verified: true,
            }),
            created_at: now,
        }))
    });

    let mut tenants = MockTenantRepository::new();

    tenants.expect_get().returning(|id| {
        Ok(Some(Tenant {
            id,
            slug: "acme".parse().unwrap(),
            root_plugin_instance: uuid::Uuid::nil().into(),
            auth: AuthConfig::Oidc(TenantOidcConfig {
                issuer_url: "https://idp.example".into(),
                client_id: "canopy".into(),
                client_secret: "secret".into(),
                redirect_uri: "https://canopy.example/api/auth/callback".into(),
                max_age_seconds: None,
            }),
        }))
    });

    let users = Arc::new(users);
    let accounts = AccountVerifier::new(users.clone(), Arc::new(tenants));
    let service = Arc::new(UserService::new(
        users,
        accounts,
        Arc::new(canopy_services::token::TokenGenerator),
        Arc::new(canopy_services::object_storage::MockObjectStorage::new()),
    ));

    axum::Router::from(super::router().with_state(service))
        .layer(Extension(session::verifier()))
        .layer(Extension(session::scoped_tenant()))
}

#[test]
fn profile_conversion_only_exposes_the_public_fields() {
    let response = UserProfile::from(canopy_services::user::UserProfile {
        user_id: uuid::Uuid::from_u128(2).into(),
        kind: canopy_server_repositories::users::UserKind::Human,
        role: canopy_services::user::UserRole::Admin,
        status: canopy_services::user::UserStatus::Active,
        display_name: "Alice".into(),
        email: Some("alice@example.com".into()),
        description: None,
    });

    assert_eq!(
        serde_json::to_value(response).unwrap(),
        json!({"user_id":"00000000-0000-0000-0000-000000000002","kind":"human","role":"admin","status":"active","display_name":"Alice","email":"alice@example.com"})
    );
}

#[test]
fn user_errors_map_to_http_statuses_without_leaking_repository_errors() {
    for (error, status, message) in [
        (
            UserServiceError::NotFound,
            StatusCode::UNAUTHORIZED,
            "Authentication is required",
        ),
        (
            UserServiceError::InactiveUser,
            StatusCode::FORBIDDEN,
            "User is inactive",
        ),
        (
            UserServiceError::Internal(std::io::Error::other("private credentials").into()),
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal server error",
        ),
    ] {
        let error = ApiError::from(error);

        assert_eq!(error.status, status);
        assert_eq!(error.message, message);
    }
}

#[tokio::test]
async fn personal_token_routes_require_session_and_reject_bearer_tokens() {
    let router = app(MockUserRepository::new(), UserRole::Member);

    let anon = Request::builder()
        .method(Method::GET)
        .uri("/api/user/me/tokens")
        .body(Body::empty())
        .unwrap();

    assert_eq!(
        router.clone().oneshot(anon).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );

    let bearer = Request::builder()
        .method(Method::GET)
        .uri("/api/user/me/tokens")
        .header(header::AUTHORIZATION, "Bearer cnp_some-token")
        .body(Body::empty())
        .unwrap();

    assert_eq!(
        router.oneshot(bearer).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn personal_token_crud_enforces_validation_and_role_scopes() {
    let mut users = MockUserRepository::new();

    users.expect_create_api_token().returning(Ok);
    users.expect_list_api_tokens().returning(|_, _| Ok(vec![]));
    users
        .expect_revoke_api_token()
        .returning(|_, _, _, _| Ok(true));

    let router = app(users, UserRole::Member);
    let cookie = session::cookie(Uuid::from_u128(2));

    let invalid_scope = Request::builder()
        .method(Method::POST)
        .uri("/api/user/me/tokens")
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "name": "pat", "scopes": ["api:bogus"] }).to_string(),
        ))
        .unwrap();

    assert_eq!(
        router
            .clone()
            .oneshot(invalid_scope)
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );

    let forbidden_admin_scope = Request::builder()
        .method(Method::POST)
        .uri("/api/user/me/tokens")
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "name": "pat", "scopes": ["api:admin:read"] }).to_string(),
        ))
        .unwrap();

    assert_eq!(
        router
            .clone()
            .oneshot(forbidden_admin_scope)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    let create = Request::builder()
        .method(Method::POST)
        .uri("/api/user/me/tokens")
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "name": "laptop", "scopes": ["api:read", "mcp:access"] }).to_string(),
        ))
        .unwrap();

    let response = router.clone().oneshot(create).await.unwrap();

    assert_eq!(response.status(), StatusCode::CREATED);

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let created: CreatedApiTokenResponse = serde_json::from_slice(&body).unwrap();

    assert!(created.token.starts_with("cnp_"));
    assert_eq!(created.token_info.name, "laptop");

    let list = Request::builder()
        .method(Method::GET)
        .uri("/api/user/me/tokens")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();

    let response = router.clone().oneshot(list).await.unwrap();

    assert_eq!(response.status(), StatusCode::OK);

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let listed: ApiTokenListResponse = serde_json::from_slice(&body).unwrap();

    assert!(listed.tokens.is_empty());

    let revoke = Request::builder()
        .method(Method::DELETE)
        .uri(format!("/api/user/me/tokens/{}", created.token_info.id))
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();

    assert_eq!(
        router.oneshot(revoke).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn get_user_and_batch_users_return_sanitized_profiles() {
    let now = Utc::now();
    let alice_id = UserId::from(Uuid::from_u128(10));
    let agent_id = UserId::from(Uuid::from_u128(11));
    let missing_id = UserId::from(Uuid::from_u128(12));

    let alice = User {
        id: alice_id,
        display_name: "Alice".into(),
        status: UserStatus::Active,
        role: UserRole::Member,
        revision: 1,
        details: UserDetails::Human(HumanDetails {
            email: "alice@example.com".into(),
            email_verified: true,
        }),
        created_at: now,
    };

    let agent = User {
        id: agent_id,
        display_name: "Reviewer".into(),
        status: UserStatus::Active,
        role: UserRole::Member,
        revision: 1,
        details: UserDetails::Agent(canopy_server_repositories::users::AgentDetails {
            description: Some("Code reviewer".into()),
            system_prompt: Some("secret prompt".into()),
            transport: canopy_server_repositories::users::AgentTransportConfig::AcpHttp {
                endpoint_url: "https://internal.local".into(),
                bearer_token: Some("secret-token".into()),
                headers: vec![],
                mcp_token_ttl_seconds: None,
            },
            created_by: Some(alice_id),
        }),
        created_at: now,
    };

    let mut users = MockUserRepository::new();

    {
        let alice = alice.clone();
        users.expect_get().returning(move |_, id| {
            if id == alice_id {
                Ok(Some(alice.clone()))
            } else {
                Ok(None)
            }
        });
    }

    {
        let alice = alice.clone();
        let agent = agent.clone();
        users
            .expect_query()
            .times(1)
            .withf(move |_, query| {
                query.ids.as_deref() == Some(&[alice_id, agent_id][..])
                    && query.membership.is_none()
                    && query.include_inactive
            })
            .returning(move |_, _| {
                Ok(canopy_server_repositories::users::UserPage {
                    users: vec![alice.clone(), agent.clone()],
                    next: None,
                })
            });
    }

    let users = Arc::new(users);
    let accounts = AccountVerifier::new(users.clone(), Arc::new(MockTenantRepository::new()));

    let service = Arc::new(UserService::new(
        users,
        accounts,
        Arc::new(canopy_services::token::TokenGenerator),
        Arc::new(canopy_services::object_storage::MockObjectStorage::new()),
    ));

    let router = axum::Router::from(super::router().with_state(service))
        .layer(Extension(session::verifier()))
        .layer(Extension(session::scoped_tenant()));

    let cookie = session::cookie(Uuid::from_u128(2));

    let get_ok = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/users/{}", Uuid::from(alice_id)))
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();

    let resp = router.clone().oneshot(get_ok).await.unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );

    let body: serde_json::Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();

    assert_eq!(body["display_name"], json!("Alice"));
    assert_eq!(body["email"], json!("alice@example.com"));

    let get_missing = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/users/{}", Uuid::from(missing_id)))
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();

    assert_eq!(
        router.clone().oneshot(get_missing).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );

    let batch = Request::builder()
        .method(Method::POST)
        .uri("/api/users/batch")
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "user_ids": [Uuid::from(alice_id), Uuid::from(agent_id)] }).to_string(),
        ))
        .unwrap();

    let batch_resp = router.oneshot(batch).await.unwrap();

    assert_eq!(batch_resp.status(), StatusCode::OK);

    let batch_body: serde_json::Value =
        serde_json::from_slice(&batch_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();

    assert_eq!(batch_body["users"].as_array().unwrap().len(), 2);
    assert_eq!(batch_body["users"][1]["kind"], json!("agent"));
    assert_eq!(
        batch_body["users"][1]["description"],
        json!("Code reviewer")
    );
    assert!(batch_body["users"][1].get("system_prompt").is_none());
}

#[tokio::test]
async fn get_user_photo_streams_image_with_security_headers_and_maps_errors() {
    let tenant_id = canopy_protocol::TenantId::from(Uuid::from_u128(1));
    let png_user_id = UserId::from(Uuid::from_u128(10));
    let chunked_user_id = UserId::from(Uuid::from_u128(11));
    let missing_user_id = UserId::from(Uuid::from_u128(12));
    let error_user_id = UserId::from(Uuid::from_u128(13));
    let bad_header_user_id = UserId::from(Uuid::from_u128(14));

    let png_key: ObjectKey = format!("{tenant_id}/{png_user_id}").parse().unwrap();
    let chunked_key: ObjectKey = format!("{tenant_id}/{chunked_user_id}").parse().unwrap();
    let missing_key: ObjectKey = format!("{tenant_id}/{missing_user_id}").parse().unwrap();
    let error_key: ObjectKey = format!("{tenant_id}/{error_user_id}").parse().unwrap();
    let bad_header_key: ObjectKey = format!("{tenant_id}/{bad_header_user_id}").parse().unwrap();

    let mut storage = MockObjectStorage::new();

    storage.expect_get().returning(move |key| {
        if *key == png_key {
            Ok(Some(ObjectStream::from_bytes(
                "image/png",
                &b"\x89PNG\r\n\x1a\n"[..],
            )))
        } else if *key == chunked_key {
            let stream = futures_util::stream::iter([
                Ok(axum::body::Bytes::from_static(b"webp-")),
                Ok(axum::body::Bytes::from_static(b"data")),
            ]);

            Ok(Some(ObjectStream::new(
                "image/webp",
                None,
                Box::pin(stream),
            )))
        } else if *key == missing_key {
            Ok(None)
        } else if *key == error_key {
            Err(ObjectStorageError::Storage(anyhow::anyhow!(
                "private bucket credentials"
            )))
        } else if *key == bad_header_key {
            Ok(Some(ObjectStream::from_bytes(
                "image/png\r\nX-Injected: 1",
                &b"png"[..],
            )))
        } else {
            Ok(None)
        }
    });

    let mut users = MockUserRepository::new();

    users.expect_get().returning(|_, id| {
        let now = Utc::now();

        Ok(Some(User {
            id,
            display_name: "Alice".into(),
            status: UserStatus::Active,
            role: UserRole::Member,
            revision: 1,
            details: UserDetails::Human(HumanDetails {
                email: "alice@example.com".into(),
                email_verified: true,
            }),
            created_at: now,
        }))
    });

    let users = Arc::new(users);
    let accounts = AccountVerifier::new(users.clone(), Arc::new(MockTenantRepository::new()));

    let service = Arc::new(UserService::new(
        users,
        accounts,
        Arc::new(canopy_services::token::TokenGenerator),
        Arc::new(storage),
    ));

    let router = axum::Router::from(super::router().with_state(service))
        .layer(Extension(session::verifier()))
        .layer(Extension(session::scoped_tenant()));

    let cookie = session::cookie(Uuid::from_u128(2));

    let unauth = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/users/{}/photo", Uuid::from(png_user_id)))
        .body(Body::empty())
        .unwrap();

    assert_eq!(
        router.clone().oneshot(unauth).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );

    let invalid_id = Request::builder()
        .method(Method::GET)
        .uri("/api/users/not-a-uuid/photo")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();

    assert_eq!(
        router.clone().oneshot(invalid_id).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );

    let ok_request = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/users/{}/photo", Uuid::from(png_user_id)))
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();

    let ok_response = router.clone().oneshot(ok_request).await.unwrap();

    assert_eq!(ok_response.status(), StatusCode::OK);

    assert_eq!(
        ok_response.headers().get(header::CONTENT_TYPE).unwrap(),
        "image/png"
    );

    assert_eq!(
        ok_response.headers().get(header::CONTENT_LENGTH).unwrap(),
        "8"
    );

    assert_eq!(
        ok_response.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );

    assert_eq!(
        ok_response
            .headers()
            .get(header::X_CONTENT_TYPE_OPTIONS)
            .unwrap(),
        "nosniff"
    );

    assert_eq!(
        ok_response.headers().get(header::X_FRAME_OPTIONS).unwrap(),
        "DENY"
    );

    assert_eq!(
        ok_response.headers().get(header::REFERRER_POLICY).unwrap(),
        "no-referrer"
    );

    assert_eq!(
        ok_response
            .headers()
            .get("cross-origin-resource-policy")
            .unwrap(),
        "same-origin"
    );

    assert_eq!(
        ok_response
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .unwrap(),
        "sandbox; default-src 'none'; frame-ancestors 'none'"
    );

    let ok_bytes = ok_response.into_body().collect().await.unwrap().to_bytes();

    assert_eq!(ok_bytes.as_ref(), b"\x89PNG\r\n\x1a\n");

    let chunked_request = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/users/{}/photo", Uuid::from(chunked_user_id)))
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();

    let chunked_response = router.clone().oneshot(chunked_request).await.unwrap();

    assert_eq!(chunked_response.status(), StatusCode::OK);

    assert_eq!(
        chunked_response
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap(),
        "image/webp"
    );

    assert!(
        chunked_response
            .headers()
            .get(header::CONTENT_LENGTH)
            .is_none()
    );

    let chunked_bytes = chunked_response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();

    assert_eq!(chunked_bytes.as_ref(), b"webp-data");

    let missing_request = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/users/{}/photo", Uuid::from(missing_user_id)))
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();

    let missing_response = router.clone().oneshot(missing_request).await.unwrap();

    assert_eq!(missing_response.status(), StatusCode::NOT_FOUND);

    let missing_body: serde_json::Value = serde_json::from_slice(
        &missing_response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();

    assert_eq!(
        missing_body,
        json!({ "code": 404, "message": "User profile photo not found" })
    );

    let error_request = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/users/{}/photo", Uuid::from(error_user_id)))
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();

    let error_response = router.clone().oneshot(error_request).await.unwrap();

    assert_eq!(error_response.status(), StatusCode::INTERNAL_SERVER_ERROR);

    let error_body: serde_json::Value = serde_json::from_slice(
        &error_response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();

    assert_eq!(
        error_body,
        json!({ "code": 500, "message": "Internal server error" })
    );

    let bad_header_request = Request::builder()
        .method(Method::GET)
        .uri(format!(
            "/api/users/{}/photo",
            Uuid::from(bad_header_user_id)
        ))
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();

    assert_eq!(
        router.oneshot(bad_header_request).await.unwrap().status(),
        StatusCode::INTERNAL_SERVER_ERROR
    );
}
