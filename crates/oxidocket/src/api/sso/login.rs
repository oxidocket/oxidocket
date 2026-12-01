//! Public login endpoints for LDAP, OIDC and SAML.
//!
//! Browser flows (OIDC, SAML) are top-level navigations: they answer with
//! `303 See Other` to the IdP, back into the UI (`return_to`), or to
//! `/login?sso_error=<code>` on failure. Details of failures are logged
//! server-side, never shown to the browser. Logins are started with a GET
//! navigation (a link), never a form POST, so the CSP `form-action 'self'`
//! never applies to the cross-origin redirect to the IdP.

use axum::{
    Form, Json,
    extract::{Path, Query, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::{CookieJar, cookie::Cookie};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use super::{LoginResponse, User};
use crate::{
    audit::{self, Entry},
    auth::{session, token},
    error::{ApiError, ApiResult, Problem},
    sso::{
        self, ExternalIdentity, Provider, ProviderConfig, ProviderKind,
        flow::{self, NewFlow},
        ldap::{self, BIND_PASSWORD, LdapError},
        oidc::{self, CLIENT_SECRET, Oidc},
        provision::{self, LoginError},
        saml::{self, SP_PRIVATE_KEY},
    },
    state::AppState,
};

const TAG: &str = "auth";
const LOGIN_PAGE: &str = "/login";
/// LDAP: failed attempts per username before answering 429.
const MAX_FAILURES: i64 = 10;
const FAILURE_WINDOW_MINUTES: i32 = 15;

/// A sign-in option for the login screen.
#[derive(Debug, Serialize, ToSchema)]
pub struct PublicProvider {
    /// `local` or the provider's UUID.
    pub id: String,
    /// `local`, `ldap`, `oidc` or `saml`.
    pub kind: String,
    pub name: String,
    /// `local`/`ldap`: POST username and password here. `oidc`/`saml`:
    /// navigate the browser here (append `?return_to=/path` to come back).
    pub login_url: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct LdapLogin {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct StartParams {
    /// Same-origin path to return to after login (default `/`).
    pub return_to: Option<String>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CallbackParams {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TicketParams {
    pub ticket: String,
}

/// SAML HTTP-POST binding form.
#[derive(Debug, Deserialize, ToSchema)]
pub struct AcsForm {
    #[serde(rename = "SAMLResponse")]
    pub saml_response: String,
    #[serde(rename = "RelayState")]
    pub relay_state: Option<String>,
}

fn fail(code: &str) -> Response {
    Redirect::to(&format!("{LOGIN_PAGE}?sso_error={code}")).into_response()
}

fn user_agent(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
}

/// Map an identity to a user inside a transaction (JIT provisioning).
async fn resolve(
    state: &AppState,
    provider: &Provider,
    ident: &ExternalIdentity,
) -> ApiResult<Result<Uuid, LoginError>> {
    let mut tx = state.db.begin().await?;
    let resolved = provision::resolve_user(&mut tx, provider, ident).await?;
    if let Err(e) = &resolved {
        audit::record(
            &mut *tx,
            Entry {
                actor_id: None,
                action: "auth.sso_refused",
                target_type: "auth_provider",
                target_id: provider.id.to_string(),
                project_id: None,
                data: json!({ "reason": e.code(), "subject": ident.subject }),
            },
        )
        .await?;
    }
    tx.commit().await?;
    Ok(resolved)
}

/// Create the session (the end of every login flow) and audit it.
async fn start_session(
    state: &AppState,
    headers: &HeaderMap,
    user_id: Uuid,
    provider: Uuid,
) -> ApiResult<Cookie<'static>> {
    let cookie =
        session::create(&state.db, &state.config, user_id, user_agent(headers), None).await?;
    audit::record(
        &state.db,
        Entry {
            actor_id: Some(user_id),
            action: "auth.login",
            target_type: "user",
            target_id: user_id.to_string(),
            project_id: None,
            data: json!({ "provider_id": provider }),
        },
    )
    .await?;
    Ok(cookie)
}

/// List the sign-in options. Public.
#[utoipa::path(
    get, path = "/auth/providers", tag = TAG, operation_id = "listLoginProviders",
    security(()),
    responses((status = 200, body = [PublicProvider]))
)]
async fn list_login_providers(
    State(state): State<AppState>,
) -> ApiResult<Json<Vec<PublicProvider>>> {
    let mut out = Vec::new();
    if sso::local_login_enabled(&state.db, &state.config).await? {
        out.push(PublicProvider {
            id: "local".into(),
            kind: "local".into(),
            name: "Username and password".into(),
            login_url: Some("/api/v1/auth/login".into()),
        });
    }
    out.extend(
        sso::list_providers(&state.db)
            .await?
            .into_iter()
            .filter(|p| p.enabled)
            .map(|p| PublicProvider {
                id: p.id.to_string(),
                kind: p.kind.as_str().into(),
                login_url: Some(p.login_path()),
                name: p.name,
            }),
    );
    Ok(Json(out))
}

async fn recent_failures(state: &AppState, login: &str) -> ApiResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM audit_log
          WHERE action = 'auth.login_failed' AND target_id = $1
            AND at > now() - make_interval(mins => $2)",
    )
    .bind(login)
    .bind(FAILURE_WINDOW_MINUTES)
    .fetch_one(&state.db)
    .await?)
}

/// Sign in with an LDAP directory account. Same response as `/auth/login`.
#[utoipa::path(
    post, path = "/auth/ldap/{id}/login", tag = TAG, operation_id = "ldapLogin",
    security(()),
    params(("id" = Uuid, Path, description = "LDAP provider id")),
    request_body = LdapLogin,
    responses(
        (status = 200, body = LoginResponse, description = "Signed in; sets the session cookie"),
        (status = 401, body = Problem, description = "Wrong username or password"),
        (status = 403, body = Problem, description = "Account deactivated or not provisioned"),
        (status = 404, body = Problem), (status = 429, body = Problem)
    )
)]
async fn ldap_login(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    jar: CookieJar,
    Json(body): Json<LdapLogin>,
) -> ApiResult<(CookieJar, Json<LoginResponse>)> {
    let provider = sso::enabled_provider(&state.db, id, ProviderKind::Ldap).await?;
    let ProviderConfig::Ldap(config) = &provider.config else {
        return Err(ApiError::not_found("identity provider"));
    };
    let login = body.username.trim().to_lowercase();
    // Reject junk before it reaches the directory or the audit log.
    if login.is_empty() || login.len() > ldap::MAX_USERNAME {
        return Err(ApiError::Unauthenticated);
    }
    if recent_failures(&state, &login).await? >= MAX_FAILURES {
        return Err(ApiError::RateLimited);
    }
    let bind_password = provider.secret(&state.config, BIND_PASSWORD)?;
    let ident = match ldap::authenticate(
        config,
        bind_password.as_deref(),
        &body.username,
        &body.password,
    )
    .await
    {
        Ok(ident) => ident,
        Err(LdapError::InvalidCredentials) => {
            audit::record(
                &state.db,
                Entry {
                    actor_id: None,
                    action: "auth.login_failed",
                    target_type: "login",
                    target_id: login,
                    project_id: None,
                    data: json!({ "provider_id": id, "method": "ldap" }),
                },
            )
            .await?;
            return Err(ApiError::Unauthenticated);
        }
        Err(LdapError::Directory(e)) => {
            return Err(ApiError::Internal(anyhow::anyhow!(
                "LDAP provider {id}: {e}"
            )));
        }
    };
    let user_id = resolve(&state, &provider, &ident).await??;
    let cookie = start_session(&state, &headers, user_id, id).await?;
    let user = User::load(&state.db, user_id).await?;
    Ok((jar.add(cookie), Json(LoginResponse { user })))
}

async fn oidc_client(state: &AppState, provider: &Provider) -> ApiResult<Option<Oidc>> {
    let ProviderConfig::Oidc(config) = &provider.config else {
        return Err(ApiError::not_found("identity provider"));
    };
    let secret = provider.secret(&state.config, CLIENT_SECRET)?;
    match Oidc::new(
        provider.id,
        provider.updated_at,
        config,
        secret,
        provider.oidc_redirect_url(&state.config),
    )
    .await
    {
        Ok(c) => Ok(Some(c)),
        Err(e) => {
            tracing::warn!(provider = %provider.id, error = %e, "OIDC provider unavailable");
            oidc::forget(provider.id);
            Ok(None)
        }
    }
}

/// Start an OpenID Connect login (browser navigation; redirects to the IdP).
#[utoipa::path(
    get, path = "/auth/oidc/{id}/login", tag = TAG, operation_id = "oidcLogin",
    security(()),
    params(("id" = Uuid, Path, description = "OIDC provider id"), StartParams),
    responses((status = 303, description = "Redirect to the identity provider"), (status = 404, body = Problem))
)]
async fn oidc_login(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<StartParams>,
    headers: HeaderMap,
    jar: CookieJar,
) -> ApiResult<Response> {
    let provider = sso::enabled_provider(&state.db, id, ProviderKind::Oidc).await?;
    let Some(client) = oidc_client(&state, &provider).await? else {
        return Ok(fail("idp_unavailable"));
    };
    let auth = client.authorize();
    let binding = flow::browser_binding(&headers);
    flow::start(
        &state.db,
        &binding,
        NewFlow {
            provider_id: id,
            state: &auth.state,
            nonce: Some(&auth.nonce),
            pkce_verifier: Some(&auth.pkce_verifier),
            return_to: &flow::safe_return_to(q.return_to.as_deref()),
            ..NewFlow::default()
        },
    )
    .await?;
    let jar = jar.add(flow::browser_cookie(&state.config, binding));
    Ok((jar, Redirect::to(auth.url.as_str())).into_response())
}

/// OpenID Connect redirect URI: validates the response and signs in.
#[utoipa::path(
    get, path = "/auth/oidc/{id}/callback", tag = TAG, operation_id = "oidcCallback",
    security(()),
    params(("id" = Uuid, Path, description = "OIDC provider id"), CallbackParams),
    responses((status = 303, description = "Redirect into the UI, or to /login?sso_error=..."))
)]
async fn oidc_callback(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<CallbackParams>,
    headers: HeaderMap,
    jar: CookieJar,
) -> ApiResult<Response> {
    let Some(state_param) = q.state.as_deref() else {
        return Ok(fail(flow::FlowError::Expired.code()));
    };
    let flow = match flow::finish(&state.db, id, state_param, &headers).await {
        Ok(f) => f,
        Err(e) => return Ok(fail(e.code())),
    };
    if let Some(err) = &q.error {
        tracing::info!(provider = %id, error = %err, "OIDC provider returned an error");
        return Ok(fail("idp_denied"));
    }
    let (Some(code), Some(verifier), Some(nonce)) = (q.code, flow.pkce_verifier, flow.nonce) else {
        return Ok(fail("idp_error"));
    };
    let Ok(provider) = sso::enabled_provider(&state.db, id, ProviderKind::Oidc).await else {
        return Ok(fail("idp_unavailable"));
    };
    let Some(client) = oidc_client(&state, &provider).await? else {
        return Ok(fail("idp_unavailable"));
    };
    let claims = match client.exchange(code, verifier, nonce).await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(provider = %id, error = %e, "OIDC login rejected");
            oidc::forget(id);
            return Ok(fail("idp_error"));
        }
    };
    let ident = oidc::identity(&claims, provider.config.mapping());
    let user_id = match resolve(&state, &provider, &ident).await? {
        Ok(u) => u,
        Err(e) => return Ok(fail(e.code())),
    };
    let cookie = start_session(&state, &headers, user_id, id).await?;
    Ok((jar.add(cookie), Redirect::to(&flow.return_to)).into_response())
}

fn saml_sp(
    state: &AppState,
    provider: &Provider,
) -> ApiResult<Result<(samael::service_provider::ServiceProvider, saml::SamlConfig), saml::SamlError>>
{
    let ProviderConfig::Saml(config) = &provider.config else {
        return Err(ApiError::not_found("identity provider"));
    };
    let key = provider.secret(&state.config, SP_PRIVATE_KEY)?;
    let urls = provider.saml_urls(&state.config, config);
    Ok(saml::service_provider(config, &urls, key.as_deref()).map(|sp| (sp, config.clone())))
}

/// Start a SAML login (browser navigation; HTTP-Redirect binding to the IdP).
#[utoipa::path(
    get, path = "/auth/saml/{id}/login", tag = TAG, operation_id = "samlLogin",
    security(()),
    params(("id" = Uuid, Path, description = "SAML provider id"), StartParams),
    responses((status = 303, description = "Redirect to the identity provider"), (status = 404, body = Problem))
)]
async fn saml_login(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<StartParams>,
    headers: HeaderMap,
    jar: CookieJar,
) -> ApiResult<Response> {
    let provider = sso::enabled_provider(&state.db, id, ProviderKind::Saml).await?;
    let relay = token::generate("");
    let redirect = saml_sp(&state, &provider)?
        .and_then(|(sp, config)| saml::authn_redirect(&sp, &config, &relay));
    let (url, request_id) = match redirect {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(provider = %id, error = %e, "SAML provider misconfigured");
            return Ok(fail("idp_misconfigured"));
        }
    };
    let binding = flow::browser_binding(&headers);
    flow::start(
        &state.db,
        &binding,
        NewFlow {
            provider_id: id,
            state: &relay,
            request_id: Some(&request_id),
            return_to: &flow::safe_return_to(q.return_to.as_deref()),
            ..NewFlow::default()
        },
    )
    .await?;
    let jar = jar.add(flow::browser_cookie(&state.config, binding));
    Ok((jar, Redirect::to(url.as_str())).into_response())
}

/// SAML assertion consumer service (HTTP-POST binding, called by the IdP's
/// auto-submitted form). Verifies the response, then hands the browser a
/// one-time ticket to finish the login at `/auth/sso/complete`.
#[utoipa::path(
    post, path = "/auth/saml/{id}/acs", tag = TAG, operation_id = "samlAcs",
    security(()),
    params(("id" = Uuid, Path, description = "SAML provider id")),
    request_body(content = AcsForm, content_type = "application/x-www-form-urlencoded"),
    responses((status = 303, description = "Redirect to /auth/sso/complete, or to /login?sso_error=..."))
)]
async fn saml_acs(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Form(form): Form<AcsForm>,
) -> ApiResult<Response> {
    // IdP-initiated logins (no RelayState from us) are not accepted.
    let Some(relay) = form.relay_state.as_deref() else {
        return Ok(fail(flow::FlowError::Expired.code()));
    };
    let flow = match flow::take_for_acs(&state.db, id, relay).await {
        Ok(f) => f,
        Err(e) => return Ok(fail(e.code())),
    };
    let Ok(provider) = sso::enabled_provider(&state.db, id, ProviderKind::Saml).await else {
        return Ok(fail("idp_unavailable"));
    };
    let request_id = flow.request_id.clone().unwrap_or_default();
    let verified = saml_sp(&state, &provider)?.and_then(|(sp, config)| {
        saml::verify_response(&sp, &config.mapping, &form.saml_response, &request_id)
    });
    let verified = match verified {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(provider = %id, error = %e, "SAML response rejected");
            return Ok(fail("saml_rejected"));
        }
    };
    let fresh = sqlx::query(
        "INSERT INTO saml_assertion_ids (provider_id, assertion_id, expires_at) VALUES ($1, $2, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(&verified.assertion_id)
    .bind(verified.expires_at)
    .execute(&state.db)
    .await?
    .rows_affected()
        == 1;
    if !fresh {
        tracing::warn!(provider = %id, assertion = %verified.assertion_id, "SAML assertion replayed");
        return Ok(fail("saml_replayed"));
    }
    let user_id = match resolve(&state, &provider, &verified.identity).await? {
        Ok(u) => u,
        Err(e) => return Ok(fail(e.code())),
    };
    let ticket = flow::issue_ticket(&state.db, &flow, user_id).await?;
    Ok(Redirect::to(&format!("{}?ticket={ticket}", flow::COMPLETE_PATH)).into_response())
}

/// Finish a SAML login in the browser that started it (same-site GET that
/// carries the browser-binding cookie), then redirect into the UI.
#[utoipa::path(
    get, path = "/auth/sso/complete", tag = TAG, operation_id = "completeSsoLogin",
    security(()),
    params(TicketParams),
    responses((status = 303, description = "Redirect into the UI, or to /login?sso_error=..."))
)]
async fn complete(
    State(state): State<AppState>,
    Query(q): Query<TicketParams>,
    headers: HeaderMap,
    jar: CookieJar,
) -> ApiResult<Response> {
    let flow = match flow::redeem_ticket(&state.db, &q.ticket, &headers).await {
        Ok(f) => f,
        Err(e) => return Ok(fail(e.code())),
    };
    let Some(user_id) = flow.user_id else {
        return Ok(fail(flow::FlowError::Expired.code()));
    };
    let cookie = start_session(&state, &headers, user_id, flow.provider_id).await?;
    Ok((jar.add(cookie), Redirect::to(&flow.return_to)).into_response())
}

/// SAML service provider metadata for this provider (give it to the IdP).
#[utoipa::path(
    get, path = "/auth/saml/{id}/metadata", tag = TAG, operation_id = "samlMetadata",
    security(()),
    params(("id" = Uuid, Path, description = "SAML provider id")),
    responses(
        (status = 200, content_type = "application/samlmetadata+xml", body = String),
        (status = 404, body = Problem)
    )
)]
async fn saml_metadata(State(state): State<AppState>, Path(id): Path<Uuid>) -> ApiResult<Response> {
    // Available while the provider is still disabled, so the IdP can be set up first.
    let provider = sso::get_provider(&state.db, id)
        .await?
        .filter(|p| p.kind == ProviderKind::Saml)
        .ok_or_else(|| ApiError::not_found("identity provider"))?;
    let xml = saml_sp(&state, &provider)?
        .and_then(|(sp, config)| saml::sp_metadata(&sp, &config))
        .map_err(|e| ApiError::Internal(e.into()))?;
    Ok((
        [(header::CONTENT_TYPE, "application/samlmetadata+xml")],
        xml,
    )
        .into_response())
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_login_providers))
        .routes(routes!(ldap_login))
        .routes(routes!(oidc_login))
        .routes(routes!(oidc_callback))
        .routes(routes!(saml_login))
        .routes(routes!(saml_acs))
        .routes(routes!(saml_metadata))
        .routes(routes!(complete))
}
