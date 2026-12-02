//! OQL scopes of agile boards: the search feature's
//! [`agile::filter::OqlEvaluator`](crate::agile::filter::OqlEvaluator).
//!
//! * **Views** ([`matching`]): a board's OQL is evaluated like any search, as
//!   the viewer: compiled with the cost budget, restricted to the board's
//!   project *and* the viewer's visible projects (with the same
//!   confidentiality guards), run under the search timeout, and counted
//!   against the viewer's search slots (their own allowance). At most
//!   [`MAX_OQL_ISSUES`] + 1 ids are returned, in project rank order, so agile
//!   can say the scope was truncated.
//! * **Hard WIP limits** ([`matching_for_wip`]): evaluated for no viewer, on
//!   the board's project only, through the caller's connection (which holds
//!   the project lock), under a stricter budget and timeout
//!   ([`HARD_WIP_MAX_COST`], [`HARD_WIP_TIMEOUT_MS`]; set in a savepoint, so
//!   the caller's transaction keeps its own settings). With
//!   proposed values, the changing issue is judged *as it will be*.
//! * **Saving a board** ([`inspect`]): the OQL must compile within the budget;
//!   whether it depends on the viewer (`me()`) decides if hard limits allow it.

use std::sync::Arc;

use futures_util::future::BoxFuture;
use sqlx::{Acquire, PgConnection, PgPool};
use uuid::Uuid;

use super::{
    error::SearchError,
    guard::{self, Class},
    issues::{bind_all, from_clause},
    oql::{
        OqlError,
        compile::{self, Ctx, Param, Plan, Sql, USER},
    },
};
use crate::{
    agile::filter::{
        MAX_OQL_ISSUES, OqlEvaluator, OqlInfo, People, WipScope, priority_name,
        register_oql_evaluator,
    },
    crypto::SecretKey,
    error::{ApiError, ApiResult},
    users::directory::Snapshot,
    work::hooks::ProposedValues,
};

/// OQL of boards with hard WIP limits runs under the project lock on every
/// issue change, so it gets a quarter of the search budget...
pub const HARD_WIP_MAX_COST: u32 = compile::MAX_COST / 4;
/// ...and this long to run (a too slow filter makes changes fail with
/// `wip_check_unavailable` instead of holding the lock).
pub const HARD_WIP_TIMEOUT_MS: u64 = 300;

/// The search feature's board-scope evaluator.
pub struct BoardOql;

impl OqlEvaluator for BoardOql {
    fn matching<'a>(
        &'a self,
        db: &'a PgPool,
        people: People<'a>,
        user_id: Uuid,
        project_id: Uuid,
        oql: &'a str,
    ) -> BoxFuture<'a, ApiResult<Vec<Uuid>>> {
        Box::pin(matching(db, people, user_id, project_id, oql.to_owned()))
    }

    fn inspect(&self, oql: &str) -> ApiResult<OqlInfo> {
        inspect(oql).map_err(|e| on_field(SearchError::oql(e)))
    }

    fn matching_for_wip<'a>(
        &'a self,
        conn: &'a mut PgConnection,
        secret: &'a SecretKey,
        project_id: Uuid,
        oql: &'a str,
        scope: WipScope<'a>,
    ) -> BoxFuture<'a, ApiResult<Option<Vec<Uuid>>>> {
        Box::pin(async move {
            matching_for_wip(conn, secret, project_id, oql, scope)
                .await
                .map(Some)
        })
    }
}

/// Register [`BoardOql`] with agile (once per process; later calls do nothing).
pub fn install() -> bool {
    register_oql_evaluator(Arc::new(BoardOql))
}

/// Compile for no particular caller.
fn compile_unattended(oql: &str) -> Result<(Plan, Sql), OqlError> {
    // Never run: a throwaway key will do.
    compile::check(oql, &Ctx::new(Uuid::nil(), &SecretKey::from_bytes([0; 32])))
}

/// Whether `oql` compiles within the budget, and whether it depends on the
/// viewer (it refers to the caller, as `me()` does).
pub fn inspect(oql: &str) -> Result<OqlInfo, OqlError> {
    let (plan, _) = compile_unattended(oql)?;
    Ok(OqlInfo {
        viewer_dependent: plan.predicate.as_deref().is_some_and(|p| p.contains(USER)),
        cost: plan.cost,
        hard_wip_budget: HARD_WIP_MAX_COST,
        related_fields: plan
            .related_fields
            .iter()
            .map(|f| (*f).to_owned())
            .collect(),
    })
}

/// Ids of `project_id`'s issues matching `oql`, as `user_id` sees them (none
/// if they cannot see the project); up to [`MAX_OQL_ISSUES`] + 1 in project
/// rank order. OQL errors are 422s on `filter_oql`.
pub async fn matching(
    db: &PgPool,
    people: People<'_>,
    user_id: Uuid,
    project_id: Uuid,
    oql: String,
) -> ApiResult<Vec<Uuid>> {
    let mut ctx = Ctx::new(user_id, people.key);
    let mut compiled = compile::check(&oql, &ctx)
        .map_err(SearchError::oql)
        .map_err(on_field)?;
    if compiled.0.needs_people {
        // Names are encrypted: match them in the per-pod directory.
        ctx = ctx.with_people(people.snapshot(db).await?);
        compiled = compile::check(&oql, &ctx)
            .map_err(SearchError::oql)
            .map_err(on_field)?;
    }
    let (plan, mut sql) = compiled;
    let db = db.clone();
    let pool = db.clone();
    guard::run(&pool, user_id, Class::Board, async move {
        let mut tx = guard::timed(&db).await?;
        let scope = guard::scope(&mut tx, user_id).await?;
        if !scope.projects.contains(&project_id) {
            return Ok(Vec::new());
        }
        let visible = sql.visible(vec![project_id]);
        let text = scope.sql(&statement(
            &plan,
            &mut sql,
            &visible,
            scope.restricted,
            None,
            None,
        ));
        let ids = fetch_ids(&mut tx, text, &sql).await?;
        tx.commit().await?;
        Ok(ids)
    })
    .await
    .map_err(on_field)
}

/// How long a hard-WIP check keeps the directory it read (see
/// [`wip_people`]).
const WIP_PEOPLE_TTL: std::time::Duration = std::time::Duration::from_secs(5);

type WipPeople = Option<(String, std::time::Instant, std::sync::Arc<Snapshot>)>;
static WIP_PEOPLE: std::sync::Mutex<WipPeople> = std::sync::Mutex::new(None);

/// The directory of names for a hard-WIP check, read through the checking
/// connection and shared for [`WIP_PEOPLE_TTL`], so a busy project does not
/// decrypt every user on every change. Scoped to this database and key.
async fn wip_people(
    conn: &mut PgConnection,
    secret: &SecretKey,
) -> ApiResult<std::sync::Arc<Snapshot>> {
    let database: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&mut *conn)
        .await?;
    let scope = format!(
        "{database}:{}",
        hex::encode(secret.mac("wip-people.v1", b""))
    );
    if let Ok(held) = WIP_PEOPLE.lock()
        && let Some((held_scope, at, snapshot)) = held.as_ref()
        && *held_scope == scope
        && at.elapsed() < WIP_PEOPLE_TTL
    {
        return Ok(snapshot.clone());
    }
    let snapshot = std::sync::Arc::new(crate::users::directory::load_snapshot(conn, secret).await?);
    if let Ok(mut held) = WIP_PEOPLE.lock() {
        *held = Some((scope, std::time::Instant::now(), snapshot.clone()));
    }
    Ok(snapshot)
}

/// The board's issues for WIP limits: `project_id`'s issues in `scope`
/// matching `oql` for no viewer, read through `conn`.
pub async fn matching_for_wip(
    conn: &mut PgConnection,
    secret: &SecretKey,
    project_id: Uuid,
    oql: &str,
    scope: WipScope<'_>,
) -> ApiResult<Vec<Uuid>> {
    let mut ctx = Ctx::new(Uuid::nil(), secret);
    let mut compiled = compile::check(oql, &ctx)
        .map_err(SearchError::oql)
        .map_err(on_field)?;
    if compiled.0.needs_people {
        // A person named in the filter: the directory of names is read (and
        // kept for a few seconds) because a check under the project lock has
        // no pod directory at hand.
        ctx = ctx.with_people(wip_people(conn, secret).await?);
        compiled = compile::check(oql, &ctx)
            .map_err(SearchError::oql)
            .map_err(on_field)?;
    }
    let (plan, mut sql) = compiled;
    if plan.cost > HARD_WIP_MAX_COST {
        return Err(ApiError::invalid(
            "filter_oql",
            format!(
                "costs {} (hard WIP limits allow {HARD_WIP_MAX_COST})",
                plan.cost
            ),
        ));
    }
    let visible = sql.visible(vec![project_id]);
    let (overlay, only) = match scope {
        WipScope::Proposed(p) => (Some(overlay(&mut sql, project_id, p)), None),
        WipScope::Issue(id) => (None, Some(format!("i.id = {}", sql.bind(Param::Uuid(id))))),
        WipScope::Statuses(ids) => (
            None,
            Some(format!(
                "i.status_id = ANY({})",
                sql.bind(Param::UuidArray(ids.to_vec()))
            )),
        ),
    };
    let text = statement(
        &plan,
        &mut sql,
        &visible,
        false,
        overlay.as_deref(),
        only.as_deref(),
    );
    // A savepoint, so the timeout ends with it and the caller's transaction
    // (and its project lock) carries on untouched.
    let mut sp = conn.begin().await?;
    sqlx::query("SELECT set_config('statement_timeout', $1, true)")
        .bind(
            HARD_WIP_TIMEOUT_MS
                .min(guard::settings().timeout_ms)
                .to_string(),
        )
        .execute(&mut *sp)
        .await?;
    let ids = fetch_ids(&mut sp, text, &sql).await;
    sp.rollback().await?;
    ids
}

/// `SELECT i.id ... ORDER BY i.rank, i.id LIMIT max + 1` over the compiled
/// filter; `issues` replaces the issues table (an overlay) when given.
fn statement(
    plan: &Plan,
    sql: &mut Sql,
    visible: &str,
    restricted: bool,
    issues: Option<&str>,
    only: Option<&str>,
) -> String {
    let filter = sql.resolve(plan.predicate.as_deref().unwrap_or("true"));
    // Content conditions stay behind the narrowing (status or id) as well.
    let visible = match only {
        Some(only) => format!("{visible} AND {only}"),
        None => visible.to_owned(),
    };
    let visible = visible.as_str();
    let mut from = from_clause(&filter);
    if let Some(table) = issues {
        from = from.replacen("FROM issues i", &format!("FROM ({table}) i"), 1);
    }
    let condition = guard::visible_first(visible, &filter, restricted);
    let limit = sql.bind(Param::Int(
        i64::try_from(MAX_OQL_ISSUES).unwrap_or(i64::MAX) + 1,
    ));
    format!("SELECT i.id {from} WHERE {condition} ORDER BY i.rank, i.id LIMIT {limit}")
}

/// The one issue `p` as it will be: its stored row with the proposed values
/// (status, type, priority, assignee, labels, parent), or, for an issue
/// being created, a row of just those values (its other fields blank).
fn overlay(sql: &mut Sql, project_id: Uuid, p: &ProposedValues) -> String {
    let id = sql.bind(Param::Uuid(p.issue_id));
    let project = sql.bind(Param::Uuid(project_id));
    let status = sql.bind(Param::Uuid(p.status_id));
    let kind = sql.bind(Param::Uuid(p.type_id));
    let priority = sql.bind(Param::Text(priority_name(p.priority).to_owned()));
    let assignee = p
        .assignee_id
        .map_or_else(|| "NULL::uuid".to_owned(), |a| sql.bind(Param::Uuid(a)));
    let parent = p
        .parent_id
        .map_or_else(|| "NULL::uuid".to_owned(), |a| sql.bind(Param::Uuid(a)));
    let labels = sql.bind(Param::TextArray(p.labels.clone()));
    format!(
        "SELECT x.id, x.project_id, x.number, {status} AS status_id, {kind} AS type_id,
                x.summary, x.description, {priority} AS priority, {assignee} AS assignee_id,
                x.reporter_id, {labels} AS labels, x.due_date, x.estimate, {parent} AS parent_id,
                x.rank, x.created_at, x.updated_at, x.resolved_at
           FROM issues x WHERE x.id = {id}
         UNION ALL
         SELECT {id}, {project}, 0::int8, {status}, {kind}, ''::text, ''::text, {priority},
                {assignee}, NULL::uuid, {labels}, NULL::date, NULL::float8, {parent},
                ''::text COLLATE \"C\", now(), now(), NULL::timestamptz
          WHERE NOT EXISTS (SELECT 1 FROM issues x WHERE x.id = {id})"
    )
}

async fn fetch_ids(conn: &mut PgConnection, text: String, sql: &Sql) -> ApiResult<Vec<Uuid>> {
    bind_all(sqlx::query(sqlx::AssertSqlSafe(text)), &sql.params)
        .try_map(|row: sqlx::postgres::PgRow| sqlx::Row::try_get(&row, 0))
        .fetch_all(conn)
        .await
        .map_err(guard::db_error)
}

/// Report search problems on the board's `filter_oql` field.
fn on_field(e: SearchError) -> ApiError {
    match e {
        SearchError::Invalid { errors, .. } => ApiError::Validation(
            errors
                .into_iter()
                .map(|(k, v)| {
                    (
                        if k == "oql" {
                            "filter_oql".to_owned()
                        } else {
                            k
                        },
                        v,
                    )
                })
                .collect(),
        ),
        SearchError::Api(ApiError::Validation(errors)) => {
            on_field(SearchError::Invalid { errors, oql: None })
        }
        SearchError::Api(e) => e,
    }
}
