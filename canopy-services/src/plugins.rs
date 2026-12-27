//! Tenant-scoped plugin package installation, catalog queries, asset serving, and bounded bundle cache.

use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use async_trait::async_trait;
use canopy_protocol::{ApiScope, JsonObject, PluginDigest, PluginFilePath, PluginName};
use canopy_server_repositories::{
    plugin::{
        InstalledPlugin, NewInstalledPlugin, NewPluginInstance, PluginDescription,
        PluginRepository, PluginRepositoryError,
    },
    users::UserRole,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncRead;

use crate::{
    authn::AuthenticatedPrincipal,
    authz::{AccessRequirement, AuthorizationError, AuthorizationService},
    object_storage::{ObjectKey, ObjectStorage, ObjectStorageError},
    rpc::{PluginDescriber, PluginExecutorError},
};

pub mod archive;
mod cache;
pub mod npm_package;
pub mod storage;
pub mod sweep;

pub use archive::{MAX_COMPRESSED_ARCHIVE_BYTES, PluginArchiveError, StagedArchive};
pub use cache::ReadThroughPluginDataCache;
pub use npm_package::{NpmPluginPackage, NpmPluginPackageError};
pub use storage::{
    DEFAULT_MAX_CACHE_BYTES, DiskBackedPluginStorage, PluginCacheStorage, PluginCacheStorageError,
    WriteTransaction,
};
pub use sweep::{SweepPluginBlobs, SweepPluginBlobsConfig};

use npm_package::validate_description;

const DEFAULT_PLUGIN_STORAGE_PREFIX: ObjectKey = ObjectKey::new_unchecked("plugins");
const PLUGIN_ARCHIVE_CONTENT_TYPE: &str = "application/gzip";
const ASSET_CACHE_CONTROL: &str = "private, no-cache";
const ASSET_CSP: &str = "sandbox; default-src 'none'";
const TENANT_MANAGEMENT_ROLES: &[UserRole] = &[UserRole::Owner, UserRole::Admin];
const TENANT_MEMBER_ROLES: &[UserRole] = &[UserRole::Owner, UserRole::Admin, UserRole::Member];

struct PreparedPackage {
    package: NpmPluginPackage,
    staged: StagedArchive,
    description: Option<String>,
    config_schema: Option<serde_json::Value>,
}

/// Configuration for plugin archive storage in [`ObjectStorage`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PluginStorageConfig {
    pub prefix: ObjectKey,
    pub max_archive_bytes: u64,
}

impl Default for PluginStorageConfig {
    fn default() -> Self {
        Self {
            prefix: DEFAULT_PLUGIN_STORAGE_PREFIX,
            max_archive_bytes: MAX_COMPRESSED_ARCHIVE_BYTES,
        }
    }
}

/// Builds the [`ObjectKey`] for a stored raw npm plugin archive under `prefix`.
pub fn plugin_archive_key(prefix: &ObjectKey, digest: &PluginDigest) -> ObjectKey {
    prefix
        .join_segment(&format!("{}.tgz", digest.as_str()))
        .expect("validated PluginDigest produces a valid object key segment")
}

/// Errors returned by [`PluginDataCache`].
#[derive(Debug, thiserror::Error)]
pub enum PluginDataCacheError {
    #[error("provider error: {0}")]
    ProviderError(#[source] anyhow::Error),
    #[error("failed to load, plugin unavailable")]
    PluginUnavailable,
}

impl From<PluginCacheStorageError> for PluginDataCacheError {
    fn from(value: PluginCacheStorageError) -> Self {
        Self::ProviderError(value.into())
    }
}

impl From<PluginArchiveError> for PluginDataCacheError {
    fn from(value: PluginArchiveError) -> Self {
        Self::ProviderError(value.into())
    }
}

/// Local uncompressed file cache for content-addressed plugin bundles.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait PluginDataCache: Send + Sync {
    async fn open(
        &self,
        digest: &PluginDigest,
        path: &PluginFilePath,
    ) -> Result<Option<Box<dyn AsyncRead + Send + Unpin>>, PluginDataCacheError>;
}

/// Streaming frontend/static file returned by [`PluginDataService::file`].
pub struct PluginAsset {
    pub body: Box<dyn AsyncRead + Send + Unpin>,
    pub content_type: String,
    pub etag: String,
    pub cache_control: &'static str,
    pub content_security_policy: &'static str,
}

/// Errors returned by [`PluginDataService`].
#[derive(Debug, thiserror::Error)]
pub enum PluginDataServiceError {
    #[error("access denied")]
    Forbidden,
    #[error("credential lacks required scope: {0}")]
    InsufficientScope(ApiScope),
    #[error("installed plugin or asset not found")]
    NotFound,
    #[error("plugin is still referenced by active instances")]
    InUse,
    #[error("plugin archive exceeds maximum size of {max_bytes} bytes")]
    TooLarge { max_bytes: u64 },
    #[error("{0}")]
    InvalidPackage(String),
    #[error("internal error: {0}")]
    Internal(#[source] anyhow::Error),
}

impl From<AuthorizationError> for PluginDataServiceError {
    fn from(error: AuthorizationError) -> Self {
        match error {
            AuthorizationError::Forbidden => Self::Forbidden,
            AuthorizationError::InsufficientScope(scope) => Self::InsufficientScope(scope),
            AuthorizationError::Internal(error) => Self::Internal(error),
        }
    }
}

impl From<PluginRepositoryError> for PluginDataServiceError {
    fn from(error: PluginRepositoryError) -> Self {
        match error {
            PluginRepositoryError::NotFound => Self::NotFound,
            other => Self::Internal(other.into()),
        }
    }
}

impl From<ObjectStorageError> for PluginDataServiceError {
    fn from(error: ObjectStorageError) -> Self {
        match error {
            ObjectStorageError::TooLarge { max_bytes } => Self::TooLarge { max_bytes },
            ObjectStorageError::Storage(error) => Self::Internal(error),
        }
    }
}

impl From<PluginDataCacheError> for PluginDataServiceError {
    fn from(error: PluginDataCacheError) -> Self {
        match error {
            PluginDataCacheError::PluginUnavailable => Self::NotFound,
            PluginDataCacheError::ProviderError(error) => Self::Internal(error),
        }
    }
}

impl From<NpmPluginPackageError> for PluginDataServiceError {
    fn from(error: NpmPluginPackageError) -> Self {
        match error {
            NpmPluginPackageError::TooLarge { max_bytes } => Self::TooLarge { max_bytes },
            NpmPluginPackageError::Invalid(message) => Self::InvalidPackage(message),
        }
    }
}

impl From<PluginArchiveError> for PluginDataServiceError {
    fn from(error: PluginArchiveError) -> Self {
        match error {
            PluginArchiveError::TooLarge { max_bytes } => Self::TooLarge { max_bytes },
            PluginArchiveError::Read(error) => {
                Self::InvalidPackage(format!("failed to read plugin archive body: {error}"))
            }
            PluginArchiveError::Invalid(error) => Self::InvalidPackage(error.to_string()),
            PluginArchiveError::Io(error) => Self::Internal(error),
        }
    }
}

/// Top-level service managing per-tenant plugin packages, root plugin selection, and plugin file reads.
pub struct PluginDataService {
    plugins: Arc<dyn PluginRepository>,
    storage: Arc<dyn ObjectStorage>,
    cache: Arc<dyn PluginDataCache>,
    authorization: Arc<AuthorizationService>,
    describer: Arc<dyn PluginDescriber>,
    config: PluginStorageConfig,
}

impl PluginDataService {
    pub fn new(
        plugins: Arc<dyn PluginRepository>,
        storage: Arc<dyn ObjectStorage>,
        cache: Arc<dyn PluginDataCache>,
        authorization: Arc<AuthorizationService>,
        describer: Arc<dyn PluginDescriber>,
        config: PluginStorageConfig,
    ) -> Self {
        Self {
            plugins,
            storage,
            cache,
            authorization,
            describer,
            config,
        }
    }

    pub fn max_archive_bytes(&self) -> u64 {
        self.config.max_archive_bytes
    }

    /// Authorizes `principal` for tenant plugin management operations.
    #[tracing::instrument(
        skip_all,
        level = "debug",
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id)
    )]
    pub async fn authorize_manage(
        &self,
        principal: &AuthenticatedPrincipal,
    ) -> Result<(), PluginDataServiceError> {
        self.authorization
            .authorize(
                principal,
                &AccessRequirement::TenantRole {
                    roles: TENANT_MANAGEMENT_ROLES,
                    scope: ApiScope::AdminWrite,
                },
            )
            .await?;

        Ok(())
    }

    async fn prepare_package(
        &self,
        staged: StagedArchive,
    ) -> Result<PreparedPackage, PluginDataServiceError> {
        let file = staged.open_std()?;
        let digest = staged.digest().clone();

        let span = tracing::Span::current();

        let package = tokio::task::spawn_blocking(move || {
            span.in_scope(|| NpmPluginPackage::inspect_reader(file, digest))
        })
        .await
        .map_err(|error| PluginDataServiceError::Internal(error.into()))??;

        let (manifest_description, config_schema) =
            if let Some(server_module) = &package.server_module {
                match self.describer.describe_source(server_module).await {
                    Ok(data) => {
                        let config_schema = data
                            .value
                            .config_schema
                            .as_ref()
                            .map(serde_json::to_value)
                            .transpose()
                            .map_err(|error| PluginDataServiceError::Internal(error.into()))?;

                        let description = validate_description(data.value.description.clone())?;

                        (description, config_schema)
                    }
                    Err(PluginExecutorError::PluginFault(error)) => {
                        return Err(PluginDataServiceError::InvalidPackage(format!(
                            "server module failed validation: {error}"
                        )));
                    }
                    Err(PluginExecutorError::Timeout) => {
                        return Err(PluginDataServiceError::InvalidPackage(
                            "server module timed out during manifest inspection".to_owned(),
                        ));
                    }
                    Err(error) => {
                        return Err(PluginDataServiceError::Internal(error.into()));
                    }
                }
            } else {
                (None, None)
            };

        let description = manifest_description.or_else(|| package.description.clone());

        Ok(PreparedPackage {
            package,
            staged,
            description,
            config_schema,
        })
    }

    /// Streams and validates an uploaded npm `.tgz` package, streams the raw tarball into object
    /// storage, inspects its optional QuickJS server manifest, and registers it for the caller's tenant.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id)
    )]
    pub async fn install<R>(
        &self,
        principal: &AuthenticatedPrincipal,
        archive: R,
    ) -> Result<InstalledPlugin, PluginDataServiceError>
    where
        R: AsyncRead + Send + Unpin,
    {
        self.authorize_manage(principal).await?;

        let staged = StagedArchive::from_reader(archive, self.config.max_archive_bytes).await?;
        let prepared = self.prepare_package(staged).await?;
        let object_key = plugin_archive_key(&self.config.prefix, &prepared.package.digest);

        self.plugins
            .touch_plugin_blob(&prepared.package.digest, Utc::now())
            .await?;

        let stream = prepared
            .staged
            .to_object_stream(PLUGIN_ARCHIVE_CONTENT_TYPE)?;

        self.storage.put(&object_key, stream).await?;

        let mut tx = self
            .plugins
            .begin_transaction(principal.tenant_id, principal.user_id)
            .await?;

        let previous = tx.get_installed_plugin(&prepared.package.name).await?;

        tx.enable_default_plugin(&prepared.package.name).await?;

        let installed = tx
            .upsert_installed_plugin(NewInstalledPlugin {
                name: prepared.package.name,
                version: prepared.package.version,
                display_name: prepared.package.display_name,
                description: prepared.description,
                config_schema: prepared.config_schema,
                digest: prepared.package.digest,
            })
            .await?;

        let now = Utc::now();

        tx.touch_plugin_blob(&installed.digest, now).await?;

        if let Some(previous) = previous
            && previous.digest != installed.digest
        {
            tx.touch_plugin_blob(&previous.digest, now).await?;
        }

        tx.commit().await?;

        tracing::info!(
            tenant_id = %principal.tenant_id,
            plugin = %installed.name,
            version = %installed.version,
            digest = %installed.digest,
            "installed plugin"
        );

        Ok(installed)
    }

    /// Synchronizes server-wide default plugins from bundled `.tgz` archive paths (later entries override earlier ones).
    #[tracing::instrument(skip_all, fields(archive_count = archive_paths.len()))]
    pub async fn sync_default_plugins(
        &self,
        archive_paths: Vec<PathBuf>,
    ) -> Result<Vec<InstalledPlugin>, PluginDataServiceError> {
        let mut desired: BTreeMap<PluginName, PreparedPackage> = BTreeMap::new();

        for path in archive_paths {
            let staged = StagedArchive::from_path(path, self.config.max_archive_bytes).await?;
            let prepared = self.prepare_package(staged).await?;

            desired.insert(prepared.package.name.clone(), prepared);
        }

        let existing: BTreeMap<PluginName, InstalledPlugin> = self
            .plugins
            .list_default_plugins()
            .await?
            .into_iter()
            .map(|plugin| (plugin.name.clone(), plugin))
            .collect();

        let mut synced = Vec::with_capacity(desired.len());

        for (name, prepared) in &desired {
            if let Some(current) = existing.get(name)
                && current.digest == prepared.package.digest
                && current.version == prepared.package.version
                && current.display_name == prepared.package.display_name
                && current.description == prepared.description
                && current.config_schema == prepared.config_schema
            {
                synced.push(current.clone());
                continue;
            }

            let now = Utc::now();
            let object_key = plugin_archive_key(&self.config.prefix, &prepared.package.digest);

            self.plugins
                .touch_plugin_blob(&prepared.package.digest, now)
                .await?;

            let stream = prepared
                .staged
                .to_object_stream(PLUGIN_ARCHIVE_CONTENT_TYPE)?;

            self.storage.put(&object_key, stream).await?;

            let installed = self
                .plugins
                .upsert_default_plugin(NewInstalledPlugin {
                    name: prepared.package.name.clone(),
                    version: prepared.package.version.clone(),
                    display_name: prepared.package.display_name.clone(),
                    description: prepared.description.clone(),
                    config_schema: prepared.config_schema.clone(),
                    digest: prepared.package.digest.clone(),
                })
                .await?;

            self.plugins
                .touch_plugin_blob(&installed.digest, now)
                .await?;

            if let Some(previous) = existing.get(name)
                && previous.digest != installed.digest
            {
                self.plugins
                    .touch_plugin_blob(&previous.digest, now)
                    .await?;
            }

            synced.push(installed);
        }

        for (old_name, old_plugin) in existing {
            if desired.contains_key(&old_name) {
                continue;
            }

            let in_use = self
                .plugins
                .count_unoverridden_instances_for_default_plugin(&old_name)
                .await?;

            if in_use > 0 {
                tracing::warn!(
                    plugin = %old_name,
                    instances = in_use,
                    "keeping removed default plugin while active instances still reference it",
                );
                continue;
            }

            if let Some(removed) = self.plugins.delete_default_plugin(&old_name).await? {
                self.plugins
                    .touch_plugin_blob(&removed.digest, Utc::now())
                    .await?;
            } else {
                self.plugins
                    .touch_plugin_blob(&old_plugin.digest, Utc::now())
                    .await?;
            }
        }

        Ok(synced)
    }

    /// Lists all plugins installed in the caller's tenant.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id)
    )]
    pub async fn list(
        &self,
        principal: &AuthenticatedPrincipal,
    ) -> Result<Vec<InstalledPlugin>, PluginDataServiceError> {
        self.authorization
            .authorize(
                principal,
                &AccessRequirement::TenantRole {
                    roles: TENANT_MEMBER_ROLES,
                    scope: ApiScope::Read,
                },
            )
            .await?;

        Ok(self
            .plugins
            .list_installed_plugins(principal.tenant_id)
            .await?)
    }

    /// Opens a static frontend asset file for an installed plugin in the caller's tenant.
    #[tracing::instrument(
        skip_all,
        level = "debug",
        fields(tenant_id = %principal.tenant_id, plugin = %name, path = %path)
    )]
    pub async fn file(
        &self,
        principal: &AuthenticatedPrincipal,
        name: &PluginName,
        path: &PluginFilePath,
    ) -> Result<PluginAsset, PluginDataServiceError> {
        self.authorization
            .authorize(
                principal,
                &AccessRequirement::TenantRole {
                    roles: TENANT_MEMBER_ROLES,
                    scope: ApiScope::Read,
                },
            )
            .await?;

        if *path == PluginFilePath::server_module() || path.as_path().starts_with("_server") {
            return Err(PluginDataServiceError::NotFound);
        }

        let installed = self
            .plugins
            .get_installed_plugin(principal.tenant_id, name)
            .await?
            .ok_or(PluginDataServiceError::NotFound)?;

        let body = self
            .cache
            .open(&installed.digest, path)
            .await?
            .ok_or(PluginDataServiceError::NotFound)?;

        Ok(PluginAsset {
            body,
            content_type: mime_guess::from_path(path.as_path())
                .first_or_octet_stream()
                .to_string(),
            etag: format!("\"{}\"", installed.digest.as_str()),
            cache_control: ASSET_CACHE_CONTROL,
            content_security_policy: ASSET_CSP,
        })
    }

    /// Removes a plugin from the caller's tenant when no active instances reference it,
    /// deleting any tenant override and disabling the server default if present.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, plugin = %name)
    )]
    pub async fn remove(
        &self,
        principal: &AuthenticatedPrincipal,
        name: PluginName,
    ) -> Result<InstalledPlugin, PluginDataServiceError> {
        self.authorize_manage(principal).await?;

        let mut tx = self
            .plugins
            .begin_transaction(principal.tenant_id, principal.user_id)
            .await?;

        let in_use = tx.count_instances_for_plugin(&name).await?;

        if in_use > 0 {
            return Err(PluginDataServiceError::InUse);
        }

        let existing = tx
            .get_installed_plugin(&name)
            .await?
            .ok_or(PluginDataServiceError::NotFound)?;

        if let Some(removed_override) = tx.delete_installed_plugin(&name).await? {
            tx.touch_plugin_blob(&removed_override.digest, Utc::now())
                .await?;
        }

        if tx.get_default_plugin(&name).await?.is_some() {
            tx.disable_default_plugin(&name).await?;
        }

        tx.commit().await?;

        tracing::info!(
            tenant_id = %principal.tenant_id,
            plugin = %existing.name,
            version = %existing.version,
            "removed plugin"
        );

        Ok(existing)
    }

    /// Re-enables a server-wide default plugin for the caller's tenant, removing any tenant override.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, plugin = %name)
    )]
    pub async fn enable_default(
        &self,
        principal: &AuthenticatedPrincipal,
        name: PluginName,
    ) -> Result<InstalledPlugin, PluginDataServiceError> {
        self.authorize_manage(principal).await?;

        let mut tx = self
            .plugins
            .begin_transaction(principal.tenant_id, principal.user_id)
            .await?;

        let default_plugin = tx
            .get_default_plugin(&name)
            .await?
            .ok_or(PluginDataServiceError::NotFound)?;

        tx.enable_default_plugin(&name).await?;

        if let Some(removed_override) = tx.delete_installed_plugin(&name).await? {
            tx.touch_plugin_blob(&removed_override.digest, Utc::now())
                .await?;
        }

        tx.commit().await?;

        Ok(default_plugin)
    }

    /// Instantiates an installed plugin as the caller's tenant root plugin.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, plugin = %name)
    )]
    pub async fn set_root_plugin(
        &self,
        principal: &AuthenticatedPrincipal,
        name: PluginName,
        config: JsonObject,
    ) -> Result<PluginDescription, PluginDataServiceError> {
        self.authorize_manage(principal).await?;

        let mut tx = self
            .plugins
            .begin_transaction(principal.tenant_id, principal.user_id)
            .await?;

        let previous_root = tx.get_root_plugin_instance().await?;

        let installed = tx
            .get_installed_plugin(&name)
            .await?
            .ok_or(PluginDataServiceError::NotFound)?;

        let instance = tx
            .create_instance(NewPluginInstance {
                plugin: installed.name.clone(),
                parent: None,
                config,
                metadata: JsonObject::new(),
            })
            .await?;

        tx.set_root_plugin_instance(instance.id).await?;

        if previous_root != instance.id {
            tx.delete_instance(previous_root).await?;
        }

        tx.commit().await?;

        tracing::info!(
            tenant_id = %principal.tenant_id,
            plugin = %installed.name,
            version = %installed.version,
            instance_id = %instance.id,
            "updated tenant root plugin"
        );

        Ok(PluginDescription {
            instance_id: instance.id,
            name: installed.name,
            version: installed.version,
        })
    }
}

#[cfg(test)]
mod tests;
