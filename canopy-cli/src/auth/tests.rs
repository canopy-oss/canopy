use super::*;

fn test_profiles() -> MockProfileStore {
    let mut store = MockProfileStore::new();

    store.expect_lock().once().returning(|| Ok(Box::new(())));

    store.expect_read().once().returning(|| {
        Ok(toml::from_str(
            r#"
active_profile="work"
[profiles.work]
server="https://example.com"
[profiles.personal]
server="https://home.example"
"#,
        )
        .unwrap())
    });

    store
}

fn credentials(token: &str) -> Credentials {
    Credentials {
        access_token: token.parse().unwrap(),
        refresh_token: format!("{token}-refresh"),
        expires_at: SystemTime::now() + Duration::from_secs(900),
    }
}

#[tokio::test]
async fn refreshes_and_persists_rotated_credentials_before_use() {
    let mut store = MockCredentialStore::new();
    let mut oauth = MockOAuthClient::new();

    let profiles = test_profiles();

    store.expect_load().once().return_once(move |name, origin| {
        assert_eq!(name.to_string(), "work");
        assert_eq!(origin.as_str(), "https://example.com");

        let mut old = credentials("old");
        old.expires_at = SystemTime::now();

        Ok(old)
    });

    oauth.expect_refresh().once().returning(|_, token| {
        assert_eq!(token, "old-refresh");

        Ok(credentials("new"))
    });

    store.expect_save().once().returning(|name, _, value| {
        assert_eq!(name.to_string(), "work");
        assert_eq!(value.refresh_token, "new-refresh");

        Ok(())
    });

    let service = AuthService::new(Arc::new(profiles), Arc::new(store), Arc::new(oauth));

    let credential = service.profile_credential(None).await.unwrap();

    assert_eq!(credential.origin.as_str(), "https://example.com");
    assert_eq!(credential.token.as_str(), "new");
}

#[tokio::test]
async fn logout_revokes_before_removing_credentials() {
    let mut store = MockCredentialStore::new();
    let mut oauth = MockOAuthClient::new();
    let mut order = mockall::Sequence::new();

    let profiles = test_profiles();

    store.expect_load().once().returning(|name, origin| {
        assert_eq!(name.to_string(), "personal");
        assert_eq!(origin.as_str(), "https://home.example");

        Ok(credentials("current"))
    });

    oauth
        .expect_revoke()
        .once()
        .in_sequence(&mut order)
        .returning(|_, _| Ok(()));

    store
        .expect_clear()
        .once()
        .in_sequence(&mut order)
        .returning(|name, _| {
            assert_eq!(name.to_string(), "personal");

            Ok(())
        });

    let service = AuthService::new(Arc::new(profiles), Arc::new(store), Arc::new(oauth));

    service
        .logout(Some(&"personal".parse().unwrap()))
        .await
        .unwrap();
}

#[tokio::test]
async fn profile_selection_and_independent_logins() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cli");
    let profiles = Arc::new(config::FileProfiles::new(Some(path.clone())));
    let mut store = MockCredentialStore::new();
    let mut oauth = MockOAuthClient::new();
    let server = "https://example.com".parse().unwrap();

    oauth
        .expect_authorize()
        .times(2)
        .returning(|_, _, _| Ok(credentials("private")));

    store.expect_save().times(2).returning(|_, _, _| Ok(()));

    let service = AuthService::new(profiles, Arc::new(store), Arc::new(oauth));

    assert!(service.profiles().unwrap().profiles.is_empty());
    assert!(!path.exists());

    service.login(None, &server, true, false).await.unwrap();

    let alternate: ProfileName = "other".parse().unwrap();

    service
        .login(Some(alternate.clone()), &server, true, false)
        .await
        .unwrap();

    let saved = service.profiles().unwrap();

    assert_eq!(saved.active_profile, ProfileName::default());
    assert_eq!(saved.profiles.len(), 2);

    service.select(alternate.clone()).unwrap();

    assert!(service.select("unknown".parse().unwrap()).is_err());

    assert_eq!(service.profiles().unwrap().active_profile, alternate);

    let file = std::fs::read_to_string(path.join("config.toml")).unwrap();

    assert!(!file.contains("private"));
    assert!(!file.contains("token"));
    assert!(path.join("auth.lock").is_file());
    assert!(!dir.path().join("server").exists());
    assert!(!dir.path().join("desktop").exists());
}

#[test]
fn rejects_invalid_profile_names_and_origins_from_disk() {
    for data in [
        "[profiles.'a:b']\nserver='https://example.com'",
        "[profiles.work]\nserver='http://remote.example'",
        "[profiles.work]\nserver='https://example.org'\naccess_token='secret'",
    ] {
        assert!(toml::from_str::<Profiles>(data).is_err());
    }
}
