use std::{
    cell::RefCell,
    sync::{Arc, Mutex},
};

use anyhow::{Context, anyhow};
use async_trait::async_trait;
use block2::RcBlock;
use canopy_client::{OAuthAuthorizationRequest, OAuthBrowser, OAuthError};
use dispatch2::DispatchQueue;
use objc2::{
    AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::ProtocolObject,
};
use objc2_authentication_services::{
    ASWebAuthenticationPresentationContextProviding, ASWebAuthenticationSession,
};
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSError, NSObject, NSObjectProtocol, NSString, NSURL};
use objc2_ui_kit::{UIApplication, UIWindow, UIWindowScene};
use tokio::sync::oneshot;

const DEFAULT_CALLBACK_SCHEME: &str = "canopy";

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CanopyAuthPresentationContextProvider"]
    struct AuthPresentationContextProvider;

    unsafe impl NSObjectProtocol for AuthPresentationContextProvider {}

    impl AuthPresentationContextProvider {
        #[unsafe(method_id(presentationAnchorForWebAuthenticationSession:))]
        fn presentation_anchor(
            &self,
            _session: &ASWebAuthenticationSession,
        ) -> Retained<UIWindow> {
            let mtm = MainThreadMarker::new().expect("presentation anchor requested on main thread");
            key_window(mtm)
        }
    }
);

// SAFETY: `AuthPresentationContextProvider` implements
// `-[presentationAnchorForWebAuthenticationSession:]` above; `objc2-authentication-services`
// omits the trait method on iOS so we implement the marker trait outside `define_class!`.
unsafe impl ASWebAuthenticationPresentationContextProviding for AuthPresentationContextProvider {}

impl AuthPresentationContextProvider {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![mtm.alloc::<Self>(), init] }
    }
}

fn key_window(mtm: MainThreadMarker) -> Retained<UIWindow> {
    let app = UIApplication::sharedApplication(mtm);

    for scene in app.connectedScenes() {
        if let Ok(window_scene) = scene.downcast::<UIWindowScene>() {
            let windows = window_scene.windows();

            if let Some(key) = windows.iter().find(|window| window.isKeyWindow()) {
                return key;
            }

            if let Some(first) = windows.firstObject() {
                return first;
            }
        }
    }

    UIWindow::initWithFrame(UIWindow::alloc(mtm), CGRect::ZERO)
}

struct ActiveAuthSession {
    _session: Retained<ASWebAuthenticationSession>,
    _provider: Retained<AuthPresentationContextProvider>,
}

thread_local! {
    static ACTIVE_SESSION: RefCell<Option<ActiveAuthSession>> = const { RefCell::new(None) };
}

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

fn start_auth_session_on_main(
    auth_url: String,
    callback_scheme: String,
    tx: oneshot::Sender<anyhow::Result<String>>,
) {
    let mtm =
        MainThreadMarker::new().expect("ASWebAuthenticationSession must start on main thread");

    let ns_url = match NSURL::URLWithString(&NSString::from_str(&auth_url)) {
        Some(url) => url,
        None => {
            let _ = tx.send(Err(anyhow!("construct authorization NSURL")));
            return;
        }
    };

    let ns_scheme = NSString::from_str(&callback_scheme);
    let sender = Arc::new(Mutex::new(Some(tx)));
    let handler_sender = Arc::clone(&sender);

    let handler = RcBlock::new(move |url: *mut NSURL, err: *mut NSError| {
        ACTIVE_SESSION.with(|slot| {
            slot.borrow_mut().take();
        });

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

        if let Ok(mut slot) = handler_sender.lock()
            && let Some(tx) = slot.take()
        {
            let _ = tx.send(result);
        }
    });

    #[allow(deprecated)]
    let session = unsafe {
        ASWebAuthenticationSession::initWithURL_callbackURLScheme_completionHandler(
            ASWebAuthenticationSession::alloc(),
            &ns_url,
            Some(&ns_scheme),
            RcBlock::as_ptr(&handler),
        )
    };

    let provider = AuthPresentationContextProvider::new(mtm);
    let provider_ref: &ProtocolObject<dyn ASWebAuthenticationPresentationContextProviding> =
        ProtocolObject::from_ref(&*provider);

    unsafe {
        session.setPresentationContextProvider(Some(provider_ref));
    }

    let started = unsafe { session.start() };

    if started {
        ACTIVE_SESSION.with(|slot| {
            *slot.borrow_mut() = Some(ActiveAuthSession {
                _session: session,
                _provider: provider,
            });
        });
    } else if let Ok(mut slot) = sender.lock()
        && let Some(tx) = slot.take()
    {
        let _ = tx.send(Err(anyhow!("failed to start ASWebAuthenticationSession")));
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

        let (tx, rx) = oneshot::channel::<anyhow::Result<String>>();
        let auth_url = request.url.as_str().to_owned();
        let callback_scheme = self.callback_scheme.clone();

        DispatchQueue::main().exec_async(move || {
            start_auth_session_on_main(auth_url, callback_scheme, tx);
        });

        let callback_raw = rx.await.context("authorization callback dropped")??;

        Ok(url::Url::parse(&callback_raw).context("parse callback URL")?)
    }
}
