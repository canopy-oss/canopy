use std::sync::Arc;

use canopy_plugin_registry::{
    PluginPublisher,
    oci::{OciRegistry, OciRegistryPluginSource},
};
use oci_client::{
    client::{ClientConfig, ClientProtocol},
    secrets::RegistryAuth,
};

use crate::publish::{PublishReference, PublisherFactory, PublisherFactoryError};

/// OCI registry implementation of [`PublisherFactory`].
#[derive(Debug, Default, Clone, Copy)]
pub struct OciPublisherFactory;

impl OciPublisherFactory {
    pub fn new() -> Self {
        Self
    }
}

impl PublisherFactory for OciPublisherFactory {
    fn create(
        &self,
        reference: &PublishReference,
        plain_http: bool,
    ) -> Result<Arc<dyn PluginPublisher>, PublisherFactoryError> {
        let protocol = if plain_http {
            ClientProtocol::HttpsExcept(vec![reference.registry().to_owned()])
        } else {
            ClientProtocol::Https
        };

        let registry = OciRegistry::new(reference.registry(), RegistryAuth::Anonymous)
            .map_err(|error| PublisherFactoryError::Create(error.into()))?;

        let client = oci_client::Client::new(ClientConfig {
            protocol,
            ..Default::default()
        });

        Ok(Arc::new(OciRegistryPluginSource::new(
            Vec::new(),
            registry,
            client,
        )))
    }
}
