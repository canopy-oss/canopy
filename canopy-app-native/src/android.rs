mod credentials;
mod oauth;

use std::{path::Path, rc::Rc, sync::Arc};

use canopy_client::{
    CredentialStore, MOBILE_CLIENT_ID, OAuthClient, OAuthError, StandardOAuthClient,
};
use canopy_host_nsh::{HostController, PLUGIN_SURFACE_COMPONENT};
use jni::{
    JNIEnv,
    objects::{GlobalRef, JValue},
};
use nsh_platform_android::{ComponentContext, Components, NativeComponent, set_ui_sets};
pub use oauth::deliver_callback_uri;
use serde_json::Value;

struct PluginSurface {
    controller: Arc<HostController>,
    view: GlobalRef,
    active_surface_id: Option<String>,
}

impl PluginSurface {
    fn new(ctx: ComponentContext, controller: Arc<HostController>) -> Self {
        let view = ctx
            .with_env(|env| {
                let class = env.find_class("com/longbridge/nsh/NshView")?;
                let instance = env.new_object(
                    class,
                    "(Landroid/content/Context;)V",
                    &[JValue::Object(ctx.android_context().as_obj())],
                )?;

                env.new_global_ref(instance)
            })
            .expect("construct child NshView on Android");

        Self {
            controller,
            view,
            active_surface_id: None,
        }
    }

    fn mount(&mut self, env: &mut JNIEnv<'_>, surface_id: &str) {
        if self.active_surface_id.as_deref() == Some(surface_id) {
            return;
        }

        let Some(prepared) = self.controller.surface(surface_id) else {
            return;
        };

        let Some(source) = prepared.bundle.source_str() else {
            return;
        };

        if let Ok(js_source) = env.new_string(source) {
            let _ = env.call_method(
                self.view.as_obj(),
                "loadSource",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&js_source)],
            );

            self.active_surface_id = Some(surface_id.to_owned());
        }
    }

    fn unmount(&mut self, env: &mut JNIEnv<'_>) {
        if self.active_surface_id.take().is_some() {
            let _ = env.call_method(self.view.as_obj(), "stop", "()V", &[]);
        }
    }
}

impl NativeComponent for PluginSurface {
    fn view(&self) -> &GlobalRef {
        &self.view
    }

    fn set_prop(&mut self, env: &mut JNIEnv<'_>, name: &str, value: Option<&Value>) {
        if name != "surfaceId" {
            return;
        }

        match value.and_then(Value::as_str) {
            Some(surface_id) if !surface_id.is_empty() => self.mount(env, surface_id),
            _ => self.unmount(env),
        }
    }

    fn destroy(&mut self, env: &mut JNIEnv<'_>) {
        self.unmount(env);
    }
}

pub(crate) fn credential_store(_data_dir: &Path) -> Arc<dyn CredentialStore> {
    Arc::new(credentials::AndroidCredentialStore::default())
}

pub(crate) fn oauth_client() -> Result<Arc<dyn OAuthClient>, OAuthError> {
    Ok(Arc::new(StandardOAuthClient::new(
        MOBILE_CLIENT_ID,
        Arc::new(oauth::AndroidOAuthBrowser::default()),
    )?))
}

/// Registers Canopy's UI sets and `canopy.plugin-surface` component for Android hosts.
pub fn init(controller: Arc<HostController>, components: &Components) {
    set_ui_sets(vec![nsh_base::registry(), nsh_longbridge::registry()]);

    components.register(
        PLUGIN_SURFACE_COMPONENT,
        Rc::new(move |ctx: ComponentContext| {
            Box::new(PluginSurface::new(ctx, Arc::clone(&controller)))
        }),
    );
}
