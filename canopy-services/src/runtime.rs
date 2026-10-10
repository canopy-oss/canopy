use canopy_server_repositories::{
    object_store::ObjectRepository,
    plugin_store::{PluginRepository, PluginRepositoryError},
};

#[derive(Clone, Debug, PartialEq)]
pub struct RootPlugin {
    pub name: String,
    pub version: String,
    pub digest: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Health {
    pub status: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Greeting {
    pub message: String,
}

pub struct RuntimeService {
    plugins: Box<dyn PluginRepository>,
    // Retain the initialized connection for runtime object operations.
    _objects: Box<dyn ObjectRepository + Send + Sync>,
}

impl RuntimeService {
    pub fn new(
        plugins: Box<dyn PluginRepository>,
        objects: Box<dyn ObjectRepository + Send + Sync>,
    ) -> Self {
        Self {
            plugins,
            _objects: objects,
        }
    }

    pub async fn root_plugin(&self) -> Result<RootPlugin, PluginRepositoryError> {
        let plugin = self.plugins.root().await?;
        Ok(RootPlugin {
            name: plugin.name,
            version: plugin.version,
            digest: plugin.digest,
        })
    }

    pub fn health(&self) -> Health {
        Health {
            status: "ok".into(),
        }
    }

    pub fn greet(&self, name: Option<&str>) -> Greeting {
        Greeting {
            message: format!("hello, {}", name.unwrap_or("world")),
        }
    }
}
