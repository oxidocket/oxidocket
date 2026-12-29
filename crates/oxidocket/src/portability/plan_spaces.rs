// SPDX-License-Identifier: MPL-2.0

//! Which personal spaces of an archive are imported, and for whom.
//!
//! A space of a full-instance archive goes back to its owner or to nobody: only
//! to the account with the same id. An administrator who maps the owner to
//! someone else, or whose archive holds a space that is here already, gets a
//! warning and not the space. Giving one away is what
//! `POST /admin/spaces/{id}/owner` is for, with its rules and its notice.
//!
//! The same id is the same person if the account was made on this instance,
//! whose ids nobody chooses. One that an import made must also sign on in the way that the
//! space was sealed for: otherwise someone could first import an account with the
//! owner's id and a password that they know, and then the backup.
//!
//! The archive that an owner made of their own space is not sealed, so whoever
//! has it can read it anyway. It goes to the account that its owner is matched
//! with, unless the owner's own account is here, and is shared with nobody:
//! anyone can write such an archive, and share a space in it with themselves.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    analysis::{Analysis, Finding},
    analysis_spaces::{SpaceProblem, SpaceSummary},
    export::imported_accounts,
    format::{ScopeKind, clip},
    plan::{Resolution, UserPlan},
};
use crate::{crypto::SecretKey, error::ApiResult, spaces};

/// A personal project of the archive. Not its name, or what it holds.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SpacePlan {
    /// The username of its owner in the archive. `null`: its owner's account was
    /// deleted.
    pub owner: Option<String>,
    /// `false`: it is left out. A warning says why.
    pub imported: bool,
}

/// What is here already.
struct Here {
    /// Those of the archive's spaces whose id is in use.
    ids: HashSet<Uuid>,
    /// Owner -> their space.
    owners: HashMap<Uuid, Uuid>,
    /// Those of the archive's owners who have an account here, by id.
    accounts: HashSet<Uuid>,
}

async fn here(conn: &mut PgConnection, analysis: &Analysis, res: &Resolution) -> ApiResult<Here> {
    let ids: Vec<Uuid> = analysis.spaces.iter().map(|s| s.id).collect();
    let owners: Vec<Uuid> = analysis.spaces.iter().filter_map(|s| s.owner_id).collect();
    let locals: Vec<Uuid> = owners
        .iter()
        .filter_map(|o| res.users.get(o).copied())
        .collect();
    let taken: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM projects WHERE id = ANY($1)")
        .bind(&ids)
        .fetch_all(&mut *conn)
        .await?;
    let have: Vec<(Uuid, Uuid)> =
        sqlx::query_as("SELECT owner_id, id FROM projects WHERE owner_id = ANY($1)")
            .bind(&locals)
            .fetch_all(&mut *conn)
            .await?;
    let accounts: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM users WHERE id = ANY($1)")
        .bind(&owners)
        .fetch_all(&mut *conn)
        .await?;
    Ok(Here {
        ids: taken.into_iter().collect(),
        owners: have.into_iter().collect(),
        accounts: accounts.into_iter().collect(),
    })
}

pub(super) async fn plan_spaces(
    conn: &mut PgConnection,
    key: &SecretKey,
    analysis: &Analysis,
    users: &[UserPlan],
    res: &mut Resolution,
    errors: &mut Vec<Finding>,
    warnings: &mut Vec<Finding>,
) -> ApiResult<Vec<SpacePlan>> {
    if analysis.spaces.is_empty() {
        return Ok(Vec::new());
    }
    let mut here = here(conn, analysis, res).await?;
    let instance = analysis.manifest.scope.kind == ScopeKind::Instance;
    if instance {
        res.strangers = strangers(conn, key, analysis).await?;
    }
    let named: HashMap<Uuid, &UserPlan> = users.iter().map(|u| (u.archive_id, u)).collect();
    let mut plans = Vec::with_capacity(analysis.spaces.len());
    let mut unshared = false;
    let mut other_key = 0_u64;
    for s in &analysis.spaces {
        let owner = s.owner_id.and_then(|o| named.get(&o).copied());
        let whose = owner.map_or_else(
            || "a personal project without an owner".to_owned(),
            |u| format!("the personal project of {}", clip(&u.username)),
        );
        if s.problem == Some(SpaceProblem::OtherKey) {
            other_key += 1;
            plans.push(SpacePlan {
                owner: owner.map(|u| u.username.clone()),
                imported: false,
            });
            continue;
        }
        let refused = if instance {
            refuse_restore(s, res, &here)
        } else {
            refuse_own(conn, s, res, &here).await?
        };
        let imported = refused.is_none();
        if let Some((code, why)) = refused {
            let finding = Finding::new(code, format!("{whose} {why}"));
            // An archive that claims our key, but was not sealed with it or was
            // changed, is not to be trusted with the rest either.
            if instance && s.problem != Some(SpaceProblem::Damaged) {
                &mut *warnings
            } else {
                &mut *errors
            }
            .push(finding);
        } else {
            let local = s.owner_id.and_then(|o| res.users.get(&o).copied());
            if let Some(local) = local {
                here.owners.insert(local, s.id);
            }
            // Only the owner's own archive can be a copy.
            if here.ids.contains(&s.id) {
                res.remap.insert(s.id);
            }
            res.spaces.insert(s.id);
            let keeps = |m: &&Uuid| res.users.get(*m) == Some(*m) && !res.strangers.contains(*m);
            unshared |= instance && !s.members.iter().all(|m| keeps(&m));
            let name = s
                .record
                .as_ref()
                .map(|r| r.name.as_str())
                .unwrap_or_default();
            if !spaces::import::name_is_free(conn, key, name, local).await? {
                warnings.push(Finding::new(
                    "space_renamed",
                    format!("{whose} gets another name, because its own is not free here"),
                ));
            }
            if !instance {
                warnings.push(Finding::new(
                    "space_unshared",
                    format!("{whose} arrives private and shared with nobody, whatever it was before. Its owner can share it again under \"Sharing and settings\" in the project"),
                ));
            }
            if !instance && owner.is_some_and(UserPlan::is_new_and_inactive) {
                warnings.push(Finding::new(
                    "space_owner_inactive",
                    format!("{whose} goes to a new account that nobody can sign on to yet: activate it, or map its owner to an existing account with user_mapping"),
                ));
            }
        }
        plans.push(SpacePlan {
            owner: owner.map(|u| u.username.clone()),
            imported,
        });
    }
    warnings.extend(other_key_warning(other_key));
    if unshared {
        warnings.push(Finding::new(
            "space_unshared",
            "some people have another account here than in the archive, or one from another import that signs on in another way: personal projects that others shared with them are not shared with them any more. The owner of a personal project can share it again under \"Sharing and settings\" there",
        ));
    }
    Ok(plans)
}

/// The accounts here with the id of someone who can read a sealed space, that an
/// import made, and that are not the ones the space was sealed for.
async fn strangers(
    conn: &mut PgConnection,
    key: &SecretKey,
    analysis: &Analysis,
) -> ApiResult<HashSet<Uuid>> {
    let readers = || analysis.spaces.iter().flat_map(|s| &s.sign_ons);
    let ids: Vec<Uuid> = readers().map(|(id, _)| *id).collect();
    let here = imported_accounts(conn, key, &ids).await?;
    Ok(readers()
        .filter(|(id, sealed)| here.get(id).is_some_and(|here| here != *sealed))
        .map(|(id, _)| *id)
        .collect())
}

/// How many spaces need another key, and what to do about it.
fn other_key_warning(count: u64) -> Option<Finding> {
    let spaces = match count {
        0 => return None,
        1 => "1 personal project is".to_owned(),
        n => format!("{n} personal projects are"),
    };
    let mut finding = Finding::new(
        "space_other_key",
        format!(
            "{spaces} left out: sealed with the secret key of another instance (OXIDOCKET_SECRET_KEY). Import the archive into an instance with the same key, or ask their owners to export them there. Nobody tells the owners"
        ),
    );
    finding.count = Some(count);
    Some(finding)
}

/// Why a space of a full-instance archive is left out.
fn refuse_restore(
    s: &SpaceSummary,
    res: &Resolution,
    here: &Here,
) -> Option<(&'static str, &'static str)> {
    match s.problem {
        Some(SpaceProblem::Damaged) => {
            return Some((
                "space_damaged",
                "does not open with the key that the archive names: it, or the account of someone who can read it, was changed since the export, or something in it is also elsewhere in the archive. Such an archive is not imported at all",
            ));
        }
        // Counted together by the caller.
        Some(SpaceProblem::OtherKey) | None => {}
    }
    if here.ids.contains(&s.id) {
        return Some(("space_exists", "is left out: it is here already"));
    }
    let owner = s.owner_id?;
    if res.users.get(&owner) != Some(&owner) {
        return Some((
            "space_owner_differs",
            "is left out: a personal project goes back to the same account only, and its owner has another one here. Map the owner to \"create\" with user_mapping, or let its owner export it on the old instance, or on a new one restored from this archive. An administrator then has to import that file here, and can read it",
        ));
    }
    if res.strangers.contains(&owner) {
        return Some((
            "space_account_differs",
            "is left out: the account of its owner came from another import, and does not sign on as it did when the project was sealed (password, email address or sign-on identity). Import this archive on an instance without that account, or let its owner export it on the old instance, or on a new one restored from this archive. An administrator then has to import that file here, and can read it",
        ));
    }
    if here.owners.contains_key(&owner) {
        return Some((
            "space_owner_has_one",
            "is left out: its owner has another one here",
        ));
    }
    None
}

/// Why the archive that an owner made of their own space cannot be imported.
async fn refuse_own(
    conn: &mut PgConnection,
    s: &SpaceSummary,
    res: &Resolution,
    here: &Here,
) -> ApiResult<Option<(&'static str, &'static str)>> {
    if !spaces::is_on(conn).await? {
        return Ok(Some((
            "personal_spaces_off",
            "cannot be imported: personal projects are switched off on this instance",
        )));
    }
    let Some(owner) = s.owner_id else {
        return Ok(Some(("space_without_owner", "cannot be imported")));
    };
    let Some(local) = res.users.get(&owner) else {
        // Its owner needs a decision first, which is an error of its own.
        return Ok(Some((
            "space_owner_differs",
            "cannot be imported before it is clear who its owner is here",
        )));
    };
    if here.accounts.contains(&owner) && *local != owner {
        return Ok(Some((
            "space_owner_differs",
            "cannot go to someone else: its owner has an account here",
        )));
    }
    if here.owners.contains_key(local) {
        return Ok(Some((
            "space_owner_has_one",
            "cannot be imported: the account that would get it has a personal project",
        )));
    }
    Ok(None)
}
