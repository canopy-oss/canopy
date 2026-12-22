use std::sync::Mutex;

use anyhow::Context;
use async_trait::async_trait;
use canopy_client::{OAuthAuthorizationRequest, OAuthBrowser, OAuthError};
use jni::{
    JavaVM,
    objects::{JObject, JValue},
};
use tokio::sync::oneshot;

const DEFAULT_CALLBACK_SCHEME: &str = "canopy";

static PENDING_CALLBACK: Mutex<Option<oneshot::Sender<String>>> = Mutex::new(None);

/// Delivers an OAuth redirect URI received by the Android Activity `onNewIntent` handler.
pub fn deliver_callback_uri(uri: String) {
    if let Ok(mut slot) = PENDING_CALLBACK.lock()
        && let Some(tx) = slot.take()
    {
        let _ = tx.send(uri);
    }
}

/// Android [`OAuthBrowser`] launching `ACTION_VIEW` via JNI and awaiting [`deliver_callback_uri`].
pub(super) struct AndroidOAuthBrowser {
    callback_scheme: String,
}

impl Default for AndroidOAuthBrowser {
    fn default() -> Self {
        Self {
            callback_scheme: DEFAULT_CALLBACK_SCHEME.to_owned(),
        }
    }
}

impl AndroidOAuthBrowser {
    fn launch_browser(&self, url: &str) -> anyhow::Result<()> {
        let ctx = ndk_context::android_context();

        // SAFETY: `ndk_context` holds valid process-wide JVM and Android Context pointers.
        let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) }.context("attach Android JavaVM")?;

        let mut env = vm.attach_current_thread().context("attach JNI thread")?;

        // SAFETY: `ctx.context()` is a global reference to the Android `Context`.
        let context = unsafe { JObject::from_raw(ctx.context().cast()) };

        let uri_class = env.find_class("android/net/Uri")?;
        let jurl = env.new_string(url)?;

        let parsed_uri = env
            .call_static_method(
                uri_class,
                "parse",
                "(Ljava/lang/String;)Landroid/net/Uri;",
                &[JValue::Object(&jurl)],
            )?
            .l()?;

        let intent_class = env.find_class("android/content/Intent")?;
        let action_view = env.new_string("android.intent.action.VIEW")?;

        let intent = env.new_object(
            intent_class,
            "(Ljava/lang/String;Landroid/net/Uri;)V",
            &[JValue::Object(&action_view), JValue::Object(&parsed_uri)],
        )?;

        // FLAG_ACTIVITY_NEW_TASK (0x10000000) allows launching from application context.
        env.call_method(
            &intent,
            "addFlags",
            "(I)Landroid/content/Intent;",
            &[JValue::Int(0x1000_0000)],
        )?;

        env.call_method(
            &context,
            "startActivity",
            "(Landroid/content/Intent;)V",
            &[JValue::Object(&intent)],
        )?;

        std::mem::forget(context);

        Ok(())
    }
}

#[async_trait]
impl OAuthBrowser for AndroidOAuthBrowser {
    async fn authorize(
        &self,
        build_request: Box<
            dyn FnOnce(String) -> Result<OAuthAuthorizationRequest, OAuthError> + Send,
        >,
    ) -> Result<url::Url, OAuthError> {
        let redirect_uri = format!("{}://callback", self.callback_scheme);
        let request = build_request(redirect_uri)?;

        let (tx, rx) = oneshot::channel();

        {
            let mut slot = PENDING_CALLBACK
                .lock()
                .map_err(|_| anyhow::anyhow!("OAuth callback lock poisoned"))?;
            *slot = Some(tx);
        }

        self.launch_browser(request.url.as_str())?;

        let callback_raw = rx.await.context("authorization callback cancelled")?;

        Ok(url::Url::parse(&callback_raw).context("parse callback URL")?)
    }
}
