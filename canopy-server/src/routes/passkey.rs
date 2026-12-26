use std::sync::Arc;

use axum::{
    Extension, Json, Router,
    extract::Query,
    http::{HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use axum_extra::extract::cookie::CookieJar;
use canopy_services::authn::{
    CallbackOutcome, PasskeyService, PasskeyServiceError,
    oauth::OAuthConsentService,
    passkey::{PublicKeyCredential, RegisterPublicKeyCredential},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    ApiError,
    auth::{
        cookies::AuthCookies,
        http::{
            AuthCompletion, complete_oauth_login_outcome, registration_session_completion,
            web_session_completion,
        },
    },
    extractors::origin::{RequestOrigins, VerifiedOrigin},
};

#[derive(Deserialize)]
struct SetupPageQuery {
    token: Option<String>,
}

#[derive(Deserialize)]
struct LoginPageQuery {
    state: Option<String>,
}

#[derive(Deserialize)]
struct RegisterStartRequest {
    token: String,
}

#[derive(Serialize)]
struct RegisterStartResponse {
    challenge_id: String,
    options: serde_json::Value,
}

#[derive(Deserialize)]
struct RegisterFinishRequest {
    challenge_id: String,
    credential: RegisterPublicKeyCredential,
}

#[derive(Deserialize)]
struct LoginStartRequest {
    state: String,
}

#[derive(Deserialize)]
struct LoginFinishRequest {
    state: String,
    credential: PublicKeyCredential,
}

#[derive(Serialize)]
struct PasskeyCompleteResponse {
    redirect_url: String,
}

impl From<PasskeyServiceError> for ApiError {
    fn from(error: PasskeyServiceError) -> Self {
        match error {
            PasskeyServiceError::TenantNotFound => {
                Self::new(StatusCode::NOT_FOUND, "Tenant not found")
            }
            PasskeyServiceError::UnsupportedAuthMode => Self::new(
                StatusCode::BAD_REQUEST,
                "Tenant does not use passkey authentication",
            ),
            PasskeyServiceError::SetupRequired => Self::new(
                StatusCode::CONFLICT,
                "Passkey setup is required; run `canopy-server tenant setup`",
            ),
            PasskeyServiceError::InvalidSetupToken => Self::new(
                StatusCode::BAD_REQUEST,
                "Invalid or expired passkey setup token",
            ),
            PasskeyServiceError::InvalidChallenge => Self::new(
                StatusCode::BAD_REQUEST,
                "Invalid or expired passkey challenge",
            ),
            PasskeyServiceError::InactiveUser => Self::new(StatusCode::FORBIDDEN, "Access denied"),
            PasskeyServiceError::VerificationFailed(_) => {
                Self::new(StatusCode::UNAUTHORIZED, "Passkey verification failed")
            }
            PasskeyServiceError::InvalidOrigin(err) | PasskeyServiceError::Internal(err) => {
                tracing::error!(error = %err, "passkey request failed");

                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
            }
        }
    }
}

pub fn router(origins: RequestOrigins) -> Router {
    Router::new()
        .route("/auth/passkey/setup", get(setup_page))
        .route("/auth/passkey", get(login_page))
        .route("/api/auth/passkey/register/start", post(register_start))
        .route("/api/auth/passkey/register/finish", post(register_finish))
        .route("/api/auth/passkey/login/start", post(login_start))
        .route("/api/auth/passkey/login/finish", post(login_finish))
        .with_state(origins)
}

async fn setup_page(
    Extension(passkeys): Extension<Arc<PasskeyService>>,
    Query(query): Query<SetupPageQuery>,
) -> Response {
    let Some(token) = query.token.filter(|value| !value.trim().is_empty()) else {
        return html_response(
            StatusCode::BAD_REQUEST,
            &render_message_page(
                "Passkey setup required",
                "Run <code>canopy-server tenant setup</code> in your terminal and open the printed link to register a passkey.",
            ),
            None,
        );
    };

    let info = match passkeys.inspect_setup_token(&token).await {
        Ok(info) => info,
        Err(_) => {
            return html_response(
                StatusCode::BAD_REQUEST,
                &render_message_page(
                    "Setup link expired or invalid",
                    "This one-time passkey setup link is invalid or has expired. Run <code>canopy-server tenant setup</code> in your terminal to generate a new link.",
                ),
                None,
            );
        }
    };

    let nonce = Uuid::new_v4().simple().to_string();
    let token_json = serde_json::to_string(&token).expect("token serializes as JSON string");

    let subtitle = format!(
        "Workspace: {} · {}",
        escape_html(info.tenant_slug.as_ref()),
        escape_html(&info.display_name),
    );

    let html = render_setup_html(&nonce, &subtitle, &token_json);

    html_response(StatusCode::OK, &html, Some(&nonce))
}

async fn login_page(
    Extension(passkeys): Extension<Arc<PasskeyService>>,
    Extension(policy): Extension<AuthCookies>,
    cookies: CookieJar,
    Query(query): Query<LoginPageQuery>,
) -> Response {
    let Some(state) = query.state.filter(|value| !value.trim().is_empty()) else {
        return html_response(
            StatusCode::BAD_REQUEST,
            &render_message_page(
                "Missing sign-in session",
                "Return to Canopy and start sign-in again.",
            ),
            None,
        );
    };

    let browser_binding = cookies
        .get(&policy.login_name(&state))
        .map(|cookie| cookie.value());

    let info = match passkeys.inspect_login(&state, browser_binding).await {
        Ok(info) => info,
        Err(_) => {
            return html_response(
                StatusCode::BAD_REQUEST,
                &render_message_page(
                    "Sign-in session expired",
                    "This sign-in attempt has expired. Return to Canopy and try signing in again.",
                ),
                None,
            );
        }
    };

    if !info.has_passkeys {
        let cmd = format!(
            "No passkeys are registered for <strong>{}</strong> yet. Run <code>canopy-server tenant setup {}</code> in your terminal and open the printed link.",
            escape_html(info.tenant_slug.as_ref()),
            escape_html(info.tenant_slug.as_ref()),
        );

        return html_response(
            StatusCode::OK,
            &render_message_page("Passkey setup required", &cmd),
            None,
        );
    }

    let nonce = Uuid::new_v4().simple().to_string();
    let state_json = serde_json::to_string(&state).expect("state serializes as JSON string");
    let title = format!("Sign in to {}", escape_html(info.tenant_slug.as_ref()));
    let html = render_login_html(&nonce, &title, &state_json);

    html_response(StatusCode::OK, &html, Some(&nonce))
}

async fn register_start(
    _: VerifiedOrigin,
    Extension(passkeys): Extension<Arc<PasskeyService>>,
    Json(body): Json<RegisterStartRequest>,
) -> Result<Response, ApiError> {
    let started = passkeys.start_registration(&body.token).await?;

    let options = serde_json::to_value(&started.options)
        .map_err(|err| PasskeyServiceError::Internal(err.into()))?;

    Ok(no_store_json(RegisterStartResponse {
        challenge_id: started.challenge_id,
        options,
    }))
}

async fn register_finish(
    _: VerifiedOrigin,
    Extension(passkeys): Extension<Arc<PasskeyService>>,
    Extension(policy): Extension<AuthCookies>,
    Json(body): Json<RegisterFinishRequest>,
) -> Result<Response, ApiError> {
    let session = passkeys
        .finish_registration(&body.challenge_id, body.credential)
        .await?;

    let completion = registration_session_completion(
        &session.tenant_slug,
        session.token,
        session.expires_at,
        session.return_path,
        policy,
    )?;

    Ok(completion_json_response(completion))
}

async fn login_start(
    _: VerifiedOrigin,
    Extension(passkeys): Extension<Arc<PasskeyService>>,
    Extension(policy): Extension<AuthCookies>,
    cookies: CookieJar,
    Json(body): Json<LoginStartRequest>,
) -> Result<Response, ApiError> {
    let browser_binding = cookies
        .get(&policy.login_name(&body.state))
        .map(|cookie| cookie.value());

    let options = passkeys
        .start_authentication(&body.state, browser_binding)
        .await?;

    let payload =
        serde_json::to_value(&options).map_err(|err| PasskeyServiceError::Internal(err.into()))?;

    Ok(no_store_json(payload))
}

async fn login_finish(
    _: VerifiedOrigin,
    Extension(passkeys): Extension<Arc<PasskeyService>>,
    Extension(oauth): Extension<Arc<OAuthConsentService>>,
    Extension(policy): Extension<AuthCookies>,
    cookies: CookieJar,
    Json(body): Json<LoginFinishRequest>,
) -> Result<Response, ApiError> {
    let browser_binding = cookies
        .get(&policy.login_name(&body.state))
        .map(|cookie| cookie.value());

    let outcome = passkeys
        .finish_authentication(&body.state, browser_binding, body.credential)
        .await?;

    let completion = match outcome {
        CallbackOutcome::WebSession(session) => web_session_completion(session, policy)?,
        CallbackOutcome::OAuthLogin(oauth_login) => {
            complete_oauth_login_outcome(oauth_login, &oauth, &cookies, policy).await?
        }
    };

    Ok(completion_json_response(completion))
}

fn completion_json_response(completion: AuthCompletion) -> Response {
    let mut response = no_store_json(PasskeyCompleteResponse {
        redirect_url: completion.redirect_url,
    });

    for cookie in completion.cookies {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }

    response
}

fn no_store_json<T: Serialize>(value: T) -> Response {
    let mut response = Json(value).into_response();

    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

    response
}

fn html_response(status: StatusCode, body: &str, script_nonce: Option<&str>) -> Response {
    let csp = match script_nonce {
        Some(nonce) => format!(
            "default-src 'none'; style-src 'unsafe-inline'; script-src 'nonce-{nonce}'; connect-src 'self'; frame-ancestors 'none'"
        ),
        None => "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'".to_owned(),
    };

    let mut response = (status, Html(body.to_owned())).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));

    if let Ok(value) = HeaderValue::from_str(&csp) {
        headers.insert(header::CONTENT_SECURITY_POLICY, value);
    }

    response
}

fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

const SHARED_STYLE: &str = include_str!("passkey/style.css");
const BRAND_MARK_HTML: &str = include_str!("passkey/brand.html");
const WEBAUTHN_HELPERS_JS: &str = include_str!("passkey/webauthn.js");
const MESSAGE_TEMPLATE: &str = include_str!("passkey/message.html");
const SETUP_TEMPLATE: &str = include_str!("passkey/setup.html");
const LOGIN_TEMPLATE: &str = include_str!("passkey/login.html");

/// Performs a single-pass `{{KEY}}` substitution on `template`.
fn render_template(template: &str, vars: &[(&str, &str)]) -> String {
    let mut output = String::with_capacity(template.len());
    let mut rest = template;

    while let Some(start) = rest.find("{{") {
        output.push_str(&rest[..start]);
        let after_open = &rest[start + 2..];

        let Some(end) = after_open.find("}}") else {
            output.push_str(&rest[start..]);
            return output;
        };

        let key = &after_open[..end];

        if let Some((_, value)) = vars.iter().find(|(name, _)| *name == key) {
            output.push_str(value);
        } else {
            output.push_str(&rest[start..start + 2 + end + 2]);
        }

        rest = &after_open[end + 2..];
    }

    output.push_str(rest);

    output
}

fn render_message_page(title: &str, body_html: &str) -> String {
    let escaped_title = escape_html(title);

    render_template(
        MESSAGE_TEMPLATE,
        &[
            ("TITLE", &escaped_title),
            ("STYLE", SHARED_STYLE),
            ("BRAND_MARK", BRAND_MARK_HTML),
            ("BODY", body_html),
        ],
    )
}

fn render_setup_html(nonce: &str, subtitle: &str, token_json: &str) -> String {
    render_template(
        SETUP_TEMPLATE,
        &[
            ("STYLE", SHARED_STYLE),
            ("BRAND_MARK", BRAND_MARK_HTML),
            ("SUBTITLE", subtitle),
            ("NONCE", nonce),
            ("WEBAUTHN_HELPERS", WEBAUTHN_HELPERS_JS),
            ("TOKEN_JSON", token_json),
        ],
    )
}

fn render_login_html(nonce: &str, title: &str, state_json: &str) -> String {
    render_template(
        LOGIN_TEMPLATE,
        &[
            ("TITLE", title),
            ("STYLE", SHARED_STYLE),
            ("BRAND_MARK", BRAND_MARK_HTML),
            ("NONCE", nonce),
            ("WEBAUTHN_HELPERS", WEBAUTHN_HELPERS_JS),
            ("STATE_JSON", state_json),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_substitute_all_placeholders_in_a_single_pass() {
        let setup = render_setup_html("nonce-1", "Owner {{STYLE}}", "\"tok\"");
        let login = render_login_html("nonce-2", "Sign in", "\"state-1\"");
        let message = render_message_page("Err <1>", "Details");

        assert!(setup.contains(r#"nonce="nonce-1""#));
        assert!(setup.contains("Owner {{STYLE}}"));
        assert!(!setup.contains("{{TOKEN_JSON}}"));

        assert!(login.contains(r#"nonce="nonce-2""#));
        assert!(login.contains("const loginState = \"state-1\";"));
        assert!(!login.contains("{{STATE_JSON}}"));

        assert!(message.contains("Err &lt;1&gt;"));
        assert!(!message.contains("{{BODY}}"));
    }
}
