use canopy_server_repositories::{tenant::TenantId, users::UserId};
use chrono::{DateTime, Utc};
use jsonwebtoken::{
    Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, decode_header, encode,
};
use openidconnect::url::Url;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::AuthenticationServiceError;

#[cfg(test)]
mod tests;

/// Canopy session claims. Upstream tokens and claims are never forwarded as an app session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionClaims {
    #[serde(rename = "iss")]
    pub issuer: String,
    #[serde(rename = "sub")]
    pub subject: String,
    #[serde(rename = "aud")]
    pub audience: String,
    #[serde(rename = "iat")]
    pub issued_at: i64,
    #[serde(rename = "exp")]
    pub expires_at: i64,
    #[serde(rename = "jti")]
    pub token_id: Uuid,
    pub tenant_id: TenantId,
    pub identity_provider_issuer: String,
    #[serde(rename = "auth_time")]
    pub authentication_time: i64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionTokenConfig {
    pub issuer: String,
    pub audience: String,
    pub key_id: String,
    pub lifetime_seconds: u32,
}

pub struct SessionTokenIssuer {
    config: SessionTokenConfig,
    key: EncodingKey,
    verifier: SessionTokenVerifier,
}

#[derive(Clone)]
pub struct SessionTokenVerifier {
    config: SessionTokenConfig,
    key: DecodingKey,
}

#[derive(Clone, Debug)]
pub struct VerifiedSession {
    pub tenant_id: TenantId,
    pub user_id: UserId,
    pub claims: SessionClaims,
}

impl SessionTokenVerifier {
    pub fn verify(&self, token: &str) -> Result<VerifiedSession, AuthenticationServiceError> {
        let header =
            decode_header(token).map_err(|_| AuthenticationServiceError::InvalidSessionToken)?;

        if header.alg != Algorithm::EdDSA
            || header.typ.as_deref() != Some("canopy-session+jwt")
            || header.kid.as_deref() != Some(self.config.key_id.as_str())
        {
            return Err(AuthenticationServiceError::InvalidSessionToken);
        }

        let mut validation = Validation::new(Algorithm::EdDSA);
        validation.set_issuer(&[self.config.issuer.as_str()]);
        validation.set_audience(&[self.config.audience.as_str()]);
        validation.set_required_spec_claims(&["iss", "sub", "aud", "iat", "exp", "jti"]);
        validation.leeway = 0;
        let claims = decode::<SessionClaims>(token, &self.key, &validation)
            .map_err(|_| AuthenticationServiceError::InvalidSessionToken)?
            .claims;
        let now = Utc::now().timestamp();

        if claims.issued_at < 0
            || claims.issued_at > now + 60
            || claims.expires_at <= now
            || claims.expires_at <= claims.issued_at
            || claims.expires_at.saturating_sub(claims.issued_at)
                > i64::from(self.config.lifetime_seconds)
            || claims.authentication_time < 0
            || claims.authentication_time > claims.issued_at.saturating_add(60)
        {
            return Err(AuthenticationServiceError::InvalidSessionToken);
        }

        let user_id = claims
            .subject
            .strip_prefix("user:")
            .and_then(|id| id.parse().ok())
            .ok_or(AuthenticationServiceError::InvalidSessionToken)?;

        Ok(VerifiedSession {
            tenant_id: claims.tenant_id,
            user_id,
            claims,
        })
    }
}

impl SessionTokenIssuer {
    /// Load a persistent Ed25519 key pair. EdDSA is fixed by application policy, never by input.
    pub fn new(
        config: SessionTokenConfig,
        private_key_pem: &[u8],
        public_key_pem: &[u8],
    ) -> Result<Self, AuthenticationServiceError> {
        let issuer = Url::parse(&config.issuer)
            .map_err(|_| AuthenticationServiceError::InvalidSessionConfiguration)?;
        let local_development = issuer.scheme() == "http"
            && matches!(issuer.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));

        if (!super::login::is_secure_url(&issuer) && !local_development)
            || issuer.query().is_some()
            || issuer.fragment().is_some()
            || !issuer.username().is_empty()
            || issuer.password().is_some()
            || config.audience.trim().is_empty()
            || config.key_id.trim().is_empty()
            || config.lifetime_seconds == 0
        {
            return Err(AuthenticationServiceError::InvalidSessionConfiguration);
        }

        let key = EncodingKey::from_ed_pem(private_key_pem)
            .map_err(|_| AuthenticationServiceError::InvalidSessionConfiguration)?;
        let verifier = SessionTokenVerifier {
            key: DecodingKey::from_ed_pem(public_key_pem)
                .map_err(|_| AuthenticationServiceError::InvalidSessionConfiguration)?,
            config: config.clone(),
        };
        let issuer = Self {
            config,
            key,
            verifier,
        };

        // Verify the key is usable at startup rather than failing after a user's login.
        let (probe, _) = issuer
            .issue(
                Uuid::nil().into(),
                Uuid::nil().into(),
                issuer.config.issuer.clone(),
                Utc::now(),
            )
            .map_err(|_| AuthenticationServiceError::InvalidSessionConfiguration)?;
        issuer
            .verifier
            .verify(&probe)
            .map_err(|_| AuthenticationServiceError::InvalidSessionConfiguration)?;

        Ok(issuer)
    }

    pub fn verifier(&self) -> SessionTokenVerifier {
        self.verifier.clone()
    }

    pub(super) fn issue(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        identity_provider_issuer: String,
        authentication_time: DateTime<Utc>,
    ) -> Result<(String, DateTime<Utc>), AuthenticationServiceError> {
        let issued_at = Utc::now();
        let expires_at =
            issued_at + chrono::Duration::seconds(i64::from(self.config.lifetime_seconds));
        let claims = SessionClaims {
            issuer: self.config.issuer.clone(),
            subject: format!("user:{user_id}"),
            audience: self.config.audience.clone(),
            issued_at: issued_at.timestamp(),
            expires_at: expires_at.timestamp(),
            token_id: Uuid::new_v4(),
            tenant_id,
            identity_provider_issuer,
            authentication_time: authentication_time.timestamp(),
        };
        let token = encode(&self.header(), &claims, &self.key)
            .map_err(|_| AuthenticationServiceError::SessionSigning)?;

        Ok((token, expires_at))
    }

    fn header(&self) -> Header {
        let mut header = Header::new(Algorithm::EdDSA);
        header.typ = Some("canopy-session+jwt".into());
        header.kid = Some(self.config.key_id.clone());

        header
    }
}
