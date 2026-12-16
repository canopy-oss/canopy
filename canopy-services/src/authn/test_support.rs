use std::sync::{Arc, Mutex};

use canopy_server_repositories::{
    session::{MockSessionRepository, Session},
    tenant::{AuthConfig, MockTenantRepository, Tenant, TenantOidcConfig},
    users::{MockUserRepository, Profile, User, UserRole, UserStatus},
};
use chrono::Utc;

use super::{AccountVerifier, SessionConfig, SessionService};

pub(super) fn active_users() -> Arc<MockUserRepository> {
    let mut users = MockUserRepository::new();

    users.expect_get().returning(|_, id| {
        let now = Utc::now();

        Ok(Some(User {
            id,
            kind: canopy_server_repositories::users::UserKind::Human,
            status: UserStatus::Active,
            role: UserRole::Member,
            revision: 1,
            profile: Profile {
                display_name: "Alice".into(),
                email: "alice@example.com".into(),
                email_verified: true,
                avatar_url: None,
            },
            description: None,
            created_by: None,
            created_at: now,
            profile_synced_at: now,
        }))
    });

    Arc::new(users)
}

pub(super) fn enabled_tenants() -> Arc<MockTenantRepository> {
    let mut tenants = MockTenantRepository::new();

    tenants.expect_get().returning(|id| {
        Ok(Some(Tenant {
            id,
            slug: "acme".parse().unwrap(),
            root_plugin_instance: None,
            auth: AuthConfig::Oidc(TenantOidcConfig {
                issuer_url: "https://idp.example".into(),
                client_id: "canopy".into(),
                client_secret: "secret".into(),
                redirect_uri: "https://canopy.example/api/auth/callback".into(),
                max_age_seconds: None,
            }),
        }))
    });

    Arc::new(tenants)
}

pub(super) fn session_tokens() -> Arc<SessionService> {
    let mut repo = MockSessionRepository::new();
    let stored = Arc::new(Mutex::new(None::<Session>));
    let writer = stored.clone();

    repo.expect_create().returning(move |session| {
        *writer.lock().unwrap() = Some(session);

        Ok(())
    });

    repo.expect_find().returning(move |hash| {
        Ok(stored
            .lock()
            .unwrap()
            .clone()
            .filter(|s| s.token_hash == hash))
    });

    Arc::new(
        SessionService::new(
            Arc::new(repo),
            AccountVerifier::new(active_users(), enabled_tenants()),
            SessionConfig::default(),
        )
        .unwrap(),
    )
}
