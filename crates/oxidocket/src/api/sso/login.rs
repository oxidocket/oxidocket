// SPDX-License-Identifier: MPL-2.0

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
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::{
        auth::{
            ClientInfo, LoginResponse, finish_login, invalid_credentials, limiter, require_csrf,
        },
        body::JsonBody,
    },
    audit::{self, Entry},
    bodies,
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

/// A sign-on option for the login screen.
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
#[serde(deny_unknown_fields)]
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
    /// Tag naming the browser-binding cookie of this login.
    pub b: String,
}

/// SAML HTTP-POST binding form.
#[derive(Debug, Deserialize, ToSchema)]
pub struct AcsForm {
    #[serde(rename = "SAMLResponse")]
    pub saml_response: String,
    #[serde(rename = "RelayState")]
    pub relay_state: Option<String>,
}

fn add_all(
    jar: CookieJar,
    cookies: Vec<axum_extra::extract::cookie::Cookie<'static>>,
) -> CookieJar {
    cookies.into_iter().fold(jar, CookieJar::add)
}

fn fail(code: &str) -> Response {
    Redirect::to(&format!("{LOGIN_PAGE}?sso_error={code}")).into_response()
}

/// Map an identity to a user inside a transaction (JIT provisioning).
async fn resolve(
    state: &AppState,
    provider: &Provider,
    ident: &ExternalIdentity,
) -> ApiResult<Result<Uuid, LoginError>> {
    let mut tx = state.db.begin().await?;
    let resolved =
        provision::resolve_user(&mut tx, &state.config.secret_key, provider, ident).await?;
    if let Err(e) = &resolved {
        audit::record(
            &mut *tx,
            Entry {
                actor_id: None,
                action: "auth.sso_refused",
                target_type: "auth_provider",
                target_id: provider.id.to_string(),
                project_id: None,
                data: json!({
                    "reason": e.code(),
                    "subject": sso::audit_subject(&state.config.secret_key, &ident.subject),
                }),
            },
        )
        .await?;
    }
    tx.commit().await?;
    Ok(resolved)
}

/// List the sign-on options. Public.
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

/// Sign on with an LDAP directory account. Same response as `/auth/login`.
#[utoipa::path(
    post, path = "/auth/ldap/{id}/login", tag = TAG, operation_id = "ldapLogin",
    security(()),
    params(("id" = Uuid, Path, description = "LDAP provider id")),
    request_body = LdapLogin,
    responses(
        (status = 200, body = LoginResponse, description = "Signed on; sets the session cookie"),
        (status = 401, body = Problem, description = "Wrong username or password"),
        (status = 403, body = Problem, description = "Missing CSRF header, or account deactivated / not provisioned"),
        (status = 404, body = Problem), (status = 429, body = Problem)
    )
)]
async fn ldap_login(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    client: ClientInfo,
    headers: HeaderMap,
    jar: CookieJar,
    JsonBody(body): JsonBody<LdapLogin>,
) -> ApiResult<Response> {
    require_csrf(&headers)?;
    let provider = sso::enabled_provider(&state.db, id, ProviderKind::Ldap).await?;
    let ProviderConfig::Ldap(config) = &provider.config else {
        return Err(ApiError::not_found("identity provider"));
    };
    let login = body.username.trim().to_lowercase();
    // Reject junk before it reaches the directory or the audit log.
    if login.is_empty()
        || login.len() > ldap::MAX_USERNAME
        || crate::users::has_nul(&login)
        || crate::users::has_nul(&body.password)
    {
        return Ok(invalid_credentials());
    }
    // Same limiter and keys as local login: a name that belongs to an account
    // counts against that account (so `POST /users/{id}/unlock` clears it),
    // any other name against `name:<login>`.
    let known = crate::users::id_by_username(&state.db, &state.config.secret_key, &login).await?;
    let key = known.map_or_else(
        || limiter::name_key(&state.config.secret_key, &login),
        limiter::account_key,
    );
    let Some(attempt) = limiter::admit(
        &state.db,
        &state.config.secret_key,
        &state.config.login_limits,
        limiter::Kind::Login,
        &key,
        client.ip.as_deref(),
    )
    .await?
    else {
        tracing::warn!("LDAP login rate limit hit");
        return Ok(limiter::too_many_attempts(&state.config.login_limits));
    };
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
                    // Who it was, never what was typed: the account's id, or
                    // nothing for a name that is not one.
                    target_type: "user",
                    target_id: known.map_or_else(|| "unknown".to_owned(), |id| id.to_string()),
                    project_id: None,
                    data: client.sealed_into(
                        &state.config.secret_key,
                        json!({ "provider_id": id, "method": "ldap" }),
                    ),
                },
            )
            .await?;
            return Ok(invalid_credentials());
        }
        Err(LdapError::Directory(e)) => {
            return Err(ApiError::Internal(anyhow::anyhow!(
                "LDAP provider {id}: {e}"
            )));
        }
    };
    attempt.succeeded(&state.db).await?;
    let user_id = resolve(&state, &provider, &ident).await??;
    let (jar, body) = finish_login(&state, jar, &client, user_id, "ldap", Some(id)).await?;
    Ok((jar, Json(body)).into_response())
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
    jar: CookieJar,
) -> ApiResult<Response> {
    let provider = sso::enabled_provider(&state.db, id, ProviderKind::Oidc).await?;
    let Some(client) = oidc_client(&state, &provider).await? else {
        return Ok(fail("idp_unavailable"));
    };
    let auth = client.authorize();
    let started = flow::start(
        &state.config,
        &jar,
        &NewFlow {
            provider_id: id,
            state: &auth.state,
            nonce: Some(&auth.nonce),
            pkce_verifier: Some(&auth.pkce_verifier),
            return_to: q.return_to.as_deref().unwrap_or("/"),
        },
    );
    match started {
        Ok(cookies) => Ok((add_all(jar, cookies), Redirect::to(auth.url.as_str())).into_response()),
        Err(e) => Ok(fail(e.code())),
    }
}

/// OpenID Connect redirect URI: validates the response and signs on.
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
    client: ClientInfo,
    jar: CookieJar,
) -> ApiResult<Response> {
    let Some(state_param) = q.state.as_deref() else {
        return Ok(fail(flow::FlowError::Expired.code()));
    };
    let flow = match flow::finish(&state.config, id, state_param, &headers) {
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
    let Some(rp) = oidc_client(&state, &provider).await? else {
        return Ok(fail("idp_unavailable"));
    };
    let claims = match rp.exchange(code, verifier, nonce).await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(provider = %id, error = %e, "OIDC login rejected");
            oidc::forget(id);
            return Ok(fail("idp_error"));
        }
    };
    // Single use, enforced locally: a replayed callback (same cookie, same
    // state) fails even if the IdP lets an authorization code be redeemed twice.
    if !flow::claim_oidc_state(&state.db, state_param).await? {
        tracing::warn!(provider = %id, "OIDC callback replayed");
        return Ok(fail(flow::FlowError::Expired.code()));
    }
    let ident = oidc::identity(&claims, provider.config.mapping());
    let user_id = match resolve(&state, &provider, &ident).await? {
        Ok(u) => u,
        Err(e) => return Ok(fail(e.code())),
    };
    let (jar, _) = finish_login(&state, jar, &client, user_id, "oidc", Some(id)).await?;
    let jar = jar.add(flow::clear_cookie(&state.config, &flow::tag(state_param)));
    Ok((jar, Redirect::to(&flow.return_to)).into_response())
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
    jar: CookieJar,
) -> ApiResult<Response> {
    let provider = sso::enabled_provider(&state.db, id, ProviderKind::Saml).await?;
    let (relay, request_id) = match flow::saml_relay(&state.config, id) {
        Ok(r) => r,
        Err(e) => return Ok(fail(e.code())),
    };
    let redirect = saml_sp(&state, &provider)?
        .and_then(|(sp, config)| saml::authn_redirect(&sp, &config, &relay, &request_id));
    let url = match redirect {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(provider = %id, error = %e, "SAML provider misconfigured");
            return Ok(fail("idp_misconfigured"));
        }
    };
    let started = flow::start(
        &state.config,
        &jar,
        &NewFlow {
            provider_id: id,
            state: &relay,
            return_to: q.return_to.as_deref().unwrap_or("/"),
            ..NewFlow::default()
        },
    );
    match started {
        Ok(cookies) => Ok((add_all(jar, cookies), Redirect::to(url.as_str())).into_response()),
        Err(e) => Ok(fail(e.code())),
    }
}

/// Bytes of a form with the longest response, every character escaped.
const MAX_ACS_REQUEST: usize = 3 * saml::MAX_RESPONSE_BYTES + 16 * 1024;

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
    // The request ID is derived from the RelayState (which carries its
    // expiry), so the ACS needs no server-side flow state.
    let request_id = match flow::saml_request_id(&state.config, id, relay) {
        Ok(r) => r,
        Err(e) => return Ok(fail(e.code())),
    };
    let Ok(provider) = sso::enabled_provider(&state.db, id, ProviderKind::Saml).await else {
        return Ok(fail("idp_unavailable"));
    };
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
    let complete_url = flow::issue_ticket(&state.db, id, relay, user_id).await?;
    Ok(Redirect::to(&complete_url).into_response())
}

/// SAML completion form (posted by the confirmation page).
#[derive(Debug, Deserialize, ToSchema)]
pub struct CompleteForm {
    pub ticket: String,
    /// Tag naming the browser-binding cookie of this login.
    pub b: String,
}

/// SAML login, step 2 of 3: in the browser that started the login (the
/// top-level GET carries the flow cookie), show "Continue as <name>?". The
/// ticket is not used up; nothing is signed on yet.
#[utoipa::path(
    get, path = "/auth/sso/complete", tag = TAG, operation_id = "confirmSsoLogin",
    security(()),
    params(TicketParams),
    responses(
        (status = 200, content_type = "text/html", body = String, description = "Confirmation page"),
        (status = 303, description = "Redirect to /login?sso_error=... if the ticket is not valid here"),
    )
)]
async fn confirm(
    State(state): State<AppState>,
    Query(q): Query<TicketParams>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let ticket = match flow::peek_ticket(&state.db, &state.config, &q.ticket, &q.b, &headers).await
    {
        Ok(t) => t,
        Err(e) => return Ok(fail(e.code())),
    };
    let user = crate::users::get(&state.db, &state.config.secret_key, ticket.user_id).await?;
    let provider = sso::get_provider(&state.db, ticket.provider_id)
        .await?
        .map_or_else(|| "Your identity provider".to_owned(), |p| p.name);
    let html = super::confirm::page(
        &user.display_name,
        &user.username,
        &provider,
        &q.ticket,
        &q.b,
    );
    Ok((
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::CONTENT_SECURITY_POLICY, super::confirm::CSP),
        ],
        html,
    )
        .into_response())
}

/// SAML login, step 3 of 3: the confirmation form. Same-origin POST only;
/// uses the ticket up, signs on and redirects into the UI.
#[utoipa::path(
    post, path = "/auth/sso/complete", tag = TAG, operation_id = "completeSsoLogin",
    security(()),
    request_body(content = CompleteForm, content_type = "application/x-www-form-urlencoded"),
    responses(
        (status = 303, description = "Redirect into the UI, or to /login?sso_error=..."),
        (status = 403, body = Problem, description = "Cross-origin request"),
    )
)]
async fn complete(
    State(state): State<AppState>,
    headers: HeaderMap,
    client: ClientInfo,
    jar: CookieJar,
    Form(form): Form<CompleteForm>,
) -> ApiResult<Response> {
    require_same_origin(&state, &headers)?;
    let ticket = match flow::redeem_ticket(
        &state.db,
        &state.config,
        &form.ticket,
        &form.b,
        &headers,
    )
    .await
    {
        Ok(t) => t,
        Err(e) => return Ok(fail(e.code())),
    };
    let (jar, _) = finish_login(
        &state,
        jar,
        &client,
        ticket.user_id,
        "saml",
        Some(ticket.provider_id),
    )
    .await?;
    let jar = jar.add(flow::clear_cookie(&state.config, &form.b));
    Ok((jar, Redirect::to(&ticket.return_to)).into_response())
}

/// Browsers send Origin on form POSTs; refuse anything not from our own page.
fn require_same_origin(state: &AppState, headers: &HeaderMap) -> ApiResult<()> {
    match headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        Some(origin) if origin.trim_end_matches('/') != public_origin(&state.config.public_url) => {
            Err(ApiError::forbidden(
                "cross-origin sign-on completion refused",
            ))
        }
        _ => Ok(()),
    }
}

/// SAML login, cancelled on the confirmation page ("that is not me"): the
/// ticket is deleted if this browser started the login, the flow cookie is
/// cleared, and the browser goes back to the login page.
#[utoipa::path(
    post, path = "/auth/sso/cancel", tag = TAG, operation_id = "cancelSsoLogin",
    security(()),
    request_body(content = CompleteForm, content_type = "application/x-www-form-urlencoded"),
    responses(
        (status = 303, description = "Redirect to /login"),
        (status = 403, body = Problem, description = "Cross-origin request"),
    )
)]
async fn cancel(
    State(state): State<AppState>,
    headers: HeaderMap,
    jar: CookieJar,
    Form(form): Form<CompleteForm>,
) -> ApiResult<Response> {
    require_same_origin(&state, &headers)?;
    // Another browser's cancel is a no-op: the ticket stays with its owner.
    let _ = flow::cancel_ticket(&state.db, &state.config, &form.ticket, &form.b, &headers).await;
    let jar = jar.add(flow::clear_cookie(&state.config, &form.b));
    Ok((jar, Redirect::to(LOGIN_PAGE)).into_response())
}

/// `scheme://host[:port]` of the public URL.
fn public_origin(public_url: &str) -> String {
    url::Url::parse(public_url).map_or_else(
        |_| public_url.trim_end_matches('/').to_owned(),
        |u| u.origin().ascii_serialization(),
    )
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
        .routes(routes!(saml_metadata))
        .routes(routes!(confirm, complete))
        .routes(routes!(cancel))
        .merge(
            OpenApiRouter::new()
                .routes(routes!(saml_acs))
                .layer(DefaultBodyLimit::max(MAX_ACS_REQUEST))
                .layer(axum::middleware::from_fn(bodies::from_anyone)),
        )
}
