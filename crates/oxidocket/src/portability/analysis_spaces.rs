// SPDX-License-Identifier: MPL-2.0

//! What [`Analyzer`] checks about personal spaces.
//!
//! A sealed one is opened and checked like any other data, by an analyzer of its
//! own. But whoever imports an instance may not read it, so nothing that is
//! found in it is reported: only that the space cannot be used.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    LIMITS,
    analysis::{Analyzer, Finding},
    codec::At,
    format::{MemberRecord, ScopeKind, SealedSpaceRecord, SpaceRecord, UserRecord},
    sealed::{Opener, key_id, person_digest},
};
use crate::auth::authz::ProjectRole;

/// Why a space of a full-instance archive cannot be restored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceProblem {
    /// Sealed with the key of another instance.
    OtherKey,
    /// It does not open, or holds what it cannot.
    Damaged,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpaceSummary {
    pub id: Uuid,
    pub owner_id: Option<Uuid>,
    /// Not of a space with a problem.
    pub record: Option<SpaceRecord>,
    /// The people it is shared with.
    pub members: Vec<Uuid>,
    /// Of a sealed one: how those who can read it signed on (a digest).
    pub sign_ons: HashMap<Uuid, String>,
    /// In the trash or not.
    pub pages: u64,
    pub attachment_bytes: i64,
    pub problem: Option<SpaceProblem>,
}

struct Reading {
    opener: Opener,
    space_id: Uuid,
    owner_id: Option<Uuid>,
    /// `None` once there is a problem.
    contents: Option<Box<Analyzer>>,
    problem: Option<SpaceProblem>,
}

#[derive(Default)]
pub(super) struct Sealed {
    /// The digests of the accounts in the archive.
    people: HashMap<Uuid, String>,
    reading: Option<Reading>,
    last: Option<Uuid>,
    /// Records of the spaces before the one that is being read.
    remembered: u64,
}

impl Sealed {
    pub fn note(&mut self, u: &UserRecord) {
        self.people.insert(u.id, person_digest(u));
    }
}

impl Analyzer {
    pub(super) fn space(&mut self, at: At, s: SpaceRecord) {
        let rec = "personal project";
        self.unique_id(at, rec, s.id);
        self.user_ref(at, rec, "owner_id", s.owner_id);
        if !self.spaces.is_empty() {
            self.error(Finding::at(
                "duplicate_record",
                at,
                rec,
                None,
                "only one personal project is allowed",
            ));
        }
        self.project_keys.insert(s.id, rec.to_owned());
        self.spaces.push(SpaceSummary {
            id: s.id,
            owner_id: s.owner_id,
            record: Some(s),
            members: Vec::new(),
            sign_ons: HashMap::new(),
            pages: 0,
            attachment_bytes: 0,
            problem: None,
        });
    }

    /// Nobody but its owner manages a space.
    pub(super) fn space_member(&mut self, at: At, rec: &str, m: &MemberRecord) {
        let Some(space) = self.spaces.iter_mut().find(|s| s.id == m.project_id) else {
            return;
        };
        space.members.push(m.user_id);
        if m.role == ProjectRole::Admin {
            self.error(Finding::at(
                "invalid_field",
                at,
                rec,
                Some("role"),
                "must be member or viewer in a personal project",
            ));
        }
    }

    pub(super) fn sealed_space(&mut self, b: &SealedSpaceRecord) {
        let same = |r: &Reading| r.space_id == b.space_id;
        if !self.sealed.reading.as_ref().is_some_and(same) {
            self.finish_sealed();
            let theirs = self.manifest.as_ref().and_then(|m| m.spaces_key.clone());
            let problem = if theirs != Some(key_id(&self.key)) {
                Some(SpaceProblem::OtherKey)
            } else if self.sealed.last.is_some_and(|last| last >= b.space_id) {
                Some(SpaceProblem::Damaged)
            } else {
                None
            };
            self.sealed.last = self.sealed.last.max(Some(b.space_id));
            let contents = || Box::new(Self::new(ScopeKind::Space, &self.key));
            self.sealed.reading = Some(Reading {
                opener: Opener::new(&self.key, b),
                space_id: b.space_id,
                owner_id: b.owner_id,
                contents: problem.is_none().then(contents),
                problem,
            });
        }
        let sealed = &mut self.sealed;
        let Some(reading) = sealed.reading.as_mut() else {
            return;
        };
        let Some(contents) = reading.contents.as_mut() else {
            return;
        };
        // Lent for as long as it takes: there can be many.
        std::mem::swap(&mut contents.user_ids, &mut self.user_ids);
        // No id is in a space and elsewhere: it could not be written twice.
        std::mem::swap(&mut contents.ids, &mut self.ids);
        let opened = reading.opener.open(b, &sealed.people, &mut |at, record| {
            super::format::check_scope(ScopeKind::Space, at.file(), at.line, &record)?;
            contents.check(at, record);
            Ok(())
        });
        std::mem::swap(&mut contents.user_ids, &mut self.user_ids);
        std::mem::swap(&mut contents.ids, &mut self.ids);
        if opened.is_err() || !contents.errors.is_empty() {
            let why = contents_problem(contents);
            reading.fail(&why);
        }
        let most = LIMITS.max_records;
        if sealed.remembered + sealed.reading.as_ref().map_or(0, |r| r.opener.remembered) > most {
            if let Some(reading) = sealed.reading.as_mut() {
                reading.fail("too many records");
            }
            self.error(Finding::new(
                "too_many_records",
                format!(
                    "the personal projects have more than {most} records (OXIDOCKET_IMPORT_MAX_RECORDS)"
                ),
            ));
        }
    }

    /// The last block of a space was read: can it be used?
    pub(super) fn finish_sealed(&mut self) {
        let Some(mut reading) = self.sealed.reading.take() else {
            return;
        };
        self.sealed.remembered += reading.opener.remembered;
        let mut summary = None;
        if let Some(mut contents) = reading.contents.take() {
            contents.check_tree();
            contents.finish_pages();
            contents.finish_files();
            let mut space = contents.spaces.pop().filter(|s| {
                (s.id, s.owner_id) == (reading.space_id, reading.owner_id)
                    && reading.opener.is_complete()
                    && contents.errors.is_empty()
            });
            if space.is_none() {
                reading.fail(&contents_problem(&contents));
            }
            if let Some(space) = &mut space {
                space.sign_ons = std::mem::take(&mut reading.opener.sign_ons);
            }
            summary = space;
        }
        self.spaces.push(summary.unwrap_or(SpaceSummary {
            id: reading.space_id,
            owner_id: reading.owner_id,
            record: None,
            members: Vec::new(),
            sign_ons: HashMap::new(),
            pages: 0,
            attachment_bytes: 0,
            problem: reading.problem.or(Some(SpaceProblem::Damaged)),
        }));
    }
}

/// For the log: what kind of problem, not where or with what.
fn contents_problem(contents: &Analyzer) -> String {
    let codes: Vec<&str> = contents.errors.iter().map(|e| e.code.as_str()).collect();
    match codes.first() {
        Some(first) => format!("{first} ({} problems)", codes.len()),
        None => "it does not open, or is not complete".to_owned(),
    }
}

impl Reading {
    fn fail(&mut self, why: &str) {
        tracing::warn!(space = %self.space_id, why, "a personal project in an archive cannot be used");
        self.contents = None;
        self.problem = Some(SpaceProblem::Damaged);
    }
}
