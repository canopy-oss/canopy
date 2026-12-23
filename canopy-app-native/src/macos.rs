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
use nsh_platform_macos::{
    AppOptions, AppSource, AppView, AssetBase, ComponentContext, Components, NativeComponent,
    objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained},
    objc2_app_kit::{NSAutoresizingMaskOptions, NSView},
    run_app, set_ui_sets,
};
use serde_json::Value;

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "CanopyPluginSurfaceContainer"]
    struct PluginSurfaceContainer;

    impl PluginSurfaceContainer {
        #[unsafe(method(layout))]
        fn layout_subviews(&self) {
            let _: () = unsafe { msg_send![super(self), layout] };
            let bounds = self.bounds();

            for subview in self.subviews() {
                subview.setFrame(bounds);
            }
        }
    }
);

impl PluginSurfaceContainer {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![mtm.alloc::<Self>(), init] }
    }
}

struct PluginSurface {
    mtm: MainThreadMarker,
    controller: Arc<HostController>,
    container: Retained<PluginSurfaceContainer>,
    active: Option<(String, Rc<AppView>)>,
}

impl PluginSurface {
    fn new(mtm: MainThreadMarker, controller: Arc<HostController>) -> Self {
        Self {
            mtm,
            controller,
            container: PluginSurfaceContainer::new(mtm),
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
        register_plugin_surface(&mut options.components, Arc::clone(&self.controller));

        let view = AppView::new(self.mtm, options);
        let child_ns = view.view();

        child_ns.setFrame(self.container.bounds());

        child_ns.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );

        self.container.addSubview(&child_ns);
        self.container.setNeedsLayout(true);
        view.load(App::from(prepared.bundle));

        self.active = Some((surface_id.to_owned(), view));
    }

    fn unmount(&mut self) {
        if let Some((_, view)) = self.active.take() {
            view.view().removeFromSuperview();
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
    fn view(&self) -> Retained<NSView> {
        self.container.clone().into_super()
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

fn register_plugin_surface(components: &mut Components, controller: Arc<HostController>) {
    components.register(
        PLUGIN_SURFACE_COMPONENT,
        Rc::new(move |_ctx: ComponentContext| {
            let mtm = MainThreadMarker::new().expect("NativeComponent factory runs on main thread");
            Box::new(PluginSurface::new(mtm, Arc::clone(&controller)))
        }),
    );
}

/// Runs the Canopy native host on macOS.
pub fn run(controller: Arc<HostController>) -> anyhow::Result<()> {
    set_ui_sets(vec![nsh_base::registry(), nsh_longbridge::registry()]);

    let mut options = AppOptions::default();
    options.app_id = "dev.canopy.app".to_owned();
    options.title = "Canopy".to_owned();
    options.size = (1280, 820);
    options.appearance = controller.appearance();
    options.host = controller.shell_channel();

    register_plugin_surface(&mut options.components, Arc::clone(&controller));

    let bundle = controller.shell_bundle()?;

    run_app(AppSource::Bundle(bundle), options);

    Ok(())
}
