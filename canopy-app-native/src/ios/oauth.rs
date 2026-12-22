use std::sync::{Arc, Mutex};

use anyhow::{Context, anyhow};
use async_trait::async_trait;
use block2::RcBlock;
use canopy_client::{OAuthAuthorizationRequest, OAuthBrowser, OAuthError};
use objc2::AnyThread;
use objc2_authentication_services::ASWebAuthenticationSession;
use objc2_foundation::{NSError, NSString, NSURL};
use tokio::sync::oneshot;

const DEFAULT_CALLBACK_SCHEME: &str = "canopy";

/// iOS [`OAuthBrowser`] backed by `ASWebAuthenticationSession`.
pub(super) struct IosOAuthBrowser {
    callback_scheme: String,
}

impl Default for IosOAuthBrowser {
    fn default() -> Self {
        Self {
            callback_scheme: DEFAULT_CALLBACK_SCHEME.to_owned(),
        }
    }
}

#[async_trait]
impl OAuthBrowser for IosOAuthBrowser {
    async fn authorize(
        &self,
        build_request: Box<
            dyn FnOnce(String) -> Result<OAuthAuthorizationRequest, OAuthError> + Send,
        >,
    ) -> Result<url::Url, OAuthError> {
        let redirect_uri = format!("{}://callback", self.callback_scheme);
        let request = build_request(redirect_uri)?;

        let ns_url = NSURL::URLWithString(&NSString::from_str(request.url.as_str()))
            .context("construct authorization NSURL")?;

        let ns_scheme = NSString::from_str(&self.callback_scheme);

        let (tx, rx) = oneshot::channel::<anyhow::Result<String>>();
        let sender = Arc::new(Mutex::new(Some(tx)));

        let handler = RcBlock::new(move |url: *mut NSURL, err: *mut NSError| {
            let result = if !err.is_null() {
                // SAFETY: `ASWebAuthenticationSession` passes a valid `NSError` when non-null.
                let message = unsafe { &*err }.localizedDescription().to_string();
                Err(anyhow::anyhow!(message))
            } else if !url.is_null() {
                // SAFETY: `ASWebAuthenticationSession` passes a valid `NSURL` when non-null.
                unsafe { &*url }
                    .absoluteString()
                    .map(|value| value.to_string())
                    .context("missing callback URL string")
            } else {
                Err(anyhow::anyhow!("authorization cancelled"))
            };

            if let Ok(mut slot) = sender.lock()
                && let Some(tx) = slot.take()
            {
                let _ = tx.send(result);
            }
        });

        let session = unsafe {
            ASWebAuthenticationSession::initWithURL_callbackURLScheme_completionHandler(
                ASWebAuthenticationSession::alloc(),
                &ns_url,
                Some(&ns_scheme),
                &handler,
            )
        };

        let started = unsafe { session.start() };

        if !started {
            return Err(OAuthError::Protocol(anyhow!(
                "failed to start ASWebAuthenticationSession"
            )));
        }

        let callback_raw = rx.await.context("authorization callback dropped")??;

        Ok(url::Url::parse(&callback_raw).context("parse callback URL")?)
    }
}
