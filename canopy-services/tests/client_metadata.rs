use std::sync::Arc;

use canopy_services::{
    authn::oauth::{
        ClientMetadataResolver, ClientMetadataResolverError, HttpClientMetadataResolver,
    },
    utils::http::{CanopyHttpClient, HttpConfig},
};
use oauth_as::{CimdPolicy, ClientIdUrl};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use tokio_rustls::TlsAcceptor;

struct TestHttpsServer {
    origin: String,
    cert_der: Vec<u8>,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for TestHttpsServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn spawn_https_server(
    handler: impl Fn(&str) -> String + Send + Sync + 'static,
) -> TestHttpsServer {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    let mut ca_params = rcgen::CertificateParams::new(Vec::new()).unwrap();
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    ca_params.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::CrlSign,
    ];

    let ca_key = rcgen::KeyPair::generate().unwrap();
    let ca_cert = ca_params.self_signed(&ca_key).unwrap();
    let ca_issuer = rcgen::Issuer::new(ca_params, ca_key);

    let mut leaf_params = rcgen::CertificateParams::new(vec!["127.0.0.1".into()]).unwrap();
    leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];

    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let leaf_cert = leaf_params.signed_by(&leaf_key, &ca_issuer).unwrap();

    let cert_der = ca_cert.der().to_vec();

    let tls_config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![
            CertificateDer::from(leaf_cert.der().to_vec()),
            CertificateDer::from(cert_der.clone()),
        ],
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_key.serialize_der())),
    )
    .unwrap();

    let acceptor = TlsAcceptor::from(Arc::new(tls_config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handler = Arc::new(handler);

    let handle = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            let handler = handler.clone();

            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(stream).await else {
                    return;
                };

                let mut buf = [0u8; 4096];

                let Ok(n) = tls.read(&mut buf).await else {
                    return;
                };

                let request = String::from_utf8_lossy(&buf[..n]);

                let path = request
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");

                let response = handler(path);

                let _ = tls.write_all(response.as_bytes()).await;
                let _ = tls.shutdown().await;
            });
        }
    });

    TestHttpsServer {
        origin: format!("https://127.0.0.1:{}", addr.port()),
        cert_der,
        handle,
    }
}

fn loopback_url(raw: &str) -> ClientIdUrl {
    let mut policy = CimdPolicy::new();
    policy.allow_loopback = true;

    ClientIdUrl::parse(raw, &policy).unwrap()
}

fn test_http_client(allow_loopback: bool, cert_der: &[u8]) -> CanopyHttpClient {
    let config = HttpConfig::builder()
        .allow_insecure_loopback(allow_loopback)
        .root_certificate_der(cert_der.to_vec())
        .build();

    CanopyHttpClient::new(config).unwrap()
}

fn http_response(status: &str, content_type: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[tokio::test]
async fn fetches_json_document_bytes_over_https() {
    let expected_body = r#"{"client_id":"https://example.test/client.json"}"#;

    let server = spawn_https_server(move |_| {
        http_response("200 OK", "application/json; charset=utf-8", expected_body)
    })
    .await;

    let resolver = HttpClientMetadataResolver::new(test_http_client(true, &server.cert_der));
    let url = loopback_url(&format!("{}/oauth/client.json", server.origin));
    let bytes = resolver.fetch(&url, 5120).await.unwrap();

    assert_eq!(bytes, expected_body.as_bytes());
}

#[tokio::test]
async fn does_not_follow_redirects_and_rejects_bad_content_type_and_oversized_body() {
    let server = spawn_https_server(move |path| match path {
        "/redirect" => {
            "HTTP/1.1 302 Found\r\nLocation: /valid\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_owned()
        }
        "/text" => http_response("200 OK", "text/plain", "{}"),
        "/oversized" => {
            let body = "x".repeat(6000);

            // Omit Content-Length to exercise the streaming chunk size guard.
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{body}"
            )
        }
        _ => http_response("404 Not Found", "text/plain", "not found"),
    })
    .await;

    let resolver = HttpClientMetadataResolver::new(test_http_client(true, &server.cert_der));

    assert!(matches!(
        resolver
            .fetch(&loopback_url(&format!("{}/redirect", server.origin)), 5120)
            .await,
        Err(ClientMetadataResolverError::FetchFailed)
    ));

    assert!(matches!(
        resolver
            .fetch(&loopback_url(&format!("{}/text", server.origin)), 5120)
            .await,
        Err(ClientMetadataResolverError::InvalidResponse)
    ));

    assert!(matches!(
        resolver
            .fetch(&loopback_url(&format!("{}/oversized", server.origin)), 5120)
            .await,
        Err(ClientMetadataResolverError::InvalidResponse)
    ));
}
