use canopy_plugin_cache::PluginIdentity;

#[derive(Clone, Debug, PartialEq)]
pub struct RootPlugin {
    pub name: String,
    pub version: String,
    pub instance_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Health {
    pub status: String,
}

pub struct RuntimeService {
    root: PluginIdentity,
    instance_id: Option<String>,
}

impl RuntimeService {
    pub fn new(root: PluginIdentity) -> Self {
        Self {
            root,
            instance_id: None,
        }
    }

    pub fn with_root_instance(mut self, instance_id: Option<String>) -> Self {
        self.instance_id = instance_id;

        self
    }

    pub fn root_plugin(&self) -> RootPlugin {
        RootPlugin {
            name: self.root.name.to_string(),
            version: self.root.version.to_string(),
            instance_id: self.instance_id.clone(),
        }
    }

    pub fn health(&self) -> Health {
        Health {
            status: "ok".into(),
        }
    }
}
