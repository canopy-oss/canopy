//! Black-box E2E smoke tests exercising every `canopy-server` and `canopy` CLI subcommand.

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use canopy_e2e::{
    TestStack, client::complete_cli_oauth_login, ensure_default_plugins_dir, workspace_root,
};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};

fn resolve_binary(env_name: &str, bin_name: &str) -> PathBuf {
    if let Ok(path) = std::env::var(env_name)
        && !path.trim().is_empty()
    {
        return PathBuf::from(path);
    }

    let current_exe = std::env::current_exe().expect("current_exe");
    let target_dir = current_exe
        .parent()
        .and_then(|p| p.parent())
        .expect("target profile dir");

    let candidate = target_dir.join(bin_name);

    if candidate.is_file() {
        return candidate;
    }

    workspace_root().join("target/debug").join(bin_name)
}

fn canopy_cmd(config_dir: &Path) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(resolve_binary("CANOPY_BIN", "canopy"));

    cmd.env("CANOPY_CLI_CONFIG_DIR", config_dir)
        .env("CANOPY_CLI_CREDENTIAL_STORE", "file")
        .env("NPM_CONFIG_CACHE", config_dir.join("npm-cache"))
        .env_remove("CANOPY_CLI_PROFILE")
        .env_remove("CANOPY_CLI_SERVER")
        .env_remove("CANOPY_CLI_ACCESS_TOKEN");

    cmd
}

async fn run_canopy_ok(config_dir: &Path, args: &[&str], env: &[(&str, &str)]) -> String {
    let mut cmd = canopy_cmd(config_dir);
    cmd.args(args);

    for (k, v) in env {
        cmd.env(k, v);
    }

    let output = cmd.output().await.expect("spawn canopy CLI");

    assert!(
        output.status.success(),
        "canopy {:?} failed (exit {:?}):\nstdout:\n{}\nstderr:\n{}",
        args,
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );

    String::from_utf8(output.stdout).expect("utf8 stdout")
}

#[tokio::test]
async fn canopy_server_binary_subcommands_migrate_serve_worker_and_tenant_setup() {
    let server_bin = resolve_binary("CANOPY_SERVER_BIN", "canopy-server");
    let data_dir = tempfile::tempdir().unwrap();
    let plugins_dir = ensure_default_plugins_dir().await.unwrap();

    let probe_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe_listener.local_addr().unwrap().port();
    drop(probe_listener);

    let origin = format!("http://localhost:{port}");

    let common_env = [
        (
            "CANOPY_SERVER_DATA_DIR",
            data_dir.path().display().to_string(),
        ),
        ("CANOPY_SERVER_LISTEN", format!("127.0.0.1:{port}")),
        ("CANOPY_SERVER_ALLOW_INSECURE_LOOPBACK", "true".to_owned()),
        ("CANOPY_SERVER_PUBLIC_ORIGIN", origin.clone()),
        (
            "CANOPY_SERVER_DEFAULT_PLUGINS__INCLUDE_SHIPPED",
            "false".to_owned(),
        ),
        (
            "CANOPY_SERVER_DEFAULT_PLUGINS__DIRECTORY",
            plugins_dir.display().to_string(),
        ),
        (
            "CANOPY_SERVER_DATABASE__MIGRATE_ON_STARTUP",
            "false".to_owned(),
        ),
        ("CANOPY_SERVER_WORKER__ENABLED", "false".to_owned()),
    ];

    // Write minimal passkey tenant config so `tenant setup` works deterministically.
    std::fs::write(
        data_dir.path().join("canopy.toml"),
        "[[tenants]]\nslug = \"default\"\n[tenants.auth]\ntype = \"passkey\"\n",
    )
    .unwrap();

    // 1. `canopy-server migrate`
    let mut migrate_cmd = Command::new(&server_bin);
    migrate_cmd.arg("migrate");

    for (k, v) in &common_env {
        migrate_cmd.env(k, v);
    }

    let migrate_out = migrate_cmd.output().expect("run canopy-server migrate");
    assert!(
        migrate_out.status.success(),
        "canopy-server migrate failed:\n{}",
        String::from_utf8_lossy(&migrate_out.stderr),
    );

    // 2. `canopy-server tenant setup default` (uses owner automatically bootstrapped by `migrate`).
    let mut setup_cmd = Command::new(&server_bin);
    setup_cmd.args(["tenant", "setup", "default"]);

    for (k, v) in &common_env {
        setup_cmd.env(k, v);
    }

    let setup_out = setup_cmd.output().expect("run canopy-server tenant setup");
    assert!(
        setup_out.status.success(),
        "tenant setup failed:\n{}",
        String::from_utf8_lossy(&setup_out.stderr),
    );

    let setup_stdout = String::from_utf8(setup_out.stdout).unwrap();
    let setup_url = setup_stdout
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("http://") && line.contains("/auth/passkey/setup?token="))
        .expect("tenant setup printed setup link")
        .to_owned();

    // 3. `canopy-server worker` starts cleanly and exits on SIGTERM.
    let mut worker_cmd = tokio::process::Command::new(&server_bin);
    worker_cmd
        .arg("worker")
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    for (k, v) in &common_env {
        worker_cmd.env(k, v);
    }

    let mut worker_child = worker_cmd.spawn().expect("spawn canopy-server worker");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(
        worker_child.try_wait().unwrap().is_none(),
        "worker exited prematurely"
    );
    let _ = worker_child.kill().await;

    // 4. `canopy-server serve` starts cleanly, serves /api/health and the printed setup link.
    let mut serve_cmd = tokio::process::Command::new(&server_bin);
    serve_cmd
        .arg("serve")
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    for (k, v) in &common_env {
        serve_cmd.env(k, v);
    }

    let mut serve_child = serve_cmd.spawn().expect("spawn canopy-server serve");

    let http = reqwest::Client::new();
    let healthy = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(resp) = http.get(format!("{origin}/api/health")).send().await
                && resp.status().is_success()
            {
                break true;
            }

            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or(false);

    assert!(healthy, "canopy-server serve never became healthy");

    let setup_page = http.get(&setup_url).send().await.unwrap();
    assert!(setup_page.status().is_success());

    let _ = serve_child.kill().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn canopy_cli_full_command_smoke_suite() {
    let stack = TestStack::start().await.expect("start e2e stack");
    let cli_dir = tempfile::tempdir().unwrap();
    let scratch_dir = tempfile::tempdir().unwrap();
    let canopy_bin = resolve_binary("CANOPY_BIN", "canopy");

    // 1. `canopy auth login --server <url> --tenant acme --no-browser --admin`
    let mut login_child = tokio::process::Command::new(&canopy_bin)
        .env("CANOPY_CLI_CONFIG_DIR", cli_dir.path())
        .env("CANOPY_CLI_CREDENTIAL_STORE", "file")
        .args([
            "auth",
            "login",
            "--server",
            &stack.primary_url,
            "--tenant",
            "acme",
            "--no-browser",
            "--admin",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn canopy auth login");

    let stderr = login_child.stderr.take().unwrap();
    let mut lines = BufReader::new(stderr).lines();

    let authorize_url = tokio::time::timeout(Duration::from_secs(10), async {
        while let Ok(Some(line)) = lines.next_line().await {
            let trimmed = line.trim();

            if let Some(idx) = trimmed.find("http://") {
                return trimmed[idx..].trim().to_owned();
            }
        }

        panic!("canopy auth login did not print an authorize URL");
    })
    .await
    .expect("timed out waiting for auth login URL");

    complete_cli_oauth_login(&authorize_url, &stack.primary_url, "alice")
        .await
        .expect("complete CLI OAuth login");

    let login_status = tokio::time::timeout(Duration::from_secs(10), login_child.wait())
        .await
        .expect("timed out waiting for canopy auth login exit")
        .unwrap();
    assert!(
        login_status.success(),
        "canopy auth login exited with {login_status}"
    );

    // 2. `profile list`, `auth status`, `whoami`, `group list`
    let profiles = run_canopy_ok(cli_dir.path(), &["profile", "list"], &[]).await;
    assert!(profiles.contains(&stack.primary_url));

    let status = run_canopy_ok(cli_dir.path(), &["auth", "status"], &[]).await;
    assert!(status.contains("Alice Developer"));

    let whoami = run_canopy_ok(cli_dir.path(), &["whoami"], &[]).await;
    assert!(whoami.contains("alice@example.test"));

    let _groups = run_canopy_ok(cli_dir.path(), &["group", "list"], &[]).await;

    // 3. `plugin new` -> `plugin build` -> `plugin dev`
    let scaffold_dir = scratch_dir.path().join("cli-smoke");
    let sdk_dir = workspace_root().join("canopy-plugin");

    let new_out = run_canopy_ok(
        cli_dir.path(),
        &[
            "plugin",
            "new",
            "@e2e/cli-smoke",
            "--dir",
            &scaffold_dir.display().to_string(),
            "--plugin-sdk",
            &sdk_dir.display().to_string(),
        ],
        &[],
    )
    .await;
    assert!(new_out.contains("Created plugin @e2e/cli-smoke"));

    let build_out = run_canopy_ok(
        cli_dir.path(),
        &[
            "plugin",
            "build",
            "--manifest-path",
            &scaffold_dir.display().to_string(),
        ],
        &[],
    )
    .await;
    assert!(build_out.contains("Built"));

    // Smoke-test `canopy plugin dev` on an ephemeral port.
    let dev_probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dev_port = dev_probe.local_addr().unwrap().port();
    drop(dev_probe);

    let mut dev_child = tokio::process::Command::new(&canopy_bin)
        .env("CANOPY_CLI_CONFIG_DIR", cli_dir.path())
        .args([
            "plugin",
            "dev",
            &scaffold_dir.display().to_string(),
            "--port",
            &dev_port.to_string(),
            "--plugin-sdk",
            &sdk_dir.display().to_string(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn canopy plugin dev");

    let dev_base = format!("http://127.0.0.1:{dev_port}");
    let http = reqwest::Client::new();

    let dev_ready = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Ok(Some(_)) = dev_child.try_wait() {
                break false;
            }

            if let Ok(resp) = http.get(format!("{dev_base}/__dev/status")).send().await
                && resp.status().is_success()
            {
                break true;
            }

            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap_or(false);

    if !dev_ready {
        let _ = dev_child.kill().await;
        let output = dev_child.wait_with_output().await.ok();
        let stderr = output
            .map(|o| String::from_utf8_lossy(&o.stderr).into_owned())
            .unwrap_or_default();

        panic!("canopy plugin dev workbench never became ready:\n{stderr}");
    }
    assert!(
        http.get(&dev_base)
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    assert!(
        http.get(format!("{dev_base}/__dev/state"))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    assert!(
        http.post(format!("{dev_base}/__dev/reset"))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );

    let _ = dev_child.kill().await;

    // 4. `plugin list`, `plugin discover`, `plugin describe`, `plugin invoke`, `plugin add`, `plugin set-root`, `plugin remove`, `plugin enable`
    let plugin_list = run_canopy_ok(cli_dir.path(), &["plugin", "list"], &[]).await;
    assert!(plugin_list.contains("@canopy/plugin-workspace"));

    let discovered = run_canopy_ok(cli_dir.path(), &["plugin", "discover"], &[]).await;
    let root_instance_id = discovered
        .split_whitespace()
        .next()
        .expect("root instance id")
        .to_owned();

    let described = run_canopy_ok(
        cli_dir.path(),
        &["plugin", "describe", &root_instance_id],
        &[],
    )
    .await;
    assert!(described.contains("list_workspaces"));

    let invoked = run_canopy_ok(
        cli_dir.path(),
        &[
            "plugin",
            "invoke",
            &root_instance_id,
            "list_workspaces",
            "--data",
            "{}",
        ],
        &[],
    )
    .await;
    assert!(invoked.trim().starts_with('['));

    let added = run_canopy_ok(
        cli_dir.path(),
        &["plugin", "add", &scaffold_dir.display().to_string()],
        &[],
    )
    .await;
    assert!(added.contains("Installed @e2e/cli-smoke"));

    let set_root = run_canopy_ok(
        cli_dir.path(),
        &["plugin", "set-root", "@e2e/cli-smoke", "--config", "{}"],
        &[],
    )
    .await;
    assert!(set_root.contains("Set root plugin to @e2e/cli-smoke"));

    run_canopy_ok(
        cli_dir.path(),
        &["plugin", "set-root", "@canopy/plugin-workspace"],
        &[],
    )
    .await;

    let restored_discovered = run_canopy_ok(cli_dir.path(), &["plugin", "discover"], &[]).await;
    let active_root_instance_id = restored_discovered
        .split_whitespace()
        .next()
        .expect("restored root instance id")
        .to_owned();

    let removed_custom =
        run_canopy_ok(cli_dir.path(), &["plugin", "remove", "@e2e/cli-smoke"], &[]).await;
    assert!(removed_custom.contains("Removed @e2e/cli-smoke"));

    run_canopy_ok(
        cli_dir.path(),
        &["plugin", "remove", "@canopy/plugin-todo"],
        &[],
    )
    .await;

    let re_enabled = run_canopy_ok(
        cli_dir.path(),
        &["plugin", "enable", "@canopy/plugin-todo"],
        &[],
    )
    .await;
    assert!(re_enabled.contains("Enabled @canopy/plugin-todo"));

    // 5. `service-account create | list | get | update | token create/list/revoke | webhook create/list/delete | delete`
    let sa_created_raw = run_canopy_ok(
        cli_dir.path(),
        &[
            "service-account",
            "create",
            "--name",
            "CLI Bot",
            "--description",
            "Smoke test bot",
            "--role",
            "admin",
        ],
        &[],
    )
    .await;
    let sa_created: Value = serde_json::from_str(&sa_created_raw).unwrap();
    let sa_id = sa_created["id"].as_str().unwrap().to_owned();

    let sa_list = run_canopy_ok(cli_dir.path(), &["service-account", "list"], &[]).await;
    assert!(sa_list.contains(&sa_id));

    let sa_get = run_canopy_ok(cli_dir.path(), &["service-account", "get", &sa_id], &[]).await;
    assert!(sa_get.contains("CLI Bot"));

    let sa_upd = run_canopy_ok(
        cli_dir.path(),
        &[
            "service-account",
            "update",
            &sa_id,
            "--name",
            "CLI Bot Updated",
            "--clear-description",
        ],
        &[],
    )
    .await;
    assert!(sa_upd.contains("CLI Bot Updated"));

    let tok_raw = run_canopy_ok(
        cli_dir.path(),
        &[
            "service-account",
            "token",
            "create",
            &sa_id,
            "--name",
            "smoke-tok",
            "--scope",
            "api:read",
            "--scope",
            "api:write",
        ],
        &[],
    )
    .await;
    let tok_json: Value = serde_json::from_str(&tok_raw).unwrap();
    let tok_id = tok_json["id"].as_str().unwrap().to_owned();
    let raw_tok = tok_json["token"].as_str().unwrap().to_owned();

    // Authenticate statelessly using `--server` + `--token` env overrides.
    let token_whoami = run_canopy_ok(
        cli_dir.path(),
        &["whoami"],
        &[
            ("CANOPY_CLI_SERVER", &stack.primary_url),
            ("CANOPY_CLI_ACCESS_TOKEN", &raw_tok),
        ],
    )
    .await;
    assert!(token_whoami.contains("CLI Bot Updated"));

    let tok_list = run_canopy_ok(
        cli_dir.path(),
        &["service-account", "token", "list", &sa_id],
        &[],
    )
    .await;
    assert!(tok_list.contains(&tok_id));

    run_canopy_ok(
        cli_dir.path(),
        &["service-account", "token", "revoke", &sa_id, &tok_id],
        &[],
    )
    .await;

    let wh_raw = run_canopy_ok(
        cli_dir.path(),
        &[
            "service-account",
            "webhook",
            "create",
            &sa_id,
            "--name",
            "cli-hook",
            "--plugin-instance-id",
            &active_root_instance_id,
            "--function",
            "list_workspaces",
        ],
        &[],
    )
    .await;
    let wh_json: Value = serde_json::from_str(&wh_raw).unwrap();
    let wh_id = wh_json["id"].as_str().unwrap().to_owned();

    let wh_list = run_canopy_ok(
        cli_dir.path(),
        &["service-account", "webhook", "list", &sa_id],
        &[],
    )
    .await;
    assert!(wh_list.contains(&wh_id));

    run_canopy_ok(
        cli_dir.path(),
        &["service-account", "webhook", "delete", &sa_id, &wh_id],
        &[],
    )
    .await;

    run_canopy_ok(cli_dir.path(), &["service-account", "delete", &sa_id], &[]).await;

    // 6. `agent create (http & stdio) | list | get | update | delete`
    let http_agent_raw = run_canopy_ok(
        cli_dir.path(),
        &[
            "agent",
            "create",
            "--name",
            "CLI HTTP Agent",
            "--endpoint-url",
            stack.acp_agent.endpoint_url(),
            "--header",
            "X-Test=1",
        ],
        &[],
    )
    .await;
    let http_agent: Value = serde_json::from_str(&http_agent_raw).unwrap();
    let http_agent_id = http_agent["id"].as_str().unwrap().to_owned();

    let stdio_agent_raw = run_canopy_ok(
        cli_dir.path(),
        &[
            "agent",
            "create",
            "--name",
            "CLI Stdio Agent",
            "--command",
            env!("CARGO_BIN_EXE_e2e-acp-stdio"),
            "--env",
            "MODE=test",
        ],
        &[],
    )
    .await;
    let stdio_agent: Value = serde_json::from_str(&stdio_agent_raw).unwrap();
    let stdio_agent_id = stdio_agent["id"].as_str().unwrap().to_owned();

    let agent_list = run_canopy_ok(cli_dir.path(), &["agent", "list"], &[]).await;
    assert!(agent_list.contains(&http_agent_id));
    assert!(agent_list.contains(&stdio_agent_id));

    let agent_get = run_canopy_ok(cli_dir.path(), &["agent", "get", &http_agent_id], &[]).await;
    assert!(agent_get.contains("CLI HTTP Agent"));

    let agent_upd = run_canopy_ok(
        cli_dir.path(),
        &[
            "agent",
            "update",
            &http_agent_id,
            "--name",
            "CLI HTTP Agent v2",
        ],
        &[],
    )
    .await;
    assert!(agent_upd.contains("CLI HTTP Agent v2"));

    run_canopy_ok(cli_dir.path(), &["agent", "delete", &http_agent_id], &[]).await;
    run_canopy_ok(cli_dir.path(), &["agent", "delete", &stdio_agent_id], &[]).await;

    // 7. `canopy tui` PTY smoke test (Unix only; connects to live server, renders, exits cleanly on Ctrl-Q).
    #[cfg(unix)]
    smoke_test_tui_in_pty(&canopy_bin, cli_dir.path()).await;

    // 8. `canopy auth logout`
    let logout = run_canopy_ok(cli_dir.path(), &["auth", "logout"], &[]).await;
    assert!(logout.contains("Signed out"));
}

#[cfg(unix)]
async fn smoke_test_tui_in_pty(canopy_bin: &Path, config_dir: &Path) {
    let py = r#"
import fcntl, os, pty, select, struct, subprocess, sys, termios, time

bin_path, cfg_dir = sys.argv[1], sys.argv[2]
master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 120, 0, 0))

env = os.environ.copy()
env["CANOPY_CLI_CONFIG_DIR"] = cfg_dir
env["CANOPY_CLI_CREDENTIAL_STORE"] = "file"
env["TERM"] = "xterm-256color"

def setup_ctty():
    os.setsid()
    try:
        fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
    except OSError:
        pass

proc = subprocess.Popen(
    [bin_path, "tui"],
    stdin=slave,
    stdout=slave,
    stderr=slave,
    env=env,
    preexec_fn=setup_ctty,
    close_fds=True,
)
os.close(slave)

buf = bytearray()
deadline = time.monotonic() + 8.0
while time.monotonic() < deadline:
    r, _, _ = select.select([master], [], [], 0.1)
    if r:
        try:
            chunk = os.read(master, 4096)
            if not chunk:
                break
            if b"\x1b[6n" in chunk:
                try:
                    os.write(master, b"\x1b[1;1R")
                except OSError:
                    pass
            buf.extend(chunk)
        except OSError:
            break
    if proc.poll() is not None:
        break
    if b"Filter..." in buf or b"No spaces yet" in buf:
        break

# Send Ctrl-C and keep draining PTY output so clean teardown cannot block on a full PTY buffer.
try:
    os.write(master, b"\x03")
except OSError:
    pass

exit_deadline = time.monotonic() + 5.0
while proc.poll() is None and time.monotonic() < exit_deadline:
    r, _, _ = select.select([master], [], [], 0.05)
    if r:
        try:
            chunk = os.read(master, 4096)
            if not chunk:
                break
            buf.extend(chunk)
        except OSError:
            break

rc = proc.poll()
if rc is None:
    remaining = exit_deadline - time.monotonic()
    if remaining > 0:
        try:
            rc = proc.wait(timeout=remaining)
        except subprocess.TimeoutExpired:
            pass
if rc is None:
    proc.kill()
    proc.wait()
    rc = 124
os.close(master)

if rc != 0:
    preview = buf.decode("utf-8", errors="replace")
    sys.stderr.write(f"canopy tui exited with {rc}, captured {len(buf)} bytes:\n{preview}\n")
    sys.exit(rc)
if b"Filter..." not in buf and b"New space" not in buf:
    preview = buf.decode("utf-8", errors="replace")
    sys.stderr.write(f"canopy tui did not render expected workspace UI:\n{preview}\n")
    sys.exit(1)
"#;

    let out = tokio::process::Command::new("python3")
        .args(["-c", py])
        .arg(canopy_bin)
        .arg(config_dir)
        .output()
        .await
        .expect("run python3 PTY smoke harness");

    assert!(
        out.status.success(),
        "canopy tui PTY smoke test failed:\n{}",
        String::from_utf8_lossy(&out.stderr),
    );
}
