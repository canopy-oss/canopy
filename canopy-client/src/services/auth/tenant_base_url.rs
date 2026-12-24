use url::Url;

use super::ServerOrigin;

/// Error returned when a tenant slug fails validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid tenant slug")]
pub struct InvalidTenantSlug;

/// Validated path-scoped tenant base URL (`{origin}/t/{tenant_slug}`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TenantBaseUrl {
    origin: ServerOrigin,
    slug: String,
    base_url: String,
}

impl TenantBaseUrl {
    /// Builds a [`TenantBaseUrl`] from a validated [`ServerOrigin`] and tenant slug.
    pub fn new(origin: ServerOrigin, tenant_slug: &str) -> Result<Self, InvalidTenantSlug> {
        let slug = tenant_slug.to_ascii_lowercase();

        if slug.is_empty()
            || slug.len() > 63
            || slug.starts_with('-')
            || slug.ends_with('-')
            || !slug
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return Err(InvalidTenantSlug);
        }

        let base_url = format!("{}/t/{slug}", origin.as_str());

        Ok(Self {
            origin,
            slug,
            base_url,
        })
    }

    /// Returns the underlying [`ServerOrigin`].
    pub fn origin(&self) -> &ServerOrigin {
        &self.origin
    }

    /// Returns the normalized tenant slug.
    pub fn slug(&self) -> &str {
        &self.slug
    }

    /// Returns the path-scoped HTTP base URL without a trailing slash (`{origin}/t/{slug}`).
    pub fn as_str(&self) -> &str {
        &self.base_url
    }

    /// Returns the tenant-scoped event WebSocket URL (`ws(s)://{host}/t/{slug}/api/events`).
    pub fn events_websocket_url(&self) -> Url {
        let mut url = self.origin.events_websocket_url();
        url.set_path(&format!("/t/{}/api/events", self.slug));

        url
    }

    /// Returns the tenant-scoped LiveObject binary WebSocket URL (`ws(s)://{host}/t/{slug}/api/live/{id}/ws`).
    pub fn live_websocket_url(&self, object_id: canopy_protocol::LiveObjectId) -> Url {
        let mut url = self.origin.live_websocket_url(object_id);
        url.set_path(&format!("/t/{}/api/live/{object_id}/ws", self.slug));

        url
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_normalized_tenant_base_and_websocket_urls() {
        let https_origin: ServerOrigin = "https://canopy.example.com".parse().unwrap();
        let tenant = TenantBaseUrl::new(https_origin.clone(), "Acme-1").unwrap();

        assert_eq!(tenant.origin(), &https_origin);
        assert_eq!(tenant.slug(), "acme-1");
        assert_eq!(tenant.as_str(), "https://canopy.example.com/t/acme-1");

        assert_eq!(
            tenant.events_websocket_url().as_str(),
            "wss://canopy.example.com/t/acme-1/api/events",
        );

        let obj_id = canopy_protocol::LiveObjectId::from(uuid::Uuid::nil());

        assert_eq!(
            tenant.live_websocket_url(obj_id).as_str(),
            "wss://canopy.example.com/t/acme-1/api/live/00000000-0000-0000-0000-000000000000/ws",
        );

        let local_origin: ServerOrigin = "http://localhost:3000".parse().unwrap();
        let local_tenant = TenantBaseUrl::new(local_origin, "dev").unwrap();

        assert_eq!(local_tenant.as_str(), "http://localhost:3000/t/dev");

        assert_eq!(
            local_tenant.events_websocket_url().as_str(),
            "ws://localhost:3000/t/dev/api/events",
        );
    }

    #[test]
    fn rejects_invalid_or_path_traversal_tenant_slugs() {
        let origin: ServerOrigin = "https://canopy.example.com".parse().unwrap();
        let too_long = "a".repeat(64);

        for bad in [
            "",
            "-leading",
            "trailing-",
            "../admin",
            "acme/other",
            "acme?x=1",
            "acme#frag",
            "bad_slug",
            too_long.as_str(),
        ] {
            assert_eq!(
                TenantBaseUrl::new(origin.clone(), bad),
                Err(InvalidTenantSlug)
            );
        }
    }
}
