use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use canopy_plugin_registry::{
    FileStream, PluginConfig, PluginData, PluginFilePath, PluginIdentity, PluginPublisher,
    oci::{OciRegistry, OciRegistryPluginSource},
};
use futures::{StreamExt, stream};
use oci_client::{
    Reference,
    client::{ClientConfig, ClientProtocol},
    secrets::RegistryAuth,
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(crate) struct BuildManifest {
    pub name: String,
    pub version: String,
}

pub(crate) fn files(directory: &Path) -> Result<Vec<(PluginFilePath, PathBuf)>> {
    let mut files = Vec::new();

    for entry in walkdir::WalkDir::new(directory).follow_links(false) {
        let entry = entry?;
        ensure!(
            !entry.file_type().is_symlink(),
            "plugin files cannot be symlinks"
        );

        if entry.file_type().is_dir() {
            continue;
        }

        ensure!(
            entry.file_type().is_file(),
            "plugin may only contain regular files"
        );

        let path = PluginFilePath::new(entry.path().strip_prefix(directory)?)?;
        files.push((path, entry.path().to_owned()));
    }

    files.sort_by(|left, right| left.0.as_path().cmp(right.0.as_path()));

    Ok(files)
}

pub(crate) async fn push(directory: &Path, reference: &str, plain_http: bool) -> Result<()> {
    let host = reference.split('/').next().context("missing registry")?;
    ensure!(
        reference.contains('/')
            && (host.contains('.') || host.contains(':') || host == "localhost"),
        "use a fully qualified OCI reference"
    );

    let reference: Reference = reference.parse().context("invalid OCI reference")?;
    ensure!(
        reference.digest().is_none(),
        "publishing requires a version tag, not a digest"
    );

    let identity = PluginIdentity {
        name: reference.repository().parse()?,
        version: reference
            .tag()
            .context("publishing requires a version tag")?
            .parse()?,
    };

    let data = directory_data(directory, &identity).await?;

    let protocol = if plain_http {
        ClientProtocol::HttpsExcept(vec![reference.registry().to_owned()])
    } else {
        ClientProtocol::Https
    };

    let registry = OciRegistry::new(reference.registry(), RegistryAuth::Anonymous)?;

    let publisher = OciRegistryPluginSource::new(
        Vec::new(),
        registry,
        oci_client::Client::new(ClientConfig {
            protocol,
            ..Default::default()
        }),
    );

    publisher.write(&identity, data).await?;

    Ok(())
}

async fn directory_data(directory: &Path, identity: &PluginIdentity) -> Result<PluginData> {
    let manifest: BuildManifest =
        serde_json::from_slice(&tokio::fs::read(directory.join("plugin.json")).await?)?;
    ensure!(
        manifest.name == identity.name.as_str() && manifest.version == identity.version.as_str(),
        "publish identity must match the build's name and version (browser asset paths are fixed at build time)"
    );

    let files = files(&directory.join("files"))?;
    ensure!(
        files
            .iter()
            .any(|(path, _)| path.as_path() == Path::new("index.html")),
        "plugin is missing index.html"
    );

    ensure!(
        files
            .iter()
            .any(|(path, _)| *path == PluginFilePath::server_module()),
        "plugin is missing server.wasm"
    );

    Ok(PluginData {
        config: PluginConfig {},
        files: stream::iter(files)
            .then(|(path, source)| async move {
                let reader = tokio::fs::File::open(source).await?;
                let size = reader.metadata().await?.len();

                Ok(FileStream {
                    path,
                    size,
                    reader: Box::new(reader),
                })
            })
            .boxed(),
    })
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncReadExt;

    use super::*;

    fn fixture() -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();

        let files = directory.path().join("files");
        std::fs::create_dir_all(files.join("assets")).unwrap();

        std::fs::write(
            directory.path().join("plugin.json"),
            br#"{"name":"test/plugin","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(files.join("index.html"), "<html>plugin</html>").unwrap();
        std::fs::write(files.join("server.wasm"), "component").unwrap();
        std::fs::write(files.join("assets/app.js"), "javascript").unwrap();

        directory
    }

    fn identity(version: &str) -> PluginIdentity {
        PluginIdentity {
            name: "test/plugin".parse().unwrap(),
            version: version.parse().unwrap(),
        }
    }

    #[tokio::test]
    async fn streams_directory_files_using_the_registry_contract() {
        let directory = fixture();
        let mut data = directory_data(directory.path(), &identity("1.0.0"))
            .await
            .unwrap();

        let mut paths = Vec::new();

        while let Some(file) = data.files.next().await {
            let mut file = file.unwrap();

            let mut content = Vec::new();
            file.reader.read_to_end(&mut content).await.unwrap();

            assert_eq!(file.size, content.len() as u64);
            paths.push(file.path.to_string());
        }

        assert_eq!(paths, ["assets/app.js", "index.html", "server.wasm"]);
    }

    #[tokio::test]
    async fn publishing_rejects_a_changed_identity_and_missing_server_component() {
        let directory = fixture();

        assert!(
            directory_data(directory.path(), &identity("2.0.0"))
                .await
                .is_err()
        );

        std::fs::remove_file(directory.path().join("files/server.wasm")).unwrap();

        assert!(
            directory_data(directory.path(), &identity("1.0.0"))
                .await
                .is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn publishing_refuses_symlinks() {
        let directory = fixture();

        std::os::unix::fs::symlink(
            directory.path().join("plugin.json"),
            directory.path().join("files/link"),
        )
        .unwrap();

        assert!(files(&directory.path().join("files")).is_err());
    }
}
