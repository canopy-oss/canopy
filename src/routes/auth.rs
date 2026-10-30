use std::sync::Arc;

use axum::{
    extract::{FromRef, FromRequestParts},
    http::request::Parts,
};
#[cfg(feature = "server")]
use axum_extra::extract::CookieJar;
use canopy_server_repositories::{
    object_store::ObjectRepository,
    tenant::TenantId,
    users::{UserId, UserRepository},
};
use dioxus::prelude::*;
use jsonwebtoken::{DecodingKey, Validation};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct User {
    pub id: Uuid,
    pub display_name: String,
    pub email: String,
}

#[get("/api/user/me", cookies: CookieJar, user_service: UserService)]
pub async fn get_current_user() -> Result<Option<User>> {
    todo!()

    //user_service.user_profile(tenant_id, user_id).await
}

#[derive(Clone)]
struct UserService {
    storage: Arc<dyn UserRepository + 'static + Send + Sync>,
}

impl UserService {
    pub async fn user_profile(&self, tenant_id: TenantId, user_id: UserId) -> Result<Option<User>> {
        todo!();
        self.storage
            .get(tenant_id, user_id)
            .await
            .map_err(|e| e.into())
            .map(|user| {
                user.map(|user| User {
                    id: user.id.into(),
                    display_name: user.profile.display_name,
                    email: user.profile.email,
                })
            })
    }
}

struct CanopySession {
    tenant_id: TenantId,
    user_id: UserId,
}

#[derive(Clone)]
struct AuthService {
    decoding_key: DecodingKey,
    validation: Validation,
    storage: Arc<dyn ObjectRepository + 'static + Send + Sync>,
}

impl AuthService {
    pub async fn validate_jwt(&self, data: &str) -> Result<CanopySession> {
        todo!()
    }
}

impl<S: Send + Sync> FromRequestParts<S> for CanopySession
where
    AuthService: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = StatusCode;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let auth_service = AuthService::from_ref(state);
        let cookies = CookieJar::from_headers(&parts.headers);

        let Some(jwt) = cookies.get("__Host-canopy_session") else {
            return Err(StatusCode::UNAUTHORIZED);
        };

        auth_service
            .validate_jwt(jwt.value())
            .await
            .map_err(|_| StatusCode::UNAUTHORIZED)
    }
}

use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    // Standard JWT claims
    #[serde(rename = "iss")]
    pub issuer: String,

    #[serde(rename = "sub")]
    pub subject: String,

    #[serde(rename = "aud")]
    pub audience: String,

    #[serde(rename = "iat")]
    pub issued_at: u64,

    #[serde(rename = "exp")]
    pub expires_at: u64,

    #[serde(rename = "jti")]
    pub jwt_id: Uuid,

    #[serde(rename = "tid")]
    pub tenant_id: TenantId,

    // Canopy-specific claims
    pub token: TokenUse,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "token_use", rename_all = "snake_case")]
pub enum TokenUse {
    // Interactive user session, authenticated via OIDC.
    // Stored in a Secure, HttpOnly cookie.
    WebSession {
        #[serde(rename = "sid")]
        session_id: Uuid,
    },

    // PAT-style token for users, service accounts,
    // CLI applications, and automation.
    System {
        client_id: String,
        credential_id: Uuid,
        scope: String,
    },

    // DPoP-bound token for a sandboxed plugin iframe.
    PluginIframe {
        client_id: String,
        plugin_id: String,
        plugin_instance_id: Uuid,
        scope: String,

        #[serde(rename = "act")]
        actor: Actor,

        #[serde(rename = "cnf")]
        confirmation: Confirmation,
    },
}

// RFC 8693: identifies the actor exercising
// delegated authority on behalf of the subject.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Actor {
    #[serde(rename = "sub")]
    pub subject: String,
}

// RFC 9449: binds the JWT to a DPoP public key.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Confirmation {
    // Base64url-encoded SHA-256 JWK thumbprint.
    #[serde(rename = "jkt")]
    pub json_web_key_thumbprint: String,
}
