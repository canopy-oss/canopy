use canopy_plugin_registry::PluginVersion;

use crate::build::BuildProgress;

/// Standard-output implementation of [`BuildProgress`].
#[derive(Debug, Default, Clone, Copy)]
pub struct StdoutBuildProgress;

impl StdoutBuildProgress {
    pub fn new() -> Self {
        Self
    }
}

impl BuildProgress for StdoutBuildProgress {
    fn building_web(&self, package: &str, version: &PluginVersion) {
        println!("Building {package}@{version} with Dioxus...");
    }

    fn building_server(&self, package: &str) {
        println!("Building server component for {package}...");
    }
}
