use canopy_protocol::api::{
    ClientBootstrapResponse, ConsentDecision, ConsentDecisionResponse, ConsentDetailsResponse,
    ErrorResponse, LoginResponse,
};
use gloo_net::http::{Request, Response};
use serde::de::DeserializeOwned;

#[derive(Debug, thiserror::Error)]
pub(crate) enum ApiError {
    #[error("Authentication is required")]
    Unauthorized,
    #[error("Tenant setup is incomplete")]
    TenantMissingSetup,
    #[error("{0}")]
    Request(String),
    #[error(transparent)]
    Transport(#[from] gloo_net::Error),
}

async fn decode<T: DeserializeOwned>(response: Response) -> Result<T, ApiError> {
    if response.status() == 401 {
        return Err(ApiError::Unauthorized);
    }

    if !response.ok() {
        let message = response
            .json::<ErrorResponse>()
            .await
            .ok()
            .map(|error| error.message)
            .filter(|message| !message.is_empty())
            .unwrap_or_else(|| format!("Request failed (HTTP {})", response.status()));

        return Err(ApiError::Request(message));
    }

    Ok(response.json().await?)
}

pub(crate) async fn client_bootstrap() -> Result<ClientBootstrapResponse, ApiError> {
    let response = Request::get("/api/client/bootstrap").send().await?;

    if response.status() == 409 {
        return Err(ApiError::TenantMissingSetup);
    }

    decode(response).await
}

pub(crate) async fn login_tenant(
    tenant_slug: String,
    return_path: Option<String>,
) -> Result<LoginResponse, ApiError> {
    let mut request = Request::post("/api/auth/login").query([("tenant_slug", tenant_slug)]);

    if let Some(path) = return_path {
        request = request.query([("return_path", path)]);
    }

    decode(request.send().await?).await
}

pub(crate) async fn get_oauth_consent(txn: String) -> Result<ConsentDetailsResponse, ApiError> {
    let response = Request::get("/api/oauth/consent")
        .query([("txn", txn)])
        .send()
        .await?;

    decode(response).await
}

pub(crate) async fn submit_oauth_consent(
    txn: String,
    approved: bool,
) -> Result<ConsentDecisionResponse, ApiError> {
    let response = Request::post("/api/oauth/consent/decision")
        .json(&ConsentDecision { txn, approved })?
        .send()
        .await?;

    decode(response).await
}
