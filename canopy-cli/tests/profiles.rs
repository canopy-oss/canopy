use std::{fs, path::Path, process::Command};

fn canopy(directory: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_canopy"));

    command
        .env("CANOPY_CLI_CONFIG_DIR", directory)
        .env_remove("CANOPY_CLI_PROFILE")
        .env_remove("CANOPY_CLI_ACCESS_TOKEN")
        .env_remove("CANOPY_CLI_SERVER")
        .env(
            "CANOPY_SERVER_CONFIG",
            directory.join("unrelated-server.toml"),
        );

    command
}

#[test]
fn selection_is_persistent_and_independent_of_the_server() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("config.toml");

    fs::write(
        &file,
        r#"active_profile = "one"
[profiles.one]
server = "https://one.example"
[profiles.two]
server = "https://two.example"
"#,
    )
    .unwrap();

    let selected = canopy(directory.path())
        .args(["profile", "use", "two"])
        .output()
        .unwrap();

    assert!(selected.status.success());

    let listed = canopy(directory.path())
        .args(["profile", "list"])
        .output()
        .unwrap();

    assert!(
        String::from_utf8(listed.stdout)
            .unwrap()
            .contains("* two  https://two.example")
    );

    let data = fs::read_to_string(&file).unwrap();

    for (args, expected) in [
        (vec!["whoami"], "unknown profile 'environment'"),
        (
            vec!["--profile", "explicit", "whoami"],
            "unknown profile 'explicit'",
        ),
    ] {
        let result = canopy(directory.path())
            .env("CANOPY_CLI_PROFILE", "environment")
            .args(args)
            .output()
            .unwrap();

        assert!(!result.status.success());

        assert!(String::from_utf8(result.stderr).unwrap().contains(expected));
    }

    assert_eq!(fs::read_to_string(file).unwrap(), data);
}

#[test]
fn automation_uses_no_files_and_rejects_insecure_origins() {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("cli");

    let result = canopy(&config)
        .env("CANOPY_CLI_ACCESS_TOKEN", "test-secret")
        .env("CANOPY_CLI_SERVER", "http://remote.example")
        .arg("whoami")
        .output()
        .unwrap();

    let message = String::from_utf8(result.stderr).unwrap();

    assert!(!result.status.success());
    assert!(message.contains("HTTPS"));
    assert!(!message.contains("test-secret"));
    assert!(!config.exists());
}

#[test]
fn invalid_environment_token_does_not_fall_back_to_a_profile() {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("cli");

    for token in ["", "secret token"] {
        let result = canopy(&config)
            .env("CANOPY_CLI_SERVER", "https://example.org")
            .env("CANOPY_CLI_ACCESS_TOKEN", token)
            .arg("whoami")
            .output()
            .unwrap();

        let message = String::from_utf8(result.stderr).unwrap();

        assert!(!result.status.success());
        assert!(message.contains("invalid CANOPY_CLI_ACCESS_TOKEN"));
        assert!(!message.contains("secret"));
        assert!(!config.exists());
    }
}

#[tokio::test]
async fn environment_credential_works_without_a_profile() {
    use axum::{Json, Router, http::HeaderMap, routing::get};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());

    let app = Router::new().route(
        "/api/groups",
        get(|headers: HeaderMap| async move {
            assert_eq!(headers["authorization"], "Bearer test-secret");

            Json(serde_json::json!({ "groups": [] }))
        }),
    );

    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("cli");

    let mut command = canopy(&config);

    command
        .env("CANOPY_CLI_ACCESS_TOKEN", "test-secret")
        .env("CANOPY_CLI_SERVER", &origin)
        .args(["group", "list"]);

    let result = tokio::task::spawn_blocking(move || command.output().unwrap())
        .await
        .unwrap();

    server.abort();

    assert!(result.status.success(), "{result:?}");
    assert!(!config.exists());
}

#[test]
fn partial_environment_credentials_never_use_a_profile() {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("cli");

    for (key, value) in [
        ("CANOPY_CLI_SERVER", "https://example.org"),
        ("CANOPY_CLI_ACCESS_TOKEN", "test-secret"),
    ] {
        let result = canopy(&config)
            .env(key, value)
            .arg("whoami")
            .output()
            .unwrap();
        let message = String::from_utf8(result.stderr).unwrap();

        assert!(!result.status.success());
        assert!(message.contains("CANOPY_CLI_SERVER"));
        assert!(message.contains("CANOPY_CLI_ACCESS_TOKEN"));
        assert!(!message.contains("test-secret"));
        assert!(!config.exists());
    }
}
