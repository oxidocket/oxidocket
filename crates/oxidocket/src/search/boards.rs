//! OQL scopes of agile boards: the search feature's
//! [`agile::filter::OqlEvaluator`](crate::agile::filter::OqlEvaluator).
//!
//! A board's OQL is evaluated like any search, as the viewer: compiled with
//! the cost budget, restricted to the board's project *and* the viewer's
//! visible projects (with the same confidentiality guards), run under the
//! search timeout, and counted against the viewer's search slots (its own
//! allowance, so a board never competes with the viewer's searches).

use std::sync::Arc;

use chrono::Utc;
use futures_util::future::BoxFuture;
use sqlx::PgPool;
use uuid::Uuid;

use super::{
    error::SearchError,
    guard::{self, Class},
    issues::{bind_all, from_clause},
    oql::compile::{self, Ctx, Param},
};
use crate::{
    agile::filter::{OqlEvaluator, register_oql_evaluator},
    error::{ApiError, ApiResult},
};

/// The most issues a board scope may match.
pub const MAX_BOARD_ISSUES: i64 = 10_000;

/// The search feature's board-scope evaluator.
pub struct BoardOql;

impl OqlEvaluator for BoardOql {
    fn matching<'a>(
        &'a self,
        db: &'a PgPool,
        user_id: Uuid,
        project_id: Uuid,
        oql: &'a str,
    ) -> BoxFuture<'a, ApiResult<Vec<Uuid>>> {
        Box::pin(matching(db.clone(), user_id, project_id, oql.to_owned()))
    }
}

/// Register [`BoardOql`] with agile (once per process; later calls do nothing).
pub fn install() -> bool {
    register_oql_evaluator(Arc::new(BoardOql))
}

/// Ids of `project_id`'s issues matching `oql`, as `user_id` sees them (none
/// if they cannot see the project). OQL errors are 422s on `filter_oql`.
pub async fn matching(
    db: PgPool,
    user_id: Uuid,
    project_id: Uuid,
    oql: String,
) -> ApiResult<Vec<Uuid>> {
    let ctx = Ctx {
        user_id,
        now: Utc::now(),
    };
    let (plan, mut sql) = compile::check(&oql, &ctx)
        .map_err(SearchError::oql)
        .map_err(on_field)?;
    let pool = db.clone();
    guard::run(&pool, user_id, Class::Board, async move {
        let mut tx = guard::timed(&db).await?;
        let scope = guard::scope(&mut tx, user_id).await?;
        if !scope.projects.contains(&project_id) {
            return Ok(Vec::new());
        }
        let visible = sql.visible(vec![project_id]);
        let filter = sql.resolve(plan.predicate.as_deref().unwrap_or("true"));
        let from = from_clause(&filter);
        let condition = guard::visible_first(&visible, &filter, scope.restricted);
        let limit = sql.bind(Param::Int(MAX_BOARD_ISSUES));
        let text = scope.sql(&format!(
            "SELECT i.id {from} WHERE {condition} LIMIT {limit}"
        ));
        let ids: Vec<Uuid> = bind_all(sqlx::query(sqlx::AssertSqlSafe(text)), &sql.params)
            .try_map(|row: sqlx::postgres::PgRow| sqlx::Row::try_get(&row, 0))
            .fetch_all(&mut *tx)
            .await
            .map_err(guard::db_error)?;
        tx.commit().await?;
        Ok(ids)
    })
    .await
    .map_err(on_field)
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
