// SPDX-License-Identifier: MPL-2.0

//! User directory (any signed-in user, for pickers) and administration
//! (admins only): create, update, deactivate, reset passwords, unlock.
//!
//! Deactivated users stay visible to everyone, flagged `is_active: false`,
//! in both the list and `GET /users/{id}`: issue history and assignee fields
//! still refer to them. Pickers filter with `?is_active=true`.

use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use super::{
    auth::limiter,
    body::JsonBody,
    me::{self, TokenInfo},
    pagination::{CountedPage, Page, PageParams},
};
use crate::{
    audit,
    auth::{AdminUser, AuthUser, session},
    config::LoginLimits,
    connections::Slot,
    error::{ApiError, ApiResult, Problem},
    spaces,
    state::AppState,
    user_columns,
    users::{self, NewUser, User, UserChanges},
};

pub use crate::users::resolve::MAX_QUERY;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct UserSearch {
    /// Case-insensitive substring of the username or display name; for
    /// administrators also of the email address.
    pub q: Option<String>,
    /// Only active (`true`) or only deactivated (`false`) users.
    pub is_active: Option<bool>,
    /// Administrators only: only administrators (`true`) or only others.
    pub is_admin: Option<bool>,
    /// Administrators only: `local`, `ldap`, `saml` or `oidc`.
    pub auth_source: Option<String>,
    /// Administrators only: only users who cannot sign on right now because
    /// of failed attempts (`true`), or only the others (`false`).
    pub locked: Option<bool>,
}

const AUTH_SOURCES: [&str; 4] = ["local", "ldap", "saml", "oidc"];

/// Filters shared by the list and its count ($1..$8). Static SQL. `$1` holds the
/// ids whose username, display name or (for administrators) email address
/// matches the search, found in the application (`users::directory`), or NULL
/// when there is no search.
fn user_filter() -> String {
    format!(
        "($1::uuid[] IS NULL OR users.id = ANY($1))
        AND ($2::boolean IS NULL OR is_active = $2)
        AND ($3::boolean IS NULL OR is_admin = $3)
        AND ($4::text IS NULL OR auth_source = $4)
        AND ($5::boolean IS NULL OR $5 = {})",
        limiter::locked_condition("users.id", "$6", "$7", "$8")
    )
}

/// Bind the eight [`user_filter`] parameters.
macro_rules! bind_filter {
    ($q:expr, $f:expr) => {
        $q.bind(&$f.matches)
            .bind($f.is_active)
            .bind($f.is_admin)
            .bind(&$f.auth_source)
            .bind($f.locked)
            .bind($f.window)
            .bind($f.per_user)
            .bind($f.per_account)
    };
}

struct FilterArgs {
    matches: Option<Vec<Uuid>>,
    is_active: Option<bool>,
    is_admin: Option<bool>,
    auth_source: Option<String>,
    locked: Option<bool>,
    window: i64,
    per_user: i64,
    per_account: i64,
}

/// One user as administrators see them.
async fn admin_view(conn: &mut PgConnection, user: User, limits: &LoginLimits) -> ApiResult<User> {
    let mut one = with_admin_extras(conn, vec![user], limits).await?;
    Ok(one.remove(0))
}

/// What only administrators may see: how users sign on and any lockout.
async fn with_admin_extras(
    conn: &mut PgConnection,
    users: Vec<User>,
    limits: &LoginLimits,
) -> ApiResult<Vec<User>> {
    let mut users = User::with_sign_in_methods(users, &mut *conn).await?;
    let ids: Vec<Uuid> = users.iter().map(|u| u.id).collect();
    let mut locks = limiter::lockouts(conn, limits, &ids).await?;
    for u in &mut users {
        u.lockout = locks.remove(&u.id);
    }
    Ok(users)
}

/// List users, ordered by username. Only administrators can search by email,
/// and other users' email addresses are `null` for non-administrators.
/// `total` counts every match; `is_admin` and `auth_source` filters are for
/// administrators (the admin console).
#[utoipa::path(
    get, path = "/users", tag = "users", operation_id = "listUsers",
    params(UserSearch, PageParams),
    responses((status = 200, body = CountedPage<User>), (status = 401, body = Problem), (status = 403, body = Problem, description = "Admin-only filter used by a non-administrator"), (status = 422, body = Problem))
)]
#[allow(clippy::too_many_lines)]
async fn list_users(
    State(state): State<AppState>,
    user: AuthUser,
    Query(search): Query<UserSearch>,
    Query(page): Query<PageParams>,
) -> ApiResult<Json<CountedPage<User>>> {
    let q = search
        .q
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .map(|q| q.chars().take(MAX_QUERY).collect::<String>());
    if q.as_deref().is_some_and(users::has_nul) {
        return Err(ApiError::invalid("q", "must not contain NUL characters"));
    }
    if !user.is_admin
        && (search.is_admin.is_some() || search.auth_source.is_some() || search.locked.is_some())
    {
        return Err(ApiError::forbidden(
            "filtering by is_admin, auth_source or locked is for administrators",
        ));
    }
    let auth_source = search.auth_source.filter(|s| !s.is_empty());
    if auth_source
        .as_deref()
        .is_some_and(|s| !AUTH_SOURCES.contains(&s))
    {
        return Err(ApiError::invalid(
            "auth_source",
            format!("must be one of {}", AUTH_SOURCES.join(", ")),
        ));
    }
    let after: Option<(String, Uuid)> = page.after()?;
    if after.as_ref().is_some_and(|(name, _)| users::has_nul(name)) {
        return Err(ApiError::invalid("cursor", "malformed cursor"));
    }
    // Names and addresses are encrypted, so `q` is matched in the application
    // (`users::directory`), which also gives the order: the database filters,
    // pages and counts the ids it is handed. An address match is itself
    // information, so only administrators match on addresses.
    let snapshot = state
        .directory
        .snapshot(&state.db, &state.config.secret_key)
        .await?;
    let matches = q.as_deref().map(|q| {
        let mut ids = snapshot.ids_matching_names(q);
        if user.is_admin {
            ids.extend(snapshot.ids_matching_email(q));
        }
        ids
    });
    let limits = state.config.login_limits;
    let f = FilterArgs {
        matches,
        is_active: search.is_active,
        is_admin: search.is_admin,
        auth_source,
        locked: search.locked,
        window: limiter::window_secs(&limits),
        per_user: i64::from(limits.per_user),
        per_account: i64::from(limits.per_account),
    };
    let filter = user_filter();
    let position = after
        .as_ref()
        .map_or(0, |(name, id)| snapshot.position_after_username(name, *id));
    // Who is locked out is a question for the database; everything else the
    // directory knows (and orders), so the database is only asked about the
    // one page, never about every id.
    let locked: Option<std::collections::HashSet<Uuid>> = if f.locked.is_some() {
        let ids: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT users.id FROM users WHERE {}",
            limiter::locked_condition("users.id", "$1", "$2", "$3")
        )))
        .bind(f.window)
        .bind(f.per_user)
        .bind(f.per_account)
        .fetch_all(&state.db)
        .await?;
        Some(ids.into_iter().collect())
    } else {
        None
    };
    let wanted_ids: Option<std::collections::HashSet<&Uuid>> =
        f.matches.as_ref().map(|m| m.iter().collect());
    let wanted = usize::try_from(page.limit()).unwrap_or(usize::MAX) + 1;
    let (mut total, mut candidates) = (0_i64, Vec::new());
    for (n, p) in snapshot.people().iter().enumerate() {
        let passes = wanted_ids.as_ref().is_none_or(|m| m.contains(&p.id))
            && f.is_active.is_none_or(|v| v == p.is_active)
            && f.is_admin.is_none_or(|v| v == p.is_admin)
            && f.auth_source
                .as_deref()
                .is_none_or(|v| v == p.auth_source())
            && match (f.locked, &locked) {
                (Some(want), Some(set)) => want == set.contains(&p.id),
                _ => true,
            };
        if passes {
            total += 1;
            if n >= position {
                candidates.push(p.id);
            }
        }
    }
    // The database re-checks the filters on the page (the directory may be a
    // minute behind a change) and returns the rows in the directory's order.
    // Candidates it drops are made up from the next ones, so a stale directory
    // never ends a listing early.
    let rechecked = FilterArgs { matches: None, ..f };
    let mut rows: Vec<users::UserRow> = Vec::with_capacity(wanted);
    for chunk in candidates.chunks(wanted) {
        let found: Vec<users::UserRow> = bind_filter!(
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT {} FROM users JOIN unnest($9::uuid[]) WITH ORDINALITY AS o(oid, ord) ON o.oid = users.id
                  WHERE {filter}
                  ORDER BY o.ord
                  LIMIT $10",
                user_columns!().replace("id,", "users.id,")
            ))),
            rechecked
        )
        .bind(chunk)
        .bind(i64::try_from(wanted - rows.len()).unwrap_or(i64::MAX))
        .fetch_all(&state.db)
        .await?;
        rows.extend(found);
        if rows.len() >= wanted {
            break;
        }
    }
    let key = &state.config.secret_key;
    let mut page = Page::from_rows(
        rows.into_iter().map(|r| r.visible_to(&user, key)).collect(),
        page.limit(),
        |u: &User| (u.username.to_lowercase(), u.id),
    );
    if user.is_admin {
        page.items = {
            let mut conn = state.db.acquire().await?;
            with_admin_extras(&mut conn, page.items, &state.config.login_limits).await?
        };
    }
    Ok(Json(CountedPage::new(page, total)))
}

/// Get a user by id or username.
#[utoipa::path(
    get, path = "/users/{id}", tag = "users", operation_id = "getUser",
    params(("id" = String, Path, description = "User id or username")),
    responses((status = 200, body = User), (status = 401, body = Problem), (status = 404, body = Problem))
)]
async fn get_user(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
) -> ApiResult<Json<User>> {
    let mut found = users::get_by_key(&state.db, &state.config.secret_key, &key)
        .await?
        .visible_to(&user, &state.config.secret_key);
    if user.is_admin {
        let mut conn = state.db.acquire().await?;
        found = admin_view(&mut conn, found, &state.config.login_limits).await?;
    }
    Ok(Json(found))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateUser {
    pub username: String,
    pub email: Option<String>,
    /// Defaults to the username.
    pub display_name: Option<String>,
    /// Omit to have a strong password generated and returned once.
    pub password: Option<String>,
    #[serde(default)]
    pub is_admin: bool,
    /// Require a password change at the first sign-on. Defaults to `true`
    /// for generated passwords and `false` for chosen ones.
    pub must_change_password: Option<bool>,
}

/// A user plus a password generated for them (returned once, if any).
#[derive(Debug, Serialize, ToSchema)]
pub struct UserWithPassword {
    #[serde(flatten)]
    pub user: User,
    /// Present only when the server generated the password. Shown once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generated_password: Option<String>,
}

/// Create a local user. Admin only.
#[utoipa::path(
    post, path = "/users", tag = "users", operation_id = "createUser",
    request_body = CreateUser,
    responses(
        (status = 201, body = UserWithPassword),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 422, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn create_user(
    State(state): State<AppState>,
    admin: AdminUser,
    slot: Slot,
    JsonBody(req): JsonBody<CreateUser>,
) -> ApiResult<(StatusCode, Json<UserWithPassword>)> {
    let username = req.username.trim().to_owned();
    let email = users::normalize_email(req.email);
    NewUser::validate(
        &username,
        email.as_deref(),
        req.display_name.as_deref(),
        req.password.as_deref(),
    )?;
    let password = users::choose_password(admin.hashes(), req.password);
    let password = slot.after(password).await?;
    let mut tx = state.db.begin().await?;
    let user = NewUser {
        username,
        email,
        display_name: req.display_name,
        password_hash: password.hash,
        is_admin: req.is_admin,
        must_change_password: req
            .must_change_password
            .unwrap_or(password.generated.is_some()),
    }
    .insert(&mut *tx, &state.config.secret_key)
    .await?;
    users::directory::announce_users(&mut *tx, &[user.id]).await?;
    audit::record(
        &mut *tx,
        admin.actor().entry(
            "user.create",
            "user",
            &user.id,
            json!({ "is_admin": user.is_admin }),
        ),
    )
    .await?;
    // The same admin view as GET /users/{id}.
    let user = admin_view(&mut tx, user, &state.config.login_limits).await?;
    tx.commit().await?;
    state.directory.changed_users(&[user.id]);
    Ok((
        StatusCode::CREATED,
        Json(UserWithPassword {
            user,
            generated_password: password.generated,
        }),
    ))
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateUser {
    pub display_name: Option<String>,
    #[serde(default, deserialize_with = "crate::api::serde_util::double_option")]
    #[schema(value_type = Option<String>)]
    pub email: Option<Option<String>>,
    #[serde(default, deserialize_with = "crate::api::serde_util::double_option")]
    #[schema(value_type = Option<String>)]
    pub avatar_url: Option<Option<String>>,
    pub is_admin: Option<bool>,
    /// `false` deactivates the account and signs out all of its sessions.
    pub is_active: Option<bool>,
    /// Require (or stop requiring) a password change at the next password
    /// sign-on.
    pub must_change_password: Option<bool>,
}

/// Update a user. Admin only. The last active administrator cannot be
/// demoted or deactivated (409).
#[utoipa::path(
    patch, path = "/users/{id}", tag = "users", operation_id = "updateUser",
    params(("id" = Uuid, Path, description = "User id")),
    request_body = UpdateUser,
    responses(
        (status = 200, body = User),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem),
        (status = 409, body = Problem, description = "Would leave no active administrator"),
        (status = 422, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn update_user(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<Uuid>,
    JsonBody(req): JsonBody<UpdateUser>,
) -> ApiResult<Json<User>> {
    let changes = UserChanges {
        display_name: req.display_name,
        email: req.email,
        avatar_url: req.avatar_url,
        is_admin: req.is_admin,
        is_active: req.is_active,
        must_change_password: req.must_change_password,
    }
    .normalized()?;
    let mut tx = state.db.begin().await?;
    // Lock every active admin row first: concurrent demotions serialise here,
    // so two admins cannot demote each other into an admin-less instance.
    let admins = crate::sso::guards::lock_admins(&mut tx, Some(id)).await?;
    let before = users::get(&mut *tx, &state.config.secret_key, id).await?;
    let loses_admin = changes.is_admin == Some(false) || changes.is_active == Some(false);
    if loses_admin && admins == [id] {
        return Err(ApiError::conflict(
            "this is the last active administrator; promote another user first",
        ));
    }
    let mut data = changes.audit_data(&state.config.secret_key, &before);
    // Before the change: a new administrator may see more notifications, and
    // what a trigger locks for that comes after sessions and tokens.
    if before.is_active && changes.is_active == Some(false) {
        // Kill every credential: sessions are deleted, tokens revoked (not
        // merely inert), so reactivation does not resurrect them.
        data["sessions_revoked"] = json!(session::destroy_all_for_user(&mut *tx, id).await?);
        data["tokens_revoked"] = json!(users::revoke_all_tokens(&mut tx, id).await?);
        users::announce_revocation(&mut tx, &state.events, id, "token.revoked").await?;
    }
    let after = changes
        .apply(&mut *tx, &state.config.secret_key, id)
        .await?;
    // Names, address and the account's state all feed the directory.
    users::directory::announce_users(&mut *tx, &[id]).await?;
    if before.is_active != after.is_active {
        let mut writer = spaces::Writer {
            conn: &mut tx,
            events: &state.events,
            secret: &state.config.secret_key,
        };
        spaces::store::owner_changed(&mut writer, id).await?;
    }
    if !before.is_active && after.is_active {
        data["login_attempts_cleared"] = json!(limiter::clear_account(&mut *tx, id).await?);
    }
    audit::record(
        &mut *tx,
        admin.actor().entry("user.update", "user", &id, data),
    )
    .await?;
    let after = admin_view(&mut tx, after, &state.config.login_limits).await?;
    tx.commit().await?;
    state.directory.changed_users(&[id]);
    Ok(Json(after))
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ResetPassword {
    /// Omit to have a strong password generated and returned once.
    pub new_password: Option<String>,
    /// Require a password change at the next sign-on. Defaults to `true`
    /// for generated passwords and `false` for chosen ones.
    pub must_change_password: Option<bool>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ResetPasswordResult {
    /// Present only when the server generated the password. Shown once.
    pub generated_password: Option<String>,
    pub sessions_revoked: u64,
    pub tokens_revoked: u64,
    /// Whether they must choose a new password at their next password sign-on.
    pub must_change_password: bool,
}

/// Set a user's password. Admin only. Signs out all of the user's sessions,
/// revokes all of their API tokens and clears their failed-login lockout.
/// The body is optional; without `new_password` one is generated.
#[utoipa::path(
    post, path = "/users/{id}/reset-password", tag = "users", operation_id = "resetUserPassword",
    params(("id" = Uuid, Path, description = "User id")),
    request_body(content = Option<ResetPassword>),
    responses(
        (status = 200, body = ResetPasswordResult),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem),
        (status = 409, body = Problem, description = "SSO account without a local password"),
        (status = 422, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn reset_password(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<Uuid>,
    slot: Slot,
    body: Option<JsonBody<ResetPassword>>,
) -> ApiResult<Json<ResetPasswordResult>> {
    let req = body.map(|JsonBody(b)| b).unwrap_or_default();
    if let Some(p) = &req.new_password {
        let errs = users::password_errors(p);
        if !errs.is_empty() {
            return Err(ApiError::Validation(
                [("new_password".to_owned(), errs)].into(),
            ));
        }
    }
    let target = users::get(&state.db, &state.config.secret_key, id).await?;
    if target.auth_source != "local" {
        return Err(ApiError::conflict(format!(
            "this account signs on through {} and has no local password",
            target.auth_source
        )));
    }
    let password = users::choose_password(admin.hashes(), req.new_password);
    let password = slot.after(password).await?;
    let must_change = req
        .must_change_password
        .unwrap_or(password.generated.is_some());
    let mut tx = state.db.begin().await?;
    sqlx::query(
        "UPDATE users SET password_hash = $2, must_change_password = $3, updated_at = now()
          WHERE id = $1",
    )
    .bind(id)
    .bind(&password.hash)
    .bind(must_change)
    .execute(&mut *tx)
    .await?;
    let sessions_revoked = session::destroy_all_for_user(&mut *tx, id).await?;
    let tokens_revoked = users::revoke_all_tokens(&mut tx, id).await?;
    users::announce_revocation(&mut tx, &state.events, id, "token.revoked").await?;
    let attempts_cleared = limiter::clear_account(&mut *tx, id).await?;
    audit::record(
        &mut *tx,
        admin.actor().entry(
            "user.password_reset",
            "user",
            &id,
            json!({
                "generated": password.generated.is_some(),
                "must_change_password": must_change,
                "sessions_revoked": sessions_revoked,
                "tokens_revoked": tokens_revoked,
                "login_attempts_cleared": attempts_cleared,
            }),
        ),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(ResetPasswordResult {
        generated_password: password.generated,
        sessions_revoked,
        tokens_revoked,
        must_change_password: must_change,
    }))
}

/// Clear a user's failed-login lockout. Admin only.
#[utoipa::path(
    post, path = "/users/{id}/unlock", tag = "users", operation_id = "unlockUser",
    params(("id" = Uuid, Path, description = "User id")),
    responses(
        (status = 204, description = "Failed attempts cleared"),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn unlock_user(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    users::require(&mut *tx, id).await?;
    let cleared = limiter::clear_account(&mut *tx, id).await?;
    audit::record(
        &mut *tx,
        admin.actor().entry(
            "user.unlock",
            "user",
            &id,
            json!({ "login_attempts_cleared": cleared }),
        ),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A user's API tokens, newest first: also expired ones, but not revoked ones.
/// Admin only.
#[utoipa::path(
    get, path = "/admin/users/{id}/tokens", tag = "admin", operation_id = "listUserTokens",
    params(("id" = Uuid, Path, description = "User id"), PageParams),
    responses(
        (status = 200, body = Page<TokenInfo>),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn list_user_tokens(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
    Query(page): Query<PageParams>,
) -> ApiResult<Json<Page<TokenInfo>>> {
    users::require(&state.db, id).await?;
    Ok(Json(
        me::token_page(&state.db, &state.config.secret_key, id, &page).await?,
    ))
}

/// Revoke one of a user's API tokens. Admin only; audited as `token.revoke`.
#[utoipa::path(
    delete, path = "/admin/users/{id}/tokens/{token_id}", tag = "admin", operation_id = "revokeUserToken",
    params(("id" = Uuid, Path, description = "User id"), ("token_id" = Uuid, Path, description = "Token id")),
    responses(
        (status = 204),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn revoke_user_token(
    State(state): State<AppState>,
    admin: AdminUser,
    Path((id, token_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    let token = me::lock_token(&mut tx, &state.config.secret_key, id, token_id).await?;
    me::finish_revoke(
        &mut tx,
        &state.events,
        id,
        admin.actor(),
        token_id,
        &token.name,
        "admin",
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A project a user belongs to, with their role in it.
#[derive(Debug, Serialize, ToSchema, sqlx::FromRow)]
pub struct UserProject {
    pub id: Uuid,
    pub key: String,
    pub name: String,
    /// `viewer`, `member` or `admin`.
    pub role: String,
    pub is_archived: bool,
}

/// The projects a user is a member of, by key. Admin only.
#[utoipa::path(
    get, path = "/admin/users/{id}/projects", tag = "admin", operation_id = "listUserProjects",
    params(("id" = Uuid, Path, description = "User id"), PageParams),
    responses(
        (status = 200, body = Page<UserProject>),
        (status = 401, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem),
    ),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn list_user_projects(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<Uuid>,
    Query(page): Query<PageParams>,
) -> ApiResult<Json<Page<UserProject>>> {
    users::require(&state.db, id).await?;
    let after: Option<String> = page.after()?;
    if after.as_deref().is_some_and(users::has_nul) {
        return Err(ApiError::invalid("cursor", "malformed cursor"));
    }
    let rows: Vec<UserProject> = sqlx::query_as(
        "SELECT p.id, p.key, p.name, m.role, p.is_archived
           FROM project_members m JOIN projects p ON p.id = m.project_id
          WHERE m.user_id = $1 AND p.kind = 'team' AND ($2::text IS NULL OR p.key > $2)
          ORDER BY p.key LIMIT $3",
    )
    .bind(id)
    .bind(after)
    .bind(i64::from(page.limit()) + 1)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(Page::from_rows(rows, page.limit(), |p| p.key.clone())))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_users, create_user))
        .routes(routes!(get_user, update_user))
        .routes(routes!(reset_password))
        .routes(routes!(unlock_user))
        .routes(routes!(list_user_tokens))
        .routes(routes!(revoke_user_token))
        .routes(routes!(list_user_projects))
}
