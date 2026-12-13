use std::sync::Arc;

use super::{SessionTokenConfig, SessionTokenIssuer};

pub(super) fn session_tokens() -> Arc<SessionTokenIssuer> {
    Arc::new(
        SessionTokenIssuer::new(
            SessionTokenConfig {
                issuer: "https://canopy.example.com".into(),
                audience: "canopy-web".into(),
                key_id: "session-test".into(),
                lifetime_seconds: 3600,
            },
            include_bytes!("testdata/session_private.pem"),
            include_bytes!("testdata/session_public.pem"),
        )
        .unwrap(),
    )
}
