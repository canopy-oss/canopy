use crate::routes::auth::http::AuthHttpError;
use axum::{
    extract::{FromRef, FromRequestParts},
    http::{HeaderValue, StatusCode, request::Parts},
};
use axum_extra::{
    TypedHeader,
    headers::{Header, Origin},
};
use dioxus::prelude::HttpError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestOrigins {
    public_origin: Option<Origin>,
}

impl RequestOrigins {
    pub fn new(public_origin: Option<String>) -> Self {
        let public_origin = public_origin.and_then(|origin| parse_origin(&origin));

        Self { public_origin }
    }

    pub fn is_configured(&self) -> bool {
        self.public_origin.is_some()
    }

    pub fn allows(&self, origin: Option<&Origin>) -> bool {
        match (origin, &self.public_origin) {
            (None, _) => true,
            (Some(origin), Some(public_origin)) => origin == public_origin,
            (Some(_), None) => false,
        }
    }
}

/// A request whose `Origin` is permitted.
pub(crate) struct VerifiedOrigin;

impl<S> FromRequestParts<S> for VerifiedOrigin
where
    S: Send + Sync,
    RequestOrigins: FromRef<S>,
{
    type Rejection = AuthHttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let origins = RequestOrigins::from_ref(state);

        let origin = Option::<TypedHeader<Origin>>::from_request_parts(parts, state)
            .await
            .map_err(|_| forbidden())?
            .map(|TypedHeader(origin)| origin);

        if !origins.allows(origin.as_ref()) {
            return Err(forbidden());
        }

        Ok(Self)
    }
}

fn parse_origin(origin: &str) -> Option<Origin> {
    let value = HeaderValue::from_str(origin).ok()?;

    Origin::decode(&mut std::iter::once(&value)).ok()
}

fn forbidden() -> AuthHttpError {
    HttpError::new(StatusCode::FORBIDDEN, "Origin is not allowed").into()
}

#[cfg(test)]
mod tests {
    use axum::http::{Request, header};

    use super::*;

    const ORIGIN: &str = "https://canopy.example";

    async fn origin_verdict(
        origin_headers: &[HeaderValue],
        configured: Option<&str>,
    ) -> Result<(), AuthHttpError> {
        let (mut parts, _) = Request::new(()).into_parts();

        for value in origin_headers {
            parts.headers.append(header::ORIGIN, value.clone());
        }

        let origins = RequestOrigins::new(configured.map(str::to_owned));

        VerifiedOrigin::from_request_parts(&mut parts, &origins)
            .await
            .map(|_| ())
    }

    #[test]
    fn an_origin_is_matched_exactly_against_the_allowlist() {
        let origins = RequestOrigins::new(Some(ORIGIN.into()));

        assert!(origins.allows(parse_origin(ORIGIN).as_ref()));
        assert!(origins.allows(parse_origin("HTTPS://CANOPY.EXAMPLE").as_ref()));

        assert!(!origins.allows(parse_origin("https://evil.example").as_ref()));
        assert!(!origins.allows(parse_origin("https://notcanopy.example").as_ref()));
        assert!(!origins.allows(parse_origin("https://canopy.example:8443").as_ref()));
        assert!(!origins.allows(Some(&Origin::NULL)));
    }

    #[tokio::test]
    async fn a_matching_origin_is_accepted() {
        let header = HeaderValue::from_static(ORIGIN);

        origin_verdict(&[header], Some(ORIGIN)).await.unwrap();
    }

    #[tokio::test]
    async fn a_cross_site_origin_is_refused() {
        let header = HeaderValue::from_static("https://evil.example");

        let error = HttpError::from(
            origin_verdict(&[header], Some(ORIGIN))
                .await
                .expect_err("cross-site origin must be refused"),
        );

        assert_eq!(error.status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn malformed_and_opaque_origins_are_refused() {
        let cases = [
            HeaderValue::from_static("null"),
            HeaderValue::from_static("not-an-origin"),
            HeaderValue::from_static("https://canopy.example/extra"),
            HeaderValue::from_bytes(b"https://canopy.\xff.example").unwrap(),
        ];

        for header in cases {
            let error = HttpError::from(
                origin_verdict(&[header], Some(ORIGIN))
                    .await
                    .expect_err("malformed origin must be refused"),
            );

            assert_eq!(error.status, StatusCode::FORBIDDEN);
        }
    }

    #[tokio::test]
    async fn duplicate_origin_headers_are_refused() {
        let headers = [
            HeaderValue::from_static(ORIGIN),
            HeaderValue::from_static("https://evil.example"),
        ];

        let error = HttpError::from(
            origin_verdict(&headers, Some(ORIGIN))
                .await
                .expect_err("duplicate origin headers must be refused"),
        );

        assert_eq!(error.status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn a_request_presenting_no_origin_is_taken_for_a_non_browser() {
        origin_verdict(&[], Some(ORIGIN)).await.unwrap();
        origin_verdict(&[], None).await.unwrap();
    }

    #[tokio::test]
    async fn an_unconfigured_allowlist_refuses_a_browser_origin() {
        let header = HeaderValue::from_static(ORIGIN);

        let error = HttpError::from(
            origin_verdict(&[header], None)
                .await
                .expect_err("unverifiable browser origin must be refused"),
        );

        assert_eq!(error.status, StatusCode::FORBIDDEN);
    }
}
