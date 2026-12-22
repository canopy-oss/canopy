use std::{path::Path, rc::Rc, sync::Arc};

use canopy_client::{
    CredentialStore, DESKTOP_CLIENT_ID, OAuthClient, OAuthError, StandardOAuthClient,
    services::{
        credentials::{file::FileCredentialStore, keyring::KeyringCredentialStore},
        oauth::desktop::LoopbackOAuthBrowser,
    },
};
use canopy_host_nsh::{HostController, PLUGIN_SURFACE_COMPONENT};
use nsh_engine::App;
use nsh_platform_linux::{
    AppOptions, AppSource, AppView, AssetBase, ComponentContext, NativeComponent,
    gtk4::{self as gtk, prelude::*},
    run_app, set_ui_sets,
};
use serde_json::Value;

struct PluginSurface {
    controller: Arc<HostController>,
    container: gtk::Box,
    active: Option<(String, Rc<AppView>)>,
}

impl PluginSurface {
    fn new(controller: Arc<HostController>) -> Self {
        let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
        container.set_hexpand(true);
        container.set_vexpand(true);

        Self {
            controller,
            container,
            active: None,
        }
    }

    fn mount(&mut self, surface_id: &str) {
        if self
            .active
            .as_ref()
            .is_some_and(|(active_id, _)| active_id == surface_id)
        {
            return;
        }

        self.unmount();

        let Some(prepared) = self.controller.surface(surface_id) else {
            return;
        };

        let mut options = AppOptions::default();
        options.appearance = prepared.appearance;
        options.host = prepared.host_channel;
        options.asset_base = Some(AssetBase::Http(prepared.asset_base_url));

        let view = AppView::new(options);
        let child_widget = view.widget();
        child_widget.set_hexpand(true);
        child_widget.set_vexpand(true);

        self.container.append(&child_widget);
        view.load(App::from(prepared.bundle));

        self.active = Some((surface_id.to_owned(), view));
    }

    fn unmount(&mut self) {
        if let Some((_, view)) = self.active.take() {
            self.container.remove(&view.widget());
            view.stop();
        }
    }
}

impl Drop for PluginSurface {
    fn drop(&mut self) {
        self.unmount();
    }
}

impl NativeComponent for PluginSurface {
    fn widget(&self) -> gtk::Widget {
        self.container.clone().upcast()
    }

    fn set_prop(&mut self, name: &str, value: Option<&Value>) {
        if name != "surfaceId" {
            return;
        }

        match value.and_then(Value::as_str) {
            Some(surface_id) if !surface_id.is_empty() => self.mount(surface_id),
            _ => self.unmount(),
        }
    }
}

pub(crate) fn credential_store(data_dir: &Path) -> Arc<dyn CredentialStore> {
    if std::env::var("CANOPY_APP_CREDENTIAL_STORE").as_deref() == Ok("file") {
        return Arc::new(FileCredentialStore::new(Some(data_dir.to_path_buf())));
    }

    Arc::new(KeyringCredentialStore::for_service("dev.canopy.app"))
}

pub(crate) fn oauth_client() -> Result<Arc<dyn OAuthClient>, OAuthError> {
    Ok(Arc::new(StandardOAuthClient::new(
        DESKTOP_CLIENT_ID,
        Arc::new(LoopbackOAuthBrowser),
    )?))
}

/// Runs the Canopy native host on Linux (GTK 4).
pub fn run(controller: Arc<HostController>) -> anyhow::Result<()> {
    set_ui_sets(vec![nsh_base::registry(), nsh_longbridge::registry()]);

    let mut options = AppOptions::default();
    options.app_id = "dev.canopy.app".to_owned();
    options.title = "Canopy".to_owned();
    options.size = (1280, 820);
    options.appearance = controller.appearance();
    options.host = controller.shell_channel();

    let surface_controller = Arc::clone(&controller);

    options.components.register(
        PLUGIN_SURFACE_COMPONENT,
        Rc::new(move |_ctx: ComponentContext| {
            Box::new(PluginSurface::new(Arc::clone(&surface_controller)))
        }),
    );

    let bundle = controller.shell_bundle()?;

    run_app(AppSource::Bundle(bundle), options);

    Ok(())
}
