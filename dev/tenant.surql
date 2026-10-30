-- Development-only tenant. The callback's UUID stays internal; the UI uses "acme".
UPSERT type::record("tenant", u"00000000-0000-0000-0000-000000000001") CONTENT {
    slug: "acme",
    auth: {
        Oidc: {
            issuer_url: "http://localhost:8080/realms/canopy-dev",
            client_id: "canopy-web",
            client_secret: "canopy-dev-client-secret",
            redirect_uri: "http://localhost:3000/api/auth/callback",
            max_age_seconds: NONE
        }
    }
};
