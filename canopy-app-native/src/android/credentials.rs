use anyhow::Context;
use canopy_client::{
    CredentialStore, CredentialStoreError, Credentials, ProfileName, ServerOrigin,
};
use jni::{
    JavaVM,
    objects::{JObject, JValue},
};

const PREFS_NAME: &str = "canopy_credentials";

fn storage_key(profile: &ProfileName, origin: &ServerOrigin) -> String {
    format!("{profile}@{}", origin.as_str())
}

/// Android app-private `SharedPreferences` [`CredentialStore`] accessed over JNI.
pub(super) struct AndroidCredentialStore {
    prefs_name: String,
}

impl Default for AndroidCredentialStore {
    fn default() -> Self {
        Self {
            prefs_name: PREFS_NAME.to_owned(),
        }
    }
}

impl AndroidCredentialStore {
    fn with_prefs<T>(
        &self,
        f: impl FnOnce(&mut jni::JNIEnv<'_>, JObject<'_>) -> anyhow::Result<T>,
    ) -> Result<T, CredentialStoreError> {
        let ctx = ndk_context::android_context();

        // SAFETY: `ndk_context` holds valid process-wide JVM and Android Context pointers.
        let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) }.context("attach Android JavaVM")?;

        let mut env = vm.attach_current_thread().context("attach JNI thread")?;

        // SAFETY: `ctx.context()` is a global reference to the Android `Context`.
        let context = unsafe { JObject::from_raw(ctx.context().cast()) };

        let name = env
            .new_string(&self.prefs_name)
            .context("allocate SharedPreferences name")?;

        let prefs = env
            .call_method(
                &context,
                "getSharedPreferences",
                "(Ljava/lang/String;I)Landroid/content/SharedPreferences;",
                &[JValue::Object(&name), JValue::Int(0)],
            )
            .context("open Android SharedPreferences")?
            .l()
            .context("SharedPreferences object")?;

        let result = f(&mut env, prefs)?;

        std::mem::forget(context);

        Ok(result)
    }
}

impl CredentialStore for AndroidCredentialStore {
    fn load(
        &self,
        account: &ProfileName,
        origin: &ServerOrigin,
    ) -> Result<Credentials, CredentialStoreError> {
        let key = storage_key(account, origin);

        let raw: Option<String> = self.with_prefs(|env, prefs| {
            let jkey = env.new_string(&key)?;
            let null = JObject::null();

            let value = env
                .call_method(
                    prefs,
                    "getString",
                    "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                    &[JValue::Object(&jkey), JValue::Object(&null)],
                )?
                .l()?;

            if value.is_null() {
                return Ok(None);
            }

            let text: String = env.get_string((&value).into())?.into();

            Ok(Some(text))
        })?;

        let secret = raw.ok_or(CredentialStoreError::Missing)?;

        Ok(serde_json::from_str(&secret).context("invalid saved credentials")?)
    }

    fn save(
        &self,
        account: &ProfileName,
        origin: &ServerOrigin,
        credentials: &Credentials,
    ) -> Result<(), CredentialStoreError> {
        let key = storage_key(account, origin);
        let secret = serde_json::to_string(credentials).context("serialize credentials")?;

        self.with_prefs(|env, prefs| {
            let editor = env
                .call_method(
                    prefs,
                    "edit",
                    "()Landroid/content/SharedPreferences$Editor;",
                    &[],
                )?
                .l()?;

            let jkey = env.new_string(&key)?;
            let jval = env.new_string(&secret)?;

            env.call_method(
                &editor,
                "putString",
                "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/SharedPreferences$Editor;",
                &[JValue::Object(&jkey), JValue::Object(&jval)],
            )?;

            env.call_method(&editor, "apply", "()V", &[])?;

            Ok(())
        })
    }

    fn clear(
        &self,
        account: &ProfileName,
        origin: &ServerOrigin,
    ) -> Result<(), CredentialStoreError> {
        let key = storage_key(account, origin);

        self.with_prefs(|env, prefs| {
            let editor = env
                .call_method(
                    prefs,
                    "edit",
                    "()Landroid/content/SharedPreferences$Editor;",
                    &[],
                )?
                .l()?;

            let jkey = env.new_string(&key)?;

            env.call_method(
                &editor,
                "remove",
                "(Ljava/lang/String;)Landroid/content/SharedPreferences$Editor;",
                &[JValue::Object(&jkey)],
            )?;

            env.call_method(&editor, "apply", "()V", &[])?;

            Ok(())
        })
    }
}
