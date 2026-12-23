mod oauth;

use std::{
    path::Path,
    rc::Rc,
    sync::{Arc, OnceLock},
};

use canopy_client::{
    CredentialStore, MOBILE_CLIENT_ID, OAuthClient, OAuthError, StandardOAuthClient,
    services::credentials::{file::FileCredentialStore, keyring::KeyringCredentialStore},
};
use canopy_host_nsh::{HostController, PLUGIN_SURFACE_COMPONENT};
use nsh_platform_ios::{
    AppOptions, AppSource, AppView, AssetBase, ComponentContext, Components, NativeComponent,
    SurfaceOptions, run_app, set_components, set_ui_sets,
};
use objc2::{MainThreadMarker, MainThreadOnly, rc::Retained};
use objc2_core_foundation::CGRect;
use objc2_ui_kit::{UIView, UIViewAutoresizing};
use serde_json::Value;

static ACTIVE_CONTROLLER: OnceLock<Arc<HostController>> = OnceLock::new();

struct PluginSurface {
    mtm: MainThreadMarker,
    controller: Arc<HostController>,
    container: Retained<UIView>,
    active: Option<(String, AppView)>,
}

impl PluginSurface {
    fn new(mtm: MainThreadMarker, controller: Arc<HostController>) -> Self {
        let container = UIView::initWithFrame(UIView::alloc(mtm), CGRect::ZERO);

        container.setAutoresizingMask(
            UIViewAutoresizing::FlexibleWidth | UIViewAutoresizing::FlexibleHeight,
        );

        Self {
            mtm,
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

        let mut options = SurfaceOptions::default();
        options.host = prepared.host_channel;
        options.asset_base = Some(AssetBase::Http(prepared.asset_base_url));

        let view = AppView::new(self.mtm, self.container.bounds(), options);
        view.set_appearance(prepared.appearance);
        self.container.addSubview(view.view());
        view.load(prepared.bundle);

        self.active = Some((surface_id.to_owned(), view));
    }

    fn unmount(&mut self) {
        if let Some((_, view)) = self.active.take() {
            view.view().removeFromSuperview();
        }
    }
}

impl Drop for PluginSurface {
    fn drop(&mut self) {
        self.unmount();
    }
}

impl NativeComponent for PluginSurface {
    fn view(&self) -> &UIView {
        &self.container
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

fn register_ios_components(components: &Components) {
    let Some(controller) = ACTIVE_CONTROLLER.get().cloned() else {
        return;
    };

    components.register(
        PLUGIN_SURFACE_COMPONENT,
        Rc::new(move |_ctx: ComponentContext| {
            let mtm = MainThreadMarker::new().expect("NativeComponent factory runs on main thread");
            Box::new(PluginSurface::new(mtm, Arc::clone(&controller)))
        }),
    );
}

pub(crate) fn credential_store(data_dir: &Path) -> Arc<dyn CredentialStore> {
    if std::env::var("CANOPY_APP_CREDENTIAL_STORE").as_deref() == Ok("file") {
        return Arc::new(FileCredentialStore::new(Some(data_dir.to_path_buf())));
    }

    Arc::new(KeyringCredentialStore::for_service("dev.canopy.app"))
}

pub(crate) fn oauth_client() -> Result<Arc<dyn OAuthClient>, OAuthError> {
    Ok(Arc::new(StandardOAuthClient::new(
        MOBILE_CLIENT_ID,
        Arc::new(oauth::IosOAuthBrowser::default()),
    )?))
}

/// Runs the Canopy native host on iOS (UIKit).
pub fn run(controller: Arc<HostController>) -> anyhow::Result<()> {
    let _ = ACTIVE_CONTROLLER.set(Arc::clone(&controller));

    set_ui_sets(vec![nsh_base::registry(), nsh_longbridge::registry()]);
    set_components(register_ios_components);

    let mut options = AppOptions::default();
    options.host = controller.shell_channel();

    let bundle = controller.shell_bundle()?;

    run_app(AppSource::Bundle(bundle), options);

    Ok(())
}
