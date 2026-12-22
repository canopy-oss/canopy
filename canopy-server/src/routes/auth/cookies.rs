use axum::http::Uri;

/// Cookie names and transport policy selected from trusted server configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum AuthCookies {
    #[default]
    Secure,
    InsecureLoopback,
}

impl AuthCookies {
    pub(crate) fn for_origin(origin: Option<&str>, allow_insecure_loopback: bool) -> Self {
        if allow_insecure_loopback
            && origin
                .and_then(|origin| origin.parse::<Uri>().ok())
                .is_some_and(|origin| {
                    origin.scheme_str() == Some("http")
                        && matches!(origin.host(), Some("localhost" | "127.0.0.1" | "[::1]"))
                })
        {
            return Self::InsecureLoopback;
        }

        Self::Secure
    }

    pub(crate) fn secure(self) -> bool {
        self == Self::Secure
    }

    pub(crate) fn session_name(self) -> &'static str {
        match self {
            Self::Secure => "__Host-canopy_session",
            Self::InsecureLoopback => "canopy_dev_session",
        }
    }

    pub(crate) fn tenant_session_name(self) -> &'static str {
        match self {
            Self::Secure => "__Secure-canopy_session",
            Self::InsecureLoopback => "canopy_dev_session",
        }
    }

    pub(crate) fn tenant_session_path(tenant_slug: &str) -> String {
        format!("/t/{tenant_slug}/")
    }

    pub(crate) fn login_name(self, state: &str) -> String {
        match self {
            Self::Secure => format!("__Host-canopy_login_{state}"),
            Self::InsecureLoopback => format!("canopy_dev_login_{state}"),
        }
    }

    pub(crate) fn oauth_name(self, txn: &str) -> String {
        match self {
            Self::Secure => format!("__Host-canopy_oauth_{txn}"),
            Self::InsecureLoopback => format!("canopy_dev_oauth_{txn}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insecure_cookies_require_explicit_http_loopback_configuration() {
        for origin in [
            "http://localhost:3000",
            "http://127.0.0.1:3000",
            "http://[::1]:3000",
        ] {
            assert_eq!(
                AuthCookies::for_origin(Some(origin), true),
                AuthCookies::InsecureLoopback
            );

            assert_eq!(
                AuthCookies::for_origin(Some(origin), false),
                AuthCookies::Secure
            );
        }

        for origin in [
            None,
            Some("https://localhost:3000"),
            Some("http://canopy.example"),
            Some("http://localhost.attacker.example"),
            Some("invalid"),
        ] {
            assert_eq!(AuthCookies::for_origin(origin, true), AuthCookies::Secure);
        }
    }
}
