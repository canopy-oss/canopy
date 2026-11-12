use std::collections::HashSet;

use anyhow::anyhow;
use async_compression::tokio::bufread::GzipDecoder;
use async_compression::tokio::write::GzipEncoder;
use async_trait::async_trait;
use futures::stream::BoxStream;
use futures::{StreamExt, TryStreamExt};

use oci_client::{
    Client, Reference, RegistryOperation,
    client::Config,
    errors::OciDistributionError,
    manifest::{OciDescriptor, OciImageManifest},
};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_tar::{Archive, Builder, Entry, Header};
use tokio_util::io::{ReaderStream, StreamReader};

use crate::{
    FileStream, InvalidPluginFile, PluginConfig, PluginData, PluginFilePath, PluginIdentity,
    PluginPublisher, PluginSource, PluginSourceError,
};

const ARTIFACT_TYPE: &str = "application/vnd.canopy.plugin.v1";
const CONFIG_MEDIA_TYPE: &str = "application/vnd.canopy.plugin.config.v1+json";
const LAYER_MEDIA_TYPE: &str = "application/vnd.oci.image.layer.v1.tar+gzip";
const STREAM_BUFFER_SIZE: usize = 64 * 1024;

pub mod registry;

pub use registry::{InvalidRegistry, OciRegistry};

pub struct OciRegistryPluginSource {
    registries: Vec<OciRegistry>,
    write_registry: OciRegistry,
    client: Client,
}

struct CanopyOciPlugin {
    _schema_version: u32,
    reference: Reference,
    data_location: OciDescriptor,
    config: PluginConfig,
}

impl OciRegistryPluginSource {
    pub fn new(registries: Vec<OciRegistry>, write_registry: OciRegistry, client: Client) -> Self {
        Self {
            registries,
            write_registry,
            client,
        }
    }

    async fn discover_plugin(
        &self,
        identity: &PluginIdentity,
        registry: &OciRegistry,
    ) -> Result<CanopyOciPlugin, PluginSourceError> {
        let reference = registry.reference(identity);

        let (image, _) = self
            .client
            .pull_image_manifest(&reference, registry.auth())
            .await?;

        let Some(artifact) = image.artifact_type.as_ref() else {
            return Err(PluginSourceError::InvalidPluginPackageContents);
        };

        let _schema_version = match artifact.as_str() {
            ARTIFACT_TYPE => Ok(1u32),
            _ => Err(PluginSourceError::InvalidPluginPackageContents),
        }?;

        if image.layers.len() != 1 || image.layers[0].media_type.as_str() != LAYER_MEDIA_TYPE {
            return Err(PluginSourceError::InvalidPluginPackageContents);
        }

        if image.config.media_type != CONFIG_MEDIA_TYPE {
            return Err(PluginSourceError::InvalidPluginManifest);
        }

        let mut config = Vec::new();

        self.client
            .pull_blob(&reference, &image.config, &mut config)
            .await?;

        let config = serde_json::from_slice(&config)
            .map_err(|_| PluginSourceError::InvalidPluginManifest)?;

        Ok(CanopyOciPlugin {
            _schema_version,
            reference,
            data_location: image.layers[0].clone(),
            config,
        })
    }

    async fn find_plugin(
        &self,
        identity: &PluginIdentity,
    ) -> Result<CanopyOciPlugin, PluginSourceError> {
        for registry in &self.registries {
            if let Ok(discovered) = self.discover_plugin(identity, registry).await {
                return Ok(discovered);
            }
        }

        Err(PluginSourceError::PluginUnavailable)
    }
}

impl From<OciDistributionError> for PluginSourceError {
    fn from(value: OciDistributionError) -> Self {
        Self::EngineError(value.into())
    }
}

impl<R: AsyncRead + Send + Unpin + 'static> TryFrom<Entry<R>> for FileStream {
    type Error = InvalidPluginFile;

    fn try_from(entry: Entry<R>) -> Result<Self, Self::Error> {
        if !entry.header().entry_type().is_file() || entry.link_name_bytes().is_some() {
            return Err(InvalidPluginFile(anyhow!(
                "plugins may only contain regular files"
            )));
        }

        let path = PluginFilePath::new(entry.path()?.into_owned())?;
        let size = entry.header().size()?;

        Ok(Self {
            path,
            size,
            reader: Box::new(entry),
        })
    }
}

#[async_trait]
impl PluginSource for OciRegistryPluginSource {
    async fn fetch(&self, identity: &PluginIdentity) -> Result<PluginData, PluginSourceError> {
        let plugin = self.find_plugin(identity).await?;

        let blob = self
            .client
            .pull_blob_stream(&plugin.reference, &plugin.data_location)
            .await?;

        let reader = StreamReader::new(blob.stream);
        let mut archive = Archive::new(GzipDecoder::new(reader));

        Ok(PluginData {
            config: plugin.config,
            files: archive
                .entries()?
                .map(|entry| Ok(FileStream::try_from(entry?)?))
                .boxed(),
        })
    }
}

async fn write_archive<W: AsyncWrite + Send + Unpin>(
    mut files: BoxStream<'static, Result<FileStream, PluginSourceError>>,
    writer: W,
) -> Result<(), PluginSourceError> {
    // Finish explicitly on success; dropping a failed/cancelled write must not
    // spawn a background task that tries to complete the archive.
    let mut archive = Builder::new_non_terminated(GzipEncoder::new(writer));
    let mut paths = HashSet::new();

    while let Some(file) = files.next().await {
        let mut file = file?;

        if !paths.insert(file.path.clone()) {
            return Err(InvalidPluginFile(anyhow!("duplicate plugin file path")).into());
        }

        let mut header = Header::new_gnu();
        header.set_size(file.size);
        header.set_mode(0o644);
        header.set_mtime(0);
        header.set_entry_type(tokio_tar::EntryType::Regular);
        let mut limited = (&mut file.reader).take(file.size);

        archive
            .append_data(&mut header, &file.path, &mut limited)
            .await?;

        if limited.limit() != 0 {
            return Err(InvalidPluginFile(anyhow!(
                "plugin file is shorter than its declared size"
            ))
            .into());
        }

        let mut extra = [0];

        if file.reader.read(&mut extra).await? != 0 {
            return Err(
                InvalidPluginFile(anyhow!("plugin file is longer than its declared size")).into(),
            );
        }
    }

    let mut encoder = archive.into_inner().await?;
    encoder.shutdown().await?;

    Ok(())
}

#[async_trait]
impl PluginPublisher for OciRegistryPluginSource {
    /// Streams a gzip-compressed tar layer to the write registry using chunked
    /// uploads. Publishing an existing version follows the registry's tag policy.
    async fn write(
        &self,
        identity: &PluginIdentity,
        data: PluginData,
    ) -> Result<(), PluginSourceError> {
        let reference = self.write_registry.reference(identity);

        let config = Config::new(
            serde_json::to_vec(&data.config)
                .map_err(|error| PluginSourceError::EngineError(error.into()))?,
            CONFIG_MEDIA_TYPE.to_owned(),
            None,
        );

        self.client
            .auth(
                &reference,
                self.write_registry.auth(),
                RegistryOperation::Push,
            )
            .await?;

        let (writer, reader) = tokio::io::duplex(STREAM_BUFFER_SIZE);

        let stream = ReaderStream::with_capacity(reader, STREAM_BUFFER_SIZE)
            .map_err(OciDistributionError::from);

        let upload = async {
            self.client
                .push_blob_stream_chunked(&reference, stream)
                .await
                .map_err(PluginSourceError::from)
        };

        // Poll both futures together so upload backpressure bounds archive buffering.
        // An error or cancellation drops both futures; no detached producer survives.
        let ((), layer) = futures::try_join!(write_archive(data.files, writer), upload)?;

        let mut manifest = OciImageManifest::build(&[], &config, None);
        manifest.artifact_type = Some(ARTIFACT_TYPE.to_owned());

        manifest.layers.push(OciDescriptor {
            media_type: LAYER_MEDIA_TYPE.to_owned(),
            digest: layer.blob_digest,
            size: i64::try_from(layer.size)
                .map_err(|_| PluginSourceError::InvalidPluginPackageContents)?,
            ..Default::default()
        });

        self.client
            .push_blob(&reference, config.data, &manifest.config.digest)
            .await?;

        self.client
            .push_manifest(&reference, &manifest.into())
            .await?;

        Ok(())
    }
}
