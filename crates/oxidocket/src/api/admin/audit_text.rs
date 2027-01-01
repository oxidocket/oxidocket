// SPDX-License-Identifier: MPL-2.0

//! Human sentences for audit log entries ("alice deactivated bob",
//! "alice created the board “Roadmap” in WR"). Pure: the caller resolves
//! names (actor, the user an entry is about, the target, the project).

use serde_json::{Map, Value};
use uuid::Uuid;

use super::jobs::kind_label;
use crate::{
    audit::{IN_SPACES, VIA_FIELD, VIA_MASTER_KEY},
    users::UserRef,
};

/// Everything a sentence may mention, already resolved to display text.
pub struct Context<'a> {
    /// The actor's username, `None` when it was no (known) user.
    pub actor: Option<&'a str>,
    /// Username of the user the entry is about, if any.
    pub subject: Option<&'a str>,
    /// The actor acted on their own account.
    pub about_self: bool,
    pub action: &'a str,
    pub target_type: &'a str,
    /// The target's current (or recorded) name; `None` when unknown or deleted.
    pub target: Option<&'a str>,
    /// Key of the project the entry belongs to, or [`whose_space`].
    pub project: Option<&'a str>,
    pub data: &'a Value,
}

/// A personal project by its owner at the time of the entry (`owner_id`, and
/// `owner` unless that account is deleted). Not by its name, which may be
/// another person's by now.
pub fn whose_space(owner_id: Option<Uuid>, owner: Option<&UserRef>, actor: Option<Uuid>) -> String {
    match (owner_id, owner) {
        (None, _) => "a personal project without an owner".into(),
        (id, _) if id == actor => "their personal project".into(),
        (_, Some(owner)) => format!("{}'s personal project", owner.username),
        (_, None) => "the personal project of a deleted account".into(),
    }
}

/// Instance setting keys as people say them.
fn setting(key: &str) -> &str {
    match key {
        "instance_name" => "name",
        "logo_url" => "logo",
        "default_theme" => "default theme",
        "signup" => "sign-up",
        "default_project_visibility" => "new project visibility",
        "session_ttl_hours" => "session length",
        "max_token_lifetime_days" => "maximum API token lifetime",
        "personal_spaces_enabled" => "personal projects",
        "public_access_enabled" => "access without signing on",
        "max_attachment_mib" => "largest attachment",
        "max_project_attachments_mib" => "attachment space per project",
        "office_previews_enabled" => "office previews",
        "unsafe_previews_enabled" => "previews of spreadsheets and old formats",
        "maintenance" => "maintenance mode",
        other => other,
    }
}

/// Profile fields as people say them.
fn profile_field(key: &str) -> &str {
    match key {
        "display_name" => "display name",
        "avatar_url" => "avatar",
        other => other,
    }
}

/// "a and b", "a, b and c".
fn and_list(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

/// The noun for a target type, for actions this release doesn't know.
fn noun(target_type: &str) -> &'static str {
    match target_type {
        "project" => "project",
        "space" => "personal project",
        "board" => "board",
        "sprint" => "sprint",
        "saved_filter" => "filter",
        "api_token" => "API token",
        "auth_provider" => "sign-on provider",
        "issue" | "comment" => "issue",
        "issue_type" => "issue type",
        "workflow" => "status",
        "user" => "account",
        "invitation" => "invitation",
        _ => "item",
    }
}

/// "a board", "an issue".
fn a(noun: &str) -> String {
    if noun.starts_with(['a', 'e', 'i', 'o', 'u', 'A', 'E', 'I', 'O', 'U']) {
        format!("an {noun}")
    } else {
        format!("a {noun}")
    }
}

/// “name”, with quotes inside the name turned to single ones so the outer
/// pair still reads as one.
fn quoted(name: &str) -> String {
    let inner = name.replace('“', "‘").replace('”', "’");
    format!("“{inner}”")
}

/// "the board “Roadmap”", or "a board" when the name is unknown (deleted).
fn the(noun: &str, name: Option<&str>) -> String {
    match name {
        Some(n) => format!("the {noun} {}", quoted(n)),
        None => a(noun),
    }
}

fn changes(data: &Value) -> Option<&Map<String, Value>> {
    data.get("changes")
        .and_then(Value::as_object)
        .filter(|c| !c.is_empty())
}

/// `user.update`: deactivations, admin rights and profile edits each get their own words.
fn user_update(c: &Context<'_>, user: &str) -> String {
    let Some(ch) = changes(c.data) else {
        return format!("updated {user}");
    };
    let mut parts = Vec::new();
    match ch.get("is_active").and_then(Value::as_bool) {
        Some(false) => parts.push(format!("deactivated {user}")),
        Some(true) => parts.push(format!("reactivated {user}")),
        None => {}
    }
    match ch.get("is_admin").and_then(Value::as_bool) {
        Some(true) => parts.push(format!("made {user} an administrator")),
        Some(false) => parts.push(format!("removed {user}'s administrator access")),
        None => {}
    }
    let fields: Vec<&str> = ch
        .keys()
        .filter(|k| !matches!(k.as_str(), "is_active" | "is_admin"))
        .map(|k| profile_field(k))
        .collect();
    if !fields.is_empty() {
        let whose = if c.about_self {
            "their".to_owned()
        } else {
            format!("{user}'s")
        };
        parts.push(format!("changed {whose} {}", and_list(&fields)));
    }
    parts.join(" and ")
}

fn settings_update(data: &Value) -> String {
    let keys: Vec<&str> = changes(data)
        .map(|ch| ch.keys().map(|k| setting(k)).collect())
        .unwrap_or_default();
    let mut parts = Vec::new();
    if !keys.is_empty() {
        parts.push(format!("changed the instance {}", and_list(&keys)));
    }
    parts.extend(data.get("existing_tokens").map(existing_tokens));
    if parts.is_empty() {
        "changed instance settings".into()
    } else {
        parts.join(" and ")
    }
}

fn space_update(data: &Value) -> String {
    let visibility = changes(data).and_then(|c| c.get("visibility")?.get("after")?.as_str());
    let renamed = changes(data).is_some_and(|c| c.contains_key("name"));
    let (first, it) = if renamed {
        ("renamed their personal project and ", "it")
    } else {
        ("", "their personal project")
    };
    match visibility {
        Some("internal") => format!("{first}let everyone read {it}"),
        Some(_) => format!("{first}made {it} private"),
        None if renamed => "renamed their personal project".into(),
        None => "changed their personal project".into(),
    }
}

/// What an administrator did to the tokens over the maximum lifetime.
fn existing_tokens(done: &Value) -> String {
    let n = done.get("tokens_changed").and_then(Value::as_i64);
    let tokens = match n.unwrap_or_default() {
        1 => "1 API token".to_owned(),
        n => format!("{n} API tokens"),
    };
    match done.get("action").and_then(Value::as_str) {
        Some("expire_now") => format!("expired {tokens} over the maximum lifetime"),
        Some("grace") => {
            let days = done.get("days").and_then(Value::as_i64).unwrap_or_default();
            let days = if days == 1 {
                "1 day".to_owned()
            } else {
                format!("{days} days")
            };
            format!("gave {tokens} over the maximum lifetime a grace period of {days}")
        }
        _ => "kept the API tokens over the maximum lifetime".into(),
    }
}

/// Phrases about the account an entry is about (`user`).
fn about_user(c: &Context<'_>, user: &str) -> Option<String> {
    Some(match c.action {
        "auth.login_failed" => format!("failed to sign on as {user}"),
        "user.create" => format!("created the account {user}"),
        "user.update" => user_update(c, user),
        "user.admin_granted" => format!("made {user} an administrator"),
        "user.admin_revoked" => format!("removed {user}'s administrator access"),
        "user.password_reset" => format!("reset {user}'s password"),
        "user.unlock" => format!("unlocked sign-on for {user}"),
        "user.sessions_revoke" if c.about_self => "signed out everywhere".into(),
        "user.sessions_revoke" => format!("signed {user} out everywhere"),
        "user.sso_linked" => format!("linked {user} to a single sign-on identity"),
        "user.sso_unlinked" => format!("unlinked {user}'s single sign-on identity"),
        "user.sso_provisioned" => format!("got an account for {user} through single sign-on"),
        "session.revoke" => format!("signed {user} out of one session"),
        _ => return None,
    })
}

/// Phrases about project content (`project` is the project's key).
fn about_project(c: &Context<'_>, user: &str) -> Option<String> {
    let t = |noun: &str| the(noun, c.target);
    let project = c.project.unwrap_or("a project");
    let role = c.data.get("role").and_then(Value::as_str);
    // Set only when it is a personal space.
    let other_side = |way: &str| {
        let other = c.data.get("other_side").and_then(Value::as_str);
        other.map_or_else(String::new, |o| format!("{way}{o}"))
    };
    Some(match c.action {
        "project.create" => format!("created {}", t("project")),
        "project.update" => format!("changed {}", t("project")),
        "project.archive" => format!("archived {}", t("project")),
        "project.unarchive" => format!("restored {}", t("project")),
        "project.import" => format!("imported {}", t("project")),
        "project.member_added" => match role {
            Some(r) => format!("added {user} to {project} as {}", a(r)),
            None => format!("added {user} to {project}"),
        },
        "project.member_updated" => match role {
            Some(r) => format!("made {user} {} in {project}", a(r)),
            None => format!("changed {user}'s role in {project}"),
        },
        "project.member_removed" => format!("removed {user} from {project}"),
        "issue.delete" => format!("deleted {}", t("issue")),
        "attachment.delete" => format!("deleted a file from {project}"),
        "comment.moderate_update" => {
            format!("edited someone else's comment on {}", t("issue"))
        }
        "comment.moderate_delete" => {
            format!("deleted someone else's comment on {}", t("issue"))
        }
        "status.created" => format!("added {} to {project}", t("status")),
        "status.updated" => format!("changed {} in {project}", t("status")),
        "status.deleted" => format!("deleted {} from {project}", t("status")),
        "workflow.updated" => format!("changed the workflow of {project}"),
        "issue_type.created" => format!("added {} to {project}", t("issue type")),
        "issue_type.updated" => format!("changed {} in {project}", t("issue type")),
        "issue_type.deleted" => format!("deleted {} from {project}", t("issue type")),
        "board.create" => format!("created {} in {project}", t("board")),
        "board.update" => format!("changed {}", t("board")),
        "board.columns" => format!("changed the columns of {}", t("board")),
        "board.delete" => format!("deleted {}", t("board")),
        "board.wip_override" => {
            format!("moved a card past a WIP limit on {}", t("board"))
        }
        "page.delete" => format!("moved {} in {project} to the trash", t("page")),
        "page.restore" => format!("restored {} in {project} from the trash", t("page")),
        "page.delete_permanent" => {
            format!("permanently deleted {} from {project}", t("page"))
        }
        "page.purge" => {
            format!(
                "deleted {} from {project} after its time in the trash",
                t("page")
            )
        }
        "page.move_out" => format!("moved {} out of {project}{}", t("page"), other_side(" to ")),
        "page.move_in" => format!("moved {} into {project}{}", t("page"), other_side(" from ")),
        "space.create" => "created their personal project".into(),
        "space.update" => space_update(c.data),
        "space.import" => format!("imported {project}"),
        "space.open" => format!("opened {project} for an hour"),
        "space.reassign" => format!("gave {project} to {user}"),
        "sprint.create" => format!("created {} in {project}", t("sprint")),
        "sprint.update" => format!("changed {}", t("sprint")),
        "sprint.start" => format!("started {}", t("sprint")),
        "sprint.complete" => format!("completed {}", t("sprint")),
        "sprint.delete" => format!("deleted {}", t("sprint")),
        _ => return None,
    })
}

/// Phrases about the actor's own things and the instance.
fn about_instance(c: &Context<'_>) -> Option<String> {
    let t = |noun: &str| the(noun, c.target);
    let job = c.data.get("kind").and_then(Value::as_str).map_or_else(
        || "a job".to_owned(),
        |k| format!("the job {}", quoted(kind_label(k))),
    );
    Some(match c.action {
        "auth.login" => "signed on".into(),
        "auth.logout" => "signed out".into(),
        "auth.session_revoke" => "signed out one of their other sessions".into(),
        "auth.sso_refused" => "was refused sign-on through single sign-on".into(),
        "user.signup" if c.data.get("invitation_id").is_some() => "accepted an invitation".into(),
        "user.signup" => "signed up".into(),
        "invitation.create" => "invited someone by email".into(),
        "invitation.resend" => "sent an invitation again".into(),
        "invitation.revoke" => "revoked an invitation".into(),
        "user.password_change" => "changed their password".into(),
        "user.password_change_failed" => "entered a wrong current password".into(),
        "token.create" => format!("created {}", t("API token")),
        "token.update" => format!("changed when {} expires", t("API token")),
        "token.revoke" => format!("revoked {}", t("API token")),
        "token.revoke_all" => "revoked all their API tokens".into(),
        "instance.settings_update" => settings_update(c.data),
        "auth_settings.update" => {
            match c.data.get("local_login_enabled").and_then(Value::as_bool) {
                Some(true) => "turned password sign-on on".into(),
                Some(false) => "turned password sign-on off".into(),
                None => "changed sign-on settings".into(),
            }
        }
        "auth_provider.create" => format!("added {}", t("sign-on provider")),
        "auth_provider.update" => format!("changed {}", t("sign-on provider")),
        "auth_provider.delete" => format!("deleted {}", t("sign-on provider")),
        "email.update" => "changed the email settings".into(),
        "email.delete" => "removed the email settings".into(),
        "email.test" => match c.data.get("ok").and_then(Value::as_bool) {
            Some(false) => "tried to send a test email".into(),
            _ => "sent a test email".into(),
        },
        "audit.export" => "exported the audit log".into(),
        "job.retry" => format!("retried {job}"),
        "pi.find" => "looked up an email address".into(),
        "pi.erase" => {
            let n = |data: &Value, k: &str| data[k].as_u64().unwrap_or(0);
            format!(
                "erased an email address ({} stored value(s) in free text, {} invitation(s))",
                n(c.data, "erased") + n(&c.data[IN_SPACES], "erased"),
                n(c.data, "invitations")
            )
        }
        "job.cancel" => format!("cancelled {job}"),
        "filter.create" => format!("saved {}", t("filter")),
        "filter.update" => format!("changed {}", t("filter")),
        "filter.delete" => format!("deleted {}", t("filter")),
        "import.upload" => "uploaded an archive to import".into(),
        "import.start" => "started importing an archive".into(),
        "import.apply" => "imported an archive".into(),
        "import.delete" => "discarded an uploaded archive".into(),
        "export.request" => "started an export".into(),
        "export.download" => "downloaded an export".into(),
        _ => return None,
    })
}

/// Who did it when no user is known.
fn no_user(data: &Value) -> &'static str {
    if data.get(VIA_FIELD).and_then(Value::as_str) == Some(VIA_MASTER_KEY) {
        "The master admin API key"
    } else {
        "Someone"
    }
}

/// The full sentence: who, then what.
pub fn summarize(c: &Context<'_>) -> String {
    let user = c.subject.unwrap_or("an unknown account");
    let what = about_user(c, user)
        .or_else(|| about_project(c, user))
        .or_else(|| about_instance(c))
        // A newer release's action this one doesn't know yet.
        .unwrap_or_else(|| {
            format!(
                "did {} on {}",
                quoted(c.action),
                the(noun(c.target_type), c.target)
            )
        });
    format!("{} {what}", c.actor.unwrap_or_else(|| no_user(c.data)))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn say(
        actor: Option<&str>,
        subject: Option<&str>,
        action: &str,
        target: Option<&str>,
        project: Option<&str>,
        data: &Value,
    ) -> String {
        let target_type = match action.split('.').next().unwrap_or("") {
            "token" => "api_token",
            "filter" => "saved_filter",
            other => other,
        };
        summarize(&Context {
            actor,
            subject,
            about_self: actor.is_some() && actor == subject,
            action,
            target_type,
            target,
            project,
            data,
        })
    }

    #[test]
    fn deactivation_and_reactivation_read_differently() {
        let (admin, jane) = (Some("admin"), Some("jane.doe"));
        let off = json!({"changes": {"is_active": false}});
        let on = json!({"changes": {"is_active": true}});
        assert_eq!(
            say(admin, jane, "user.update", None, None, &off),
            "admin deactivated jane.doe"
        );
        assert_eq!(
            say(admin, jane, "user.update", None, None, &on),
            "admin reactivated jane.doe"
        );
        let both = json!({"changes": {"is_admin": true, "display_name": "J"}});
        assert_eq!(
            say(admin, jane, "user.update", None, None, &both),
            "admin made jane.doe an administrator and changed jane.doe's display name"
        );
        let own = json!({"changes": {"display_name": "A", "email": "a@x"}});
        assert_eq!(
            say(
                Some("alice"),
                Some("alice"),
                "user.update",
                None,
                None,
                &own
            ),
            "alice changed their display name and email"
        );
    }

    #[test]
    fn work_and_agile_actions_are_sentences_with_names() {
        let none = json!({});
        let admin = Some("admin");
        assert_eq!(
            say(
                admin,
                None,
                "board.create",
                Some("Roadmap"),
                Some("WR"),
                &none
            ),
            "admin created the board “Roadmap” in WR"
        );
        assert_eq!(
            say(
                admin,
                Some("jane.doe"),
                "project.member_added",
                None,
                Some("WR"),
                &json!({"role": "member"})
            ),
            "admin added jane.doe to WR as a member"
        );
        assert_eq!(
            say(
                admin,
                Some("jane.doe"),
                "project.member_updated",
                None,
                Some("WR"),
                &json!({"role": "admin"})
            ),
            "admin made jane.doe an admin in WR"
        );
        // A name with its own quotes keeps the outer ones readable.
        assert_eq!(
            say(
                admin,
                None,
                "sprint.start",
                Some("Q1 “Launch”"),
                None,
                &none
            ),
            "admin started the sprint “Q1 ‘Launch’”"
        );
        assert_eq!(
            say(
                admin,
                None,
                "project.create",
                Some("Website Relaunch (WR)"),
                None,
                &none
            ),
            "admin created the project “Website Relaunch (WR)”"
        );
        assert_eq!(
            say(admin, None, "token.create", Some("CI"), None, &none),
            "admin created the API token “CI”"
        );
    }

    #[test]
    fn deleted_targets_fall_back_to_their_kind() {
        let none = json!({});
        assert_eq!(
            say(Some("admin"), None, "board.delete", None, Some("WR"), &none),
            "admin deleted a board"
        );
        assert_eq!(
            say(Some("admin"), None, "issue.delete", None, Some("WR"), &none),
            "admin deleted an issue"
        );
        assert_eq!(
            say(
                Some("admin"),
                None,
                "attachment.delete",
                None,
                Some("WR"),
                &none
            ),
            "admin deleted a file from WR"
        );
    }

    #[test]
    fn settings_jobs_and_sign_in_read_naturally() {
        let root = Some("root");
        assert_eq!(
            say(
                root,
                None,
                "instance.settings_update",
                None,
                None,
                &json!({"changes": {"instance_name": {}, "signup": {}}})
            ),
            "root changed the instance name and sign-up"
        );
        let tokens = |changes: Value, done: Value| {
            let data = json!({ "changes": changes, "existing_tokens": done });
            say(root, None, "instance.settings_update", None, None, &data)
        };
        assert_eq!(
            tokens(
                json!({"max_token_lifetime_days": {}}),
                json!({"action": "grace", "days": 30, "tokens_changed": 1})
            ),
            "root changed the instance maximum API token lifetime and gave 1 API token over the \
             maximum lifetime a grace period of 30 days"
        );
        assert_eq!(
            tokens(json!({}), json!({"action": "keep", "tokens_changed": 0})),
            "root kept the API tokens over the maximum lifetime"
        );
        assert_eq!(
            say(
                root,
                None,
                "job.cancel",
                None,
                None,
                &json!({"kind": "portability.cleanup"})
            ),
            "root cancelled the job “Clean up expired archives”"
        );
        assert_eq!(
            say(
                root,
                None,
                "job.retry",
                None,
                None,
                &json!({"kind": "portability.export"})
            ),
            "root retried the job “Export”"
        );
        assert_eq!(
            say(
                root,
                None,
                "auth_settings.update",
                None,
                None,
                &json!({"local_login_enabled": false})
            ),
            "root turned password sign-on off"
        );
        assert_eq!(
            say(root, None, "email.update", None, None, &json!({})),
            "root changed the email settings"
        );
        assert_eq!(
            say(root, None, "email.test", None, None, &json!({"ok": false})),
            "root tried to send a test email"
        );
        assert_eq!(
            say(
                None,
                Some("bob"),
                "auth.login_failed",
                None,
                None,
                &json!({})
            ),
            "Someone failed to sign on as bob"
        );
        assert_eq!(
            say(None, None, "auth.login_failed", None, None, &json!({})),
            "Someone failed to sign on as an unknown account"
        );
    }

    #[test]
    fn changes_by_the_master_key_say_so() {
        let data = json!({"changes": {"is_admin": true}, "via": "master_key"});
        assert_eq!(
            say(None, Some("jane.doe"), "user.update", None, None, &data),
            "The master admin API key made jane.doe an administrator"
        );
        // Accounts from the command line are not the key's doing.
        let cli = json!({"is_admin": true, "via": "cli"});
        assert_eq!(
            say(None, Some("root"), "user.create", None, None, &cli),
            "Someone created the account root"
        );
    }

    #[test]
    fn unknown_actions_still_read_as_a_sentence() {
        assert_eq!(
            say(Some("alice"), None, "widget.frob", None, None, &json!({})),
            "alice did “widget.frob” on an item"
        );
    }
}
