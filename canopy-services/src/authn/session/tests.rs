use jsonwebtoken::{DecodingKey, Validation, decode, decode_header};
use serde_json::{Value, json};

use super::*;

#[test]
fn sessions_are_signed_and_use_the_requested_claim_names_and_app_identity() {
    let issuer = crate::authn::test_support::session_tokens();
    let tenant = Uuid::from_u128(1).into();
    let user = Uuid::from_u128(2).into();
    let authentication_time = Utc::now() - chrono::Duration::hours(2);
    let (token, expires_at) = issuer
        .issue(
            tenant,
            user,
            "https://idp.example".into(),
            authentication_time,
        )
        .unwrap();
    let key = DecodingKey::from_ed_pem(include_bytes!("../testdata/session_public.pem")).unwrap();
    let mut validation = Validation::new(Algorithm::EdDSA);
    validation.set_issuer(&["https://canopy.example.com"]);
    validation.set_audience(&["canopy-web"]);
    validation.set_required_spec_claims(&["iss", "sub", "aud", "iat", "exp", "jti"]);
    let decoded = decode::<SessionClaims>(&token, &key, &validation).unwrap();
    let claims = decoded.claims;

    assert_eq!(decoded.header.typ.as_deref(), Some("canopy-session+jwt"));
    assert_eq!(decoded.header.kid.as_deref(), Some("session-test"));
    assert_eq!(decoded.header.alg, Algorithm::EdDSA);
    assert_eq!(claims.subject, format!("user:{user}"));
    assert_eq!(claims.tenant_id, tenant);
    assert_eq!(claims.authentication_time, authentication_time.timestamp());
    assert_eq!(claims.identity_provider_issuer, "https://idp.example");
    assert_eq!(claims.expires_at, expires_at.timestamp());
    assert_eq!(claims.expires_at - claims.issued_at, 3600);
    assert_eq!(claims.token_id.get_version_num(), 4);

    let json = serde_json::to_value(&claims).unwrap();

    assert_eq!(json.as_object().unwrap().len(), 9);
    for name in [
        "iss",
        "sub",
        "aud",
        "iat",
        "exp",
        "jti",
        "tenant_id",
        "identity_provider_issuer",
        "auth_time",
    ] {
        assert!(json.get(name).is_some(), "{name}");
    }
    assert_eq!(
        serde_json::from_value::<SessionClaims>(json).unwrap(),
        claims
    );

    let (other, _) = issuer
        .issue(
            tenant,
            user,
            "https://idp.example".into(),
            authentication_time,
        )
        .unwrap();
    assert_ne!(
        decode::<SessionClaims>(&other, &key, &validation)
            .unwrap()
            .claims
            .token_id,
        claims.token_id
    );
    validation.set_audience(&["different-audience"]);
    assert!(decode::<SessionClaims>(&token, &key, &validation).is_err());
    validation.set_audience(&["canopy-web"]);
    validation.set_issuer(&["different-issuer"]);
    assert!(decode::<SessionClaims>(&token, &key, &validation).is_err());
    assert_eq!(decode_header(&token).unwrap().alg, Algorithm::EdDSA);
}

#[test]
fn invalid_session_configuration_and_unusable_keys_are_rejected_at_startup() {
    for (field, value) in [
        ("issuer", json!("not a URL")),
        ("issuer", json!("http://external.example")),
        ("issuer", json!("https://user:pass@example.com")),
        ("issuer", json!("https://example.com#fragment")),
        ("audience", json!("")),
        ("key_id", json!("")),
        ("lifetime_seconds", json!(0)),
    ] {
        let mut config = json!({"issuer":"https://canopy.example.com","audience":"canopy-web","key_id":"test","lifetime_seconds":3600});
        config[field] = value;
        let config = serde_json::from_value(config).unwrap();

        assert!(
            matches!(
                SessionTokenIssuer::new(
                    config,
                    include_bytes!("../testdata/session_private.pem"),
                    include_bytes!("../testdata/session_public.pem")
                ),
                Err(AuthenticationServiceError::InvalidSessionConfiguration)
            ),
            "{field}"
        );
    }

    let config = SessionTokenConfig {
        issuer: "https://canopy.example.com".into(),
        audience: "canopy-web".into(),
        key_id: "test".into(),
        lifetime_seconds: 3600,
    };
    assert!(matches!(
        SessionTokenIssuer::new(
            config,
            b"invalid key",
            include_bytes!("../testdata/session_public.pem")
        ),
        Err(AuthenticationServiceError::InvalidSessionConfiguration)
    ));
}

#[test]
fn the_firewall_rejects_wrong_claims_headers_algorithms_and_signatures() {
    let issuer = crate::authn::test_support::session_tokens();
    let verifier = issuer.verifier();
    let (token, _) = issuer
        .issue(
            Uuid::from_u128(1).into(),
            Uuid::from_u128(2).into(),
            "https://idp.example".into(),
            Utc::now(),
        )
        .unwrap();
    let valid_claims = verifier.verify(&token).unwrap().claims;
    let header = decode_header(&token).unwrap();
    let key = EncodingKey::from_ed_pem(include_bytes!("../testdata/session_private.pem")).unwrap();

    for (field, value) in [
        ("iss", json!("https://attacker.example")),
        ("aud", json!("wrong-audience")),
        ("exp", json!(Utc::now().timestamp())),
        ("iat", json!(Utc::now().timestamp() + 300)),
        ("sub", json!("provider-subject")),
        ("tenant_id", json!("invalid-tenant")),
        ("auth_time", json!(Utc::now().timestamp() + 300)),
        ("jti", Value::Null),
    ] {
        let mut claims = serde_json::to_value(&valid_claims).unwrap();
        claims[field] = value;
        let token = encode(&header, &claims, &key).unwrap();

        assert!(
            matches!(
                verifier.verify(&token),
                Err(AuthenticationServiceError::InvalidSessionToken)
            ),
            "{field}"
        );
    }
    for (typ, kid) in [
        (Some("JWT"), Some("session-test")),
        (None, Some("session-test")),
        (Some("canopy-session+jwt"), Some("unknown-key")),
    ] {
        let mut header = header.clone();
        header.typ = typ.map(str::to_owned);
        header.kid = kid.map(str::to_owned);
        let token = encode(&header, &valid_claims, &key).unwrap();

        assert!(verifier.verify(&token).is_err());
    }
    let wrong_key =
        EncodingKey::from_ed_pem(include_bytes!("../testdata/provider_private.pem")).unwrap();
    assert!(
        verifier
            .verify(&encode(&header, &valid_claims, &wrong_key).unwrap())
            .is_err()
    );
    let mut header = header;
    header.alg = Algorithm::HS256;
    assert!(
        verifier
            .verify(
                &encode(
                    &header,
                    &valid_claims,
                    &EncodingKey::from_secret(b"wrong-algorithm")
                )
                .unwrap()
            )
            .is_err()
    );
}
