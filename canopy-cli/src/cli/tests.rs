use super::*;

#[test]
fn cli_contract() {
    assert!(Cli::try_parse_from(["canopy", "plugin", "build", "--base-path", "/custom"]).is_err());

    assert!(
        Cli::try_parse_from([
            "canopy", "plugin", "build", "--name", "INVALID", "-p", "demo"
        ])
        .is_err()
    );

    assert!(
        Cli::try_parse_from(["canopy", "plugin", "push", "demo.plugin", "test/demo:1.0"]).is_err()
    );

    let push = Cli::try_parse_from([
        "canopy",
        "plugin",
        "push",
        "demo.plugin",
        "localhost:5000/test/demo:1.0",
        "--plain-http",
    ])
    .unwrap();

    match push.command {
        Command::Plugin {
            command: PluginCommand::Push(args),
        } => {
            assert_eq!(args.directory, PathBuf::from("demo.plugin"));
            assert_eq!(args.reference.registry(), "localhost:5000");
            assert_eq!(args.reference.identity().name.as_str(), "test/demo");
            assert_eq!(args.reference.identity().version.as_str(), "1.0");
            assert!(args.plain_http);
        }
        _ => panic!("expected push command"),
    }

    let build = Cli::try_parse_from([
        "canopy",
        "plugin",
        "build",
        "--name",
        "test/demo",
        "-p",
        "demo",
        "-o",
        "demo.plugin",
    ])
    .unwrap();

    match build.command {
        Command::Plugin {
            command: PluginCommand::Build(args),
        } => {
            assert_eq!(args.name.as_str(), "test/demo");
            assert_eq!(args.package.as_deref(), Some("demo"));
            assert_eq!(args.output, Some(PathBuf::from("demo.plugin")));
        }
        _ => panic!("expected build command"),
    }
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

    assert!(Cli::try_parse_from(["canopy", "profile", "use", "../bad"]).is_err());
}
