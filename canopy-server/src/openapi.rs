use utoipa::{
    PartialSchema, ToSchema,
    openapi::{
        Info, OpenApi,
        security::{ApiKey, ApiKeyValue, Http, HttpAuthScheme, SecurityScheme},
    },
};

use crate::routes::{self, auth::cookies::AuthCookies, rpc::IdempotencyKey};

/// OpenAPI contract for the Canopy application API.
pub fn document() -> OpenApi {
    let mut api = routes::api().into_openapi();

    api.info = Info::new("Canopy API", env!("CARGO_PKG_VERSION"));

    let components = api.components.get_or_insert_default();

    components.schemas.insert(
        IdempotencyKey::name().into_owned(),
        IdempotencyKey::schema(),
    );

    components.add_security_scheme(
        "session",
        SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::new(
            AuthCookies::Secure.session_name(),
        ))),
    );

    components.add_security_scheme(
        "bearer",
        SecurityScheme::Http(Http::new(HttpAuthScheme::Bearer)),
    );

    api
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::document;

    #[test]
    fn committed_contract_matches_the_router() {
        let generated = serde_json::to_string_pretty(&document()).unwrap();

        assert!(
            include_str!("../../openapi.json") == format!("{generated}\n"),
            "OpenAPI contract changed. Run `just openapi-generate` and review openapi.json."
        );
    }

    #[test]
    fn operations_have_unique_client_method_names() {
        let document = serde_json::to_value(document()).unwrap();
        let mut names = HashSet::new();

        for (path, methods) in document["paths"].as_object().unwrap() {
            for (method, operation) in methods.as_object().unwrap() {
                let name = operation["operationId"].as_str().unwrap();

                assert!(!name.is_empty(), "Missing operation ID for {method} {path}");
                assert!(names.insert(name), "Duplicate operation ID {name}");
            }
        }
    }
}
