use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use mockall::Sequence;

use super::*;
use crate::services::{
    credentials::{Credentials, MockCredentialStore},
    oauth::{AuthorizeOptions, MockOAuthClient},
    profiles::{MockProfileStore, Profile},
};

fn sample_credentials(token: &str, expires_at: SystemTime) -> Credentials {
    Credentials {
        access_token: token.parse().unwrap(),
        refresh_token: format!("refresh-{token}"),
        expires_at,
    }
}

#[tokio::test]
async fn login_saves_credentials_and_upserts_profile() {
    let name: ProfileName = "work".parse().unwrap();
    let origin: ServerOrigin = "https://acme.canopy.example".parse().unwrap();

    let mut profiles = MockProfileStore::new();
    let mut store = MockCredentialStore::new();
    let mut oauth = MockOAuthClient::new();

    let returned = sample_credentials("tok-1", SystemTime::now() + Duration::from_secs(3600));

    profiles.expect_get().times(2).returning(|_| Ok(None));

    oauth
        .expect_authorize()
        .once()
        .returning(move |_, _| Ok(returned.clone()));

    store
        .expect_save()
        .once()
        .withf(|prof, orig, creds| {
            prof.as_str() == "work"
                && orig.as_str() == "https://acme.canopy.example"
                && creds.access_token.as_str() == "tok-1"
        })
        .returning(|_, _, _| Ok(()));

    profiles
        .expect_upsert()
        .once()
        .withf(|profile| {
            profile.name.as_str() == "work"
                && profile.server.as_str() == "https://acme.canopy.example"
                && profile.label.as_deref() == Some("Acme")
        })
        .returning(|_| Ok(()));

    let login = LoginService::new(Arc::new(profiles), Arc::new(store), Arc::new(oauth));

    let profile = login
        .login(
            &name,
            &origin,
            Some("Acme".to_owned()),
            AuthorizeOptions::default(),
        )
        .await
        .unwrap();

    assert_eq!(profile.name, name);
    assert_eq!(profile.server, origin);
}

#[tokio::test]
async fn login_rejects_server_conflict_when_credentials_exist() {
    let name: ProfileName = "work".parse().unwrap();
    let existing_origin: ServerOrigin = "https://old.canopy.example".parse().unwrap();
    let new_origin: ServerOrigin = "https://new.canopy.example".parse().unwrap();

    let mut profiles = MockProfileStore::new();
    let mut store = MockCredentialStore::new();
    let oauth = MockOAuthClient::new();

    let existing_profile = Profile {
        name: name.clone(),
        server: existing_origin,
        label: None,
    };

    profiles
        .expect_get()
        .once()
        .returning(move |_| Ok(Some(existing_profile.clone())));

    let stored = sample_credentials("tok-1", SystemTime::now() + Duration::from_secs(3600));

    store
        .expect_load()
        .once()
        .returning(move |_, _| Ok(stored.clone()));

    let login = LoginService::new(Arc::new(profiles), Arc::new(store), Arc::new(oauth));

    let err = login
        .login(&name, &new_origin, None, AuthorizeOptions::default())
        .await
        .unwrap_err();

    assert!(matches!(err, LoginError::ServerConflict(conflict) if conflict == name));
}

#[tokio::test]
async fn refreshing_token_provider_rotates_and_persists_expiring_credentials() {
    let name: ProfileName = "work".parse().unwrap();
    let origin: ServerOrigin = "https://acme.canopy.example".parse().unwrap();

    let mut seq = Sequence::new();
    let mut store = MockCredentialStore::new();
    let mut oauth = MockOAuthClient::new();

    let expired = sample_credentials("old-tok", SystemTime::now() + Duration::from_secs(10));
    let refreshed = sample_credentials("new-tok", SystemTime::now() + Duration::from_secs(3600));

    store
        .expect_load()
        .once()
        .in_sequence(&mut seq)
        .returning(move |_, _| Ok(expired.clone()));

    oauth
        .expect_refresh()
        .once()
        .in_sequence(&mut seq)
        .withf(|_, refresh| refresh == "refresh-old-tok")
        .returning(move |_, _| Ok(refreshed.clone()));

    store
        .expect_save()
        .once()
        .in_sequence(&mut seq)
        .withf(|_, _, creds| creds.access_token.as_str() == "new-tok")
        .returning(|_, _, _| Ok(()));

    let provider = RefreshingTokenProvider::new(name, origin, Arc::new(store), Arc::new(oauth));

    let first = provider.access_token().await.unwrap();
    let second = provider.access_token().await.unwrap();

    assert_eq!(first.as_str(), "new-tok");
    assert_eq!(second.as_str(), "new-tok");
}

#[tokio::test]
async fn refreshing_token_provider_revokes_before_clearing_credentials() {
    let name: ProfileName = "work".parse().unwrap();
    let origin: ServerOrigin = "https://acme.canopy.example".parse().unwrap();

    let mut seq = Sequence::new();
    let mut store = MockCredentialStore::new();
    let mut oauth = MockOAuthClient::new();

    let stored = sample_credentials("tok-1", SystemTime::now() + Duration::from_secs(3600));

    store
        .expect_load()
        .once()
        .in_sequence(&mut seq)
        .returning(move |_, _| Ok(stored.clone()));

    oauth
        .expect_revoke()
        .once()
        .in_sequence(&mut seq)
        .returning(|_, _| Ok(()));

    store
        .expect_clear()
        .once()
        .in_sequence(&mut seq)
        .returning(|_, _| Ok(()));

    let provider = RefreshingTokenProvider::new(name, origin, Arc::new(store), Arc::new(oauth));

    provider.revoke().await.unwrap();
}

#[tokio::test]
async fn refreshing_token_provider_invalidate_forces_refresh_of_fresh_token() {
    let name: ProfileName = "work".parse().unwrap();
    let origin: ServerOrigin = "https://acme.canopy.example".parse().unwrap();

    let mut seq = Sequence::new();
    let mut store = MockCredentialStore::new();
    let mut oauth = MockOAuthClient::new();

    let fresh = sample_credentials("tok-1", SystemTime::now() + Duration::from_secs(3600));
    let refreshed = sample_credentials("tok-2", SystemTime::now() + Duration::from_secs(3600));

    let fresh_first = fresh.clone();
    store
        .expect_load()
        .once()
        .in_sequence(&mut seq)
        .returning(move |_, _| Ok(fresh_first.clone()));

    let fresh_second = fresh.clone();
    store
        .expect_load()
        .once()
        .in_sequence(&mut seq)
        .returning(move |_, _| Ok(fresh_second.clone()));

    let refreshed_copy = refreshed.clone();
    oauth
        .expect_refresh()
        .once()
        .in_sequence(&mut seq)
        .withf(|_, rt| rt == "refresh-tok-1")
        .returning(move |_, _| Ok(refreshed_copy.clone()));

    store
        .expect_save()
        .once()
        .in_sequence(&mut seq)
        .withf(|_, _, creds| creds.access_token.as_str() == "tok-2")
        .returning(|_, _, _| Ok(()));

    let provider = RefreshingTokenProvider::new(name, origin, Arc::new(store), Arc::new(oauth));

    let first = provider.access_token().await.unwrap();
    assert_eq!(first.as_str(), "tok-1");

    provider.invalidate(&first);

    let second = provider.access_token().await.unwrap();
    assert_eq!(second.as_str(), "tok-2");
}
