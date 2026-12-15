use std::{path::PathBuf, sync::Arc};

use mockall::predicate::*;

use super::*;
use crate::package::MockPluginPackageStore;

fn sample_project(root: &Path) -> PluginProject {
    PluginProject {
        name: "single".to_owned(),
        version: "1.2.3".parse().unwrap(),
        server: "single".to_owned(),
        bin: "single".parse().unwrap(),
        directory: root.join("single"),
        target_directory: root.join("target"),
    }
}

fn manifest_bytes(public: &Path) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "cli_version": "0.7.10",
        "assets": {
            public.join("wasm/single.js").to_str().unwrap(): [{"bundled_path": "app-current.js"}],
            public.join("wasm/single_bg.wasm").to_str().unwrap(): [{"bundled_path": "app_bg-current.wasm"}]
        }
    }))
    .unwrap()
}

#[test]
fn builds_and_stages_plugin_artifacts() {
    let temp = tempfile::tempdir().unwrap();
    let project = sample_project(temp.path());
    let platform_dir = project.web_platform_dir();
    let public = platform_dir.join("public");
    let expected_output = NormalizedPath::try_from(project.default_output_dir()).unwrap();
    let expected_base_path = "/plugins/test/single/1.2.3/files";
    let expected_manifest = BuildManifest::from(PluginIdentity::new(
        "test/single".parse().unwrap(),
        "1.2.3".parse().unwrap(),
    ));

    let mut engine = MockBuildEngine::new();
    let project_for_resolve = project.clone();

    engine
        .expect_resolve_project()
        .times(1)
        .returning(move |_| Ok(project_for_resolve.clone()));

    engine
        .expect_check_toolchain()
        .times(1)
        .returning(|| Ok(()));

    engine
        .expect_build_web()
        .with(eq(project.clone()), eq(expected_base_path))
        .times(1)
        .returning(|_, _| Ok(()));

    let expected_server_output = public.join(PluginFilePath::server_module());

    engine
        .expect_build_server_component()
        .with(eq(project.clone()), eq(expected_server_output))
        .times(1)
        .returning(|_, _| Ok(()));

    let mut packages = MockPluginPackageStore::new();
    let current_dir = temp.path().to_path_buf();

    packages
        .expect_current_dir()
        .times(1)
        .returning(move || Ok(current_dir.clone()));

    packages
        .expect_path_exists()
        .with(eq(expected_output.as_path().to_path_buf()))
        .times(1)
        .returning(|_| false);

    packages
        .expect_clean_public()
        .with(eq(project.target_directory.clone()), eq(public.clone()))
        .times(1)
        .returning(|_, _| Ok(()));

    let bytes = manifest_bytes(&public);

    packages
        .expect_read_bytes()
        .with(eq(platform_dir.join(".manifest.json")))
        .times(1)
        .returning(move |_| Ok(bytes.clone()));

    packages.expect_is_file().times(3).returning(|_| true);

    packages
        .expect_stage_output()
        .with(
            eq(public.clone()),
            eq(expected_manifest),
            eq(expected_output.as_path().to_path_buf()),
        )
        .times(1)
        .returning(|_, _, _| Ok(()));

    let mut progress = MockBuildProgress::new();

    progress
        .expect_building_web()
        .with(eq("single"), eq(project.version.clone()))
        .times(1)
        .return_const(());

    progress
        .expect_building_server()
        .with(eq("single"))
        .times(1)
        .return_const(());

    let service = PluginBuildService::new(Arc::new(engine), Arc::new(packages), Arc::new(progress));

    let request = BuildRequest {
        project: ProjectRequest::default(),
        name: "test/single".parse().unwrap(),
        output: None,
    };

    let output = service.build(&request).unwrap();

    assert_eq!(output.path, expected_output);
    assert_eq!(output.identity.name.as_str(), "test/single");
    assert_eq!(output.identity.version.as_str(), "1.2.3");
}

#[test]
fn rejects_existing_output_directory() {
    let temp = tempfile::tempdir().unwrap();
    let project = sample_project(temp.path());

    let mut engine = MockBuildEngine::new();
    let project_for_resolve = project.clone();

    engine
        .expect_resolve_project()
        .times(1)
        .returning(move |_| Ok(project_for_resolve.clone()));

    engine
        .expect_check_toolchain()
        .times(1)
        .returning(|| Ok(()));

    let mut packages = MockPluginPackageStore::new();
    let current_dir = temp.path().to_path_buf();

    packages
        .expect_current_dir()
        .times(1)
        .returning(move || Ok(current_dir.clone()));

    packages.expect_path_exists().times(1).returning(|_| true);

    let service = PluginBuildService::new(
        Arc::new(engine),
        Arc::new(packages),
        Arc::new(MockBuildProgress::new()),
    );

    let request = BuildRequest {
        project: ProjectRequest::default(),
        name: "test/single".parse().unwrap(),
        output: Some(PathBuf::from("existing.plugin")),
    };

    let error = service.build(&request).unwrap_err();

    assert!(matches!(error, PluginBuildError::OutputAlreadyExists(_)));
}

#[test]
fn rejects_output_inside_dioxus_public_directory() {
    let temp = tempfile::tempdir().unwrap();
    let project = sample_project(temp.path());
    let inside_public = project.web_platform_dir().join("public/nested.plugin");

    let mut engine = MockBuildEngine::new();
    let project_for_resolve = project.clone();

    engine
        .expect_resolve_project()
        .times(1)
        .returning(move |_| Ok(project_for_resolve.clone()));

    engine
        .expect_check_toolchain()
        .times(1)
        .returning(|| Ok(()));

    let mut packages = MockPluginPackageStore::new();
    let current_dir = temp.path().to_path_buf();

    packages
        .expect_current_dir()
        .times(1)
        .returning(move || Ok(current_dir.clone()));

    packages.expect_path_exists().times(1).returning(|_| false);

    let service = PluginBuildService::new(
        Arc::new(engine),
        Arc::new(packages),
        Arc::new(MockBuildProgress::new()),
    );

    let request = BuildRequest {
        project: ProjectRequest::default(),
        name: "test/single".parse().unwrap(),
        output: Some(inside_public),
    };

    let error = service.build(&request).unwrap_err();

    assert!(matches!(
        error,
        PluginBuildError::OutputInsidePublicDirectory
    ));
}

#[test]
fn failed_web_build_stops_before_staging() {
    let temp = tempfile::tempdir().unwrap();
    let project = sample_project(temp.path());

    let mut engine = MockBuildEngine::new();
    let project_for_resolve = project.clone();

    engine
        .expect_resolve_project()
        .times(1)
        .returning(move |_| Ok(project_for_resolve.clone()));

    engine
        .expect_check_toolchain()
        .times(1)
        .returning(|| Ok(()));

    engine
        .expect_build_web()
        .times(1)
        .returning(|_, _| Err(BuildEngineError::WebBuildFailed(anyhow::anyhow!("exit 42"))));

    let mut packages = MockPluginPackageStore::new();
    let current_dir = temp.path().to_path_buf();

    packages
        .expect_current_dir()
        .times(1)
        .returning(move || Ok(current_dir.clone()));

    packages.expect_path_exists().times(1).returning(|_| false);

    packages
        .expect_clean_public()
        .times(1)
        .returning(|_, _| Ok(()));

    let mut progress = MockBuildProgress::new();

    progress.expect_building_web().times(1).return_const(());

    let service = PluginBuildService::new(Arc::new(engine), Arc::new(packages), Arc::new(progress));

    let request = BuildRequest {
        project: ProjectRequest::default(),
        name: "test/single".parse().unwrap(),
        output: None,
    };

    let error = service.build(&request).unwrap_err();

    assert!(matches!(
        error,
        PluginBuildError::Engine(BuildEngineError::WebBuildFailed(_))
    ));
}

#[test]
fn rejects_missing_index_html() {
    let temp = tempfile::tempdir().unwrap();
    let project = sample_project(temp.path());
    let public = project.web_platform_dir().join("public");

    let mut engine = MockBuildEngine::new();
    let project_for_resolve = project.clone();

    engine
        .expect_resolve_project()
        .times(1)
        .returning(move |_| Ok(project_for_resolve.clone()));

    engine
        .expect_check_toolchain()
        .times(1)
        .returning(|| Ok(()));

    engine.expect_build_web().times(1).returning(|_, _| Ok(()));

    let mut packages = MockPluginPackageStore::new();
    let current_dir = temp.path().to_path_buf();

    packages
        .expect_current_dir()
        .times(1)
        .returning(move || Ok(current_dir.clone()));

    packages.expect_path_exists().times(1).returning(|_| false);

    packages
        .expect_clean_public()
        .times(1)
        .returning(|_, _| Ok(()));

    let bytes = manifest_bytes(&public);

    packages
        .expect_read_bytes()
        .times(1)
        .returning(move |_| Ok(bytes.clone()));

    packages.expect_is_file().times(1).returning(|_| false);

    let mut progress = MockBuildProgress::new();

    progress.expect_building_web().times(1).return_const(());

    let service = PluginBuildService::new(Arc::new(engine), Arc::new(packages), Arc::new(progress));

    let request = BuildRequest {
        project: ProjectRequest::default(),
        name: "test/single".parse().unwrap(),
        output: None,
    };

    let error = service.build(&request).unwrap_err();

    assert!(matches!(error, PluginBuildError::MissingIndexHtml));
}
