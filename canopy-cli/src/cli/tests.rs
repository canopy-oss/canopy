use super::*;

#[test]
fn cli_contract() {
    assert!(Cli::try_parse_from(["canopy", "plugin", "build", "--base-path", "/custom"]).is_err());
    assert!(Cli::try_parse_from(["canopy", "plugin", "push", "demo.plugin", "ref"]).is_err());

    let add =
        Cli::try_parse_from(["canopy", "plugin", "add", "@canopy/plugin-chat@1.0.0"]).unwrap();

    assert!(matches!(
        add.command,
        Command::Plugin {
            command: PluginCommand::Add { ref target }
        } if target == "@canopy/plugin-chat@1.0.0"
    ));

    let list = Cli::try_parse_from(["canopy", "plugin", "list"]).unwrap();

    assert!(matches!(
        list.command,
        Command::Plugin {
            command: PluginCommand::List
        }
    ));

    let remove =
        Cli::try_parse_from(["canopy", "plugin", "remove", "@canopy/plugin-chat"]).unwrap();

    assert!(matches!(
        remove.command,
        Command::Plugin {
            command: PluginCommand::Remove { ref name }
        } if name.as_str() == "@canopy/plugin-chat"
    ));

    let enable =
        Cli::try_parse_from(["canopy", "plugin", "enable", "@canopy/plugin-chat"]).unwrap();

    assert!(matches!(
        enable.command,
        Command::Plugin {
            command: PluginCommand::Enable { ref name }
        } if name.as_str() == "@canopy/plugin-chat"
    ));

    let set_root = Cli::try_parse_from([
        "canopy",
        "plugin",
        "set-root",
        "@canopy/plugin-workspace",
        "--config",
        r#"{"initial_plugins":[]}"#,
    ])
    .unwrap();

    assert!(matches!(
        set_root.command,
        Command::Plugin {
            command: PluginCommand::SetRoot {
                ref name,
                config: Some(_),
            }
        } if name.as_str() == "@canopy/plugin-workspace"
    ));

    assert!(Cli::try_parse_from(["canopy", "plugin", "set-root", "canopy/workspace"]).is_err());

    let build = Cli::try_parse_from([
        "canopy",
        "plugin",
        "build",
        "--manifest-path",
        "plugins/todo",
        "-o",
        "dist-out",
    ])
    .unwrap();

    match build.command {
        Command::Plugin {
            command: PluginCommand::Build(args),
        } => {
            assert_eq!(args.manifest_path, Some(PathBuf::from("plugins/todo")));
            assert_eq!(args.output, Some(PathBuf::from("dist-out")));
        }
        _ => panic!("expected build command"),
    }

    let tui = Cli::try_parse_from([
        "canopy",
        "tui",
        "--server",
        "http://127.0.0.1:8080",
        "--token",
        "tok",
    ])
    .unwrap();

    assert!(matches!(tui.command, Command::Tui));
    assert!(tui.server.is_some());
    assert!(tui.token.is_some());
}

#[test]
fn profiles_are_global_and_validated() {
    for args in [
        vec!["canopy", "--profile", "work", "whoami"],
        vec![
            "canopy",
            "auth",
            "login",
            "--server",
            "https://example.com",
            "--profile",
            "work",
        ],
    ] {
        let cli = Cli::try_parse_from(args).unwrap();

        assert_eq!(cli.profile.unwrap().to_string(), "work");
    }

    assert!(Cli::try_parse_from(["canopy", "--profile", "../bad", "whoami"]).is_err());
}

#[test]
fn service_account_and_admin_login_commands_parse_arguments() {
    let login = Cli::try_parse_from([
        "canopy",
        "auth",
        "login",
        "--server",
        "https://example.com",
        "--tenant",
        "acme",
        "--admin",
    ])
    .unwrap();

    assert!(matches!(
        login.command,
        Command::Auth {
            command: AuthCommand::Login {
                admin: true,
                ref tenant,
                ..
            }
        } if tenant.as_deref() == Some("acme")
    ));

    let sa_id = uuid::Uuid::from_u128(77);

    let create_token = Cli::try_parse_from([
        "canopy",
        "service-account",
        "token",
        "create",
        &sa_id.to_string(),
        "--name",
        "agent",
        "--scope",
        "api:read",
        "--scope",
        "mcp:access",
    ])
    .unwrap();

    match create_token.command {
        Command::ServiceAccount {
            command:
                ServiceAccountCommand::Token {
                    command:
                        ServiceAccountTokenCommand::Create {
                            service_account_id,
                            name,
                            scopes,
                            expires_at,
                        },
                },
        } => {
            assert_eq!(service_account_id, sa_id);
            assert_eq!(name, "agent");

            assert_eq!(
                scopes,
                vec![
                    canopy_protocol::Scope::Api(canopy_protocol::ApiScope::Read),
                    canopy_protocol::Scope::Mcp(canopy_protocol::McpScope::Access),
                ]
            );

            assert!(expires_at.is_none());
        }
        _ => panic!("expected service-account token create command"),
    }
}

#[test]
fn service_account_webhook_commands_parse_arguments() {
    let sa_id = uuid::Uuid::from_u128(77);
    let instance_id = uuid::Uuid::from_u128(88);
    let webhook_id = uuid::Uuid::from_u128(99);

    let create = Cli::try_parse_from([
        "canopy",
        "service-account",
        "webhook",
        "create",
        &sa_id.to_string(),
        "--name",
        "GitHub Hook",
        "--plugin-instance-id",
        &instance_id.to_string(),
        "--function",
        "create",
    ])
    .unwrap();

    match create.command {
        Command::ServiceAccount {
            command:
                ServiceAccountCommand::Webhook {
                    command:
                        ServiceAccountWebhookCommand::Create {
                            service_account_id,
                            name,
                            plugin_instance_id,
                            function,
                            expires_at,
                        },
                },
        } => {
            assert_eq!(service_account_id, sa_id);
            assert_eq!(name, "GitHub Hook");
            assert_eq!(plugin_instance_id, instance_id);
            assert_eq!(function, "create");
            assert!(expires_at.is_none());
        }
        _ => panic!("expected service-account webhook create command"),
    }

    let list = Cli::try_parse_from([
        "canopy",
        "service-account",
        "webhook",
        "list",
        &sa_id.to_string(),
    ])
    .unwrap();

    assert!(matches!(
        list.command,
        Command::ServiceAccount {
            command: ServiceAccountCommand::Webhook {
                command: ServiceAccountWebhookCommand::List {
                    service_account_id,
                },
            },
        } if service_account_id == sa_id
    ));

    let delete = Cli::try_parse_from([
        "canopy",
        "service-account",
        "webhook",
        "delete",
        &sa_id.to_string(),
        &webhook_id.to_string(),
    ])
    .unwrap();

    assert!(matches!(
        delete.command,
        Command::ServiceAccount {
            command: ServiceAccountCommand::Webhook {
                command: ServiceAccountWebhookCommand::Delete {
                    service_account_id,
                    webhook_id: parsed_webhook_id,
                },
            },
        } if service_account_id == sa_id && parsed_webhook_id == webhook_id
    ));
}

#[test]
fn plugin_rpc_commands_parse_arguments() {
    let instance_id = uuid::Uuid::from_u128(42);
    let instance_str = instance_id.to_string();

    let discover = Cli::try_parse_from(["canopy", "plugin", "discover"]).unwrap();

    assert!(matches!(
        discover.command,
        Command::Plugin {
            command: PluginCommand::Discover,
        }
    ));

    let describe = Cli::try_parse_from(["canopy", "plugin", "describe", &instance_str]).unwrap();

    assert!(matches!(
        describe.command,
        Command::Plugin {
            command: PluginCommand::Describe { instance_id: id },
        } if id == instance_id
    ));

    let invoke_default =
        Cli::try_parse_from(["canopy", "plugin", "invoke", &instance_str, "echo"]).unwrap();

    match invoke_default.command {
        Command::Plugin {
            command:
                PluginCommand::Invoke {
                    instance_id: id,
                    function,
                    data,
                },
        } => {
            assert_eq!(id, instance_id);
            assert_eq!(function, "echo");
            assert_eq!(data, serde_json::json!({}));
        }
        _ => panic!("expected invoke command"),
    }

    let invoke_with_data = Cli::try_parse_from([
        "canopy",
        "plugin",
        "invoke",
        &instance_str,
        "echo",
        "--data",
        r#"{"message":"hi"}"#,
    ])
    .unwrap();

    match invoke_with_data.command {
        Command::Plugin {
            command:
                PluginCommand::Invoke {
                    instance_id: id,
                    function,
                    data,
                },
        } => {
            assert_eq!(id, instance_id);
            assert_eq!(function, "echo");
            assert_eq!(data, serde_json::json!({ "message": "hi" }));
        }
        _ => panic!("expected invoke command"),
    }

    assert!(Cli::try_parse_from(["canopy", "plugin", "describe", "not-a-uuid"]).is_err());

    assert!(
        Cli::try_parse_from([
            "canopy",
            "plugin",
            "invoke",
            &instance_str,
            "echo",
            "--data",
            "not-json",
        ])
        .is_err()
    );
}

#[test]
fn agent_commands_validate_transport_flags_and_key_values() {
    let agent_id = uuid::Uuid::from_u128(99);
    let agent_id_str = agent_id.to_string();

    // Valid HTTP agent creation.
    let create_http = Cli::try_parse_from([
        "canopy",
        "agent",
        "create",
        "--name",
        "Helper",
        "--endpoint-url",
        "https://agent.example.com/acp",
        "--header",
        "X-Api-Key=secret",
        "--mcp-token-ttl-seconds",
        "1800",
    ])
    .unwrap();

    assert!(matches!(
        create_http.command,
        Command::Agent {
            command: AgentCommand::Create {
                endpoint_url: Some(_),
                command: None,
                ..
            }
        }
    ));

    // Valid stdio agent creation.
    let create_stdio = Cli::try_parse_from([
        "canopy",
        "agent",
        "create",
        "--name",
        "Local",
        "--command",
        "npx",
        "--arg",
        "@example/acp",
        "--env",
        "LOG_LEVEL=info",
    ])
    .unwrap();

    assert!(matches!(
        create_stdio.command,
        Command::Agent {
            command: AgentCommand::Create {
                endpoint_url: None,
                command: Some(_),
                ..
            }
        }
    ));

    // Rejects empty key name like `=value`.
    assert!(
        Cli::try_parse_from([
            "canopy",
            "agent",
            "create",
            "--name",
            "Bad",
            "--endpoint-url",
            "https://agent.example.com/acp",
            "--header",
            "=value",
        ])
        .is_err()
    );

    // Rejects transport sub-flags on update when --endpoint-url / --command is omitted.
    assert!(
        Cli::try_parse_from([
            "canopy",
            "agent",
            "update",
            &agent_id_str,
            "--bearer-token",
            "tok",
        ])
        .is_err()
    );

    assert!(
        Cli::try_parse_from([
            "canopy",
            "agent",
            "update",
            &agent_id_str,
            "--mcp-token-ttl-seconds",
            "900",
        ])
        .is_err()
    );
}
