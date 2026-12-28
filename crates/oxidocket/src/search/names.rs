// SPDX-License-Identifier: MPL-2.0

//! Warnings for names that match nothing: a project, status or issue type
//! named in a query that none of the caller's projects has (a typo, or a
//! status renamed since a filter was saved). The query is still valid and
//! runs; it just cannot match through that condition, which would otherwise
//! look like an honest "no results".
//!
//! A project without tickets counts as known: the caller can see it.
//! Names are compared only with the caller's visible projects, so a name
//! that exists only in a project they cannot see reads exactly like one that
//! does not exist: nothing about hidden projects leaks.

use std::collections::HashSet;

use sqlx::PgConnection;

use super::{
    guard::Scope,
    oql::{
        OqlError,
        compile::{NameKind, NameRef},
    },
};
use crate::error::ApiResult;

/// Warnings, in query order, for the names in `names` that no project in
/// `scope` has.
pub async fn unknown(
    conn: &mut PgConnection,
    scope: &Scope,
    names: &[NameRef],
) -> ApiResult<Vec<OqlError>> {
    let found = found(conn, scope, names).await?;
    Ok(warnings(names, &found))
}

/// The `(kind, name)` pairs of some names that a project has.
#[derive(Debug, Default)]
pub struct Found(HashSet<(String, String)>);

impl Found {
    fn has(&self, n: &NameRef) -> bool {
        self.0
            .contains(&(n.kind.as_str().to_owned(), n.value.clone()))
    }
}

/// Which of `names` some project in `scope` has.
pub async fn found(conn: &mut PgConnection, scope: &Scope, names: &[NameRef]) -> ApiResult<Found> {
    if names.is_empty() {
        return Ok(Found::default());
    }
    let (kinds, values): (Vec<&str>, Vec<&str>) = names
        .iter()
        .map(|n| (n.kind.as_str(), n.value.as_str()))
        .unzip();
    let found: Vec<(String, String)> = sqlx::query_as(
        "SELECT DISTINCT q.k, q.v FROM unnest($2::text[], $3::text[]) AS q(k, v)
          WHERE (q.k = 'project' AND EXISTS (
                   SELECT 1 FROM projects p
                    WHERE p.id = ANY($4) AND (p.key = upper(q.v) OR lower(p.name) = lower(q.v))))
             OR (q.k = 'status' AND EXISTS (
                   SELECT 1 FROM statuses s
                    WHERE s.project_id = ANY($1) AND lower(s.name) = lower(q.v)))
             OR (q.k = 'type' AND EXISTS (
                   SELECT 1 FROM issue_types t
                    WHERE t.project_id = ANY($1) AND lower(t.name) = lower(q.v)))",
    )
    .bind(&scope.projects)
    .bind(&kinds)
    .bind(&values)
    .bind(&scope.all_projects)
    .fetch_all(&mut *conn)
    .await?;
    Ok(Found(found.into_iter().collect()))
}

/// Warnings for the names in `names` not in `found` (from [`found`]).
pub fn warnings(names: &[NameRef], found: &Found) -> Vec<OqlError> {
    names
        .iter()
        .filter(|n| !found.has(n))
        .map(warning)
        .collect()
}

fn warning(n: &NameRef) -> OqlError {
    let what = match n.kind {
        NameKind::Project => "project",
        NameKind::Status => "status",
        NameKind::IssueType => "issue type",
    };
    OqlError::new(
        format!(
            "no {what} named `{}` in the projects you can see, so this never matches it",
            n.value
        ),
        n.position,
        n.length,
    )
    .hint("check the spelling, or whether it was renamed")
}
