//! The shared user resolver (`users::resolve`): references to exactly one active
//! user, and fuzzy search, with the email rules of the directory.
#![allow(clippy::unwrap_used, clippy::assert_is_empty, clippy::match_same_arms)]

mod common;

use common::{TestApp, TestUser};
use oxidocket::{
    auth::{AuthUser, Credential},
    error::ApiError,
    users::resolve::{Directory, MAX_CANDIDATES, MAX_MATCHES},
};
use sqlx::PgPool;
use uuid::Uuid;

fn viewer(user: &TestUser, is_admin: bool) -> AuthUser {
    AuthUser {
        id: user.id,
        username: user.username.clone(),
        display_name: user.username.clone(),
        is_admin,
        credential: Credential::ApiToken,
        scopes: Vec::new(),
    }
}

fn dir(app: &TestApp) -> Directory<'_> {
    Directory {
        db: app.db(),
        emails: &app.state.emails,
        key: &app.state.config.secret_key,
    }
}

async fn name(app: &TestApp, u: &TestUser, display: &str) {
    sqlx::query("UPDATE users SET display_name = $2 WHERE id = $1")
        .bind(u.id)
        .bind(display)
        .execute(app.db())
        .await
        .unwrap();
}

fn message(err: &ApiError, field: &str) -> String {
    match err {
        ApiError::Validation(map) => map.get(field).expect("field error").join(" "),
        other => panic!("expected a validation error, got {other:?}"),
    }
}

/// alice (Alice Smith), alicia (Alicia Jones), bob (Bob Brown), and an admin.
async fn people(app: &TestApp) -> (TestUser, TestUser, TestUser, TestUser) {
    let alice = app.user("alice").await;
    let alicia = app.user("alicia").await;
    let bob = app.user("bob").await;
    let root = app.admin("root").await;
    name(app, &alice, "Alice Smith").await;
    name(app, &alicia, "Alicia Jones").await;
    name(app, &bob, "Bob Brown").await;
    (alice, alicia, bob, root)
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn exact_references_resolve(pool: PgPool) {
    let app = TestApp::new(pool);
    let (alice, _alicia, bob, _root) = people(&app).await;
    let me = viewer(&bob, false);
    let d = dir(&app);
    // id, username (any case), exact display name (any case), exact email.
    assert_eq!(
        d.resolve(&me, &alice.id.to_string(), true, "assignee")
            .await
            .unwrap(),
        alice.id
    );
    assert_eq!(
        d.resolve(&me, "ALICE", true, "assignee").await.unwrap(),
        alice.id
    );
    assert_eq!(
        d.resolve(&me, "alice smith", true, "assignee")
            .await
            .unwrap(),
        alice.id
    );
    assert_eq!(
        d.resolve(&me, "Alice@Example.com", true, "assignee")
            .await
            .unwrap(),
        alice.id
    );
    // The exact username wins over fragments of other people's names
    // ("alice" is also inside "alicia"? no, but "alici" is not a username).
    assert_eq!(
        d.resolve(&me, "alicia", true, "assignee").await.unwrap(),
        d.resolve(&me, "Alicia Jones", true, "assignee")
            .await
            .unwrap()
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_unique_fragment_resolves_and_an_ambiguous_one_lists_candidates(pool: PgPool) {
    let app = TestApp::new(pool);
    let (alice, _alicia, bob, _root) = people(&app).await;
    let me = viewer(&bob, false);
    let d = dir(&app);
    // "smith" is only in Alice's display name; "brown" only in Bob's.
    assert_eq!(
        d.resolve(&me, "smith", true, "assignee").await.unwrap(),
        alice.id
    );
    // "ali" is in alice and alicia: ambiguous, with both listed as
    // username and display name only (never an email), and nobody resolved.
    let err = d.resolve(&me, "ali", true, "assignee").await.unwrap_err();
    let msg = message(&err, "assignee");
    assert!(msg.contains("alice (Alice Smith)"), "{msg}");
    assert!(msg.contains("alicia (Alicia Jones)"), "{msg}");
    assert!(!msg.contains('@'), "{msg}");
    assert!(!msg.contains("bob"), "{msg}");
    // None at all.
    let err = d.resolve(&me, "zzz", true, "assignee").await.unwrap_err();
    assert!(
        message(&err, "assignee").contains("no active user"),
        "{err:?}"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn exact_beats_fragment_and_candidates_are_capped(pool: PgPool) {
    let app = TestApp::new(pool);
    let me_user = app.user("viewer").await;
    let me = viewer(&me_user, false);
    let ann = app.user("ann").await;
    for i in 0..12 {
        app.user(&format!("joanna{i:02}")).await;
    }
    let d = dir(&app);
    // "ann" is exactly one username and a fragment of twelve others.
    assert_eq!(d.resolve(&me, "ann", true, "u").await.unwrap(), ann.id);
    // "anna": twelve matches: a capped list, saying there are more.
    let msg = message(&d.resolve(&me, "anna", true, "u").await.unwrap_err(), "u");
    assert_eq!(msg.matches("joanna").count(), MAX_CANDIDATES, "{msg}");
    assert!(msg.contains("more"), "{msg}");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn inactive_users_never_resolve(pool: PgPool) {
    let app = TestApp::new(pool);
    let (alice, _a, bob, _r) = people(&app).await;
    sqlx::query("UPDATE users SET is_active = false WHERE id = $1")
        .bind(alice.id)
        .execute(app.db())
        .await
        .unwrap();
    let me = viewer(&bob, false);
    let d = dir(&app);
    for reference in [
        alice.id.to_string(),
        "alice".to_owned(),
        "smith".to_owned(),
        "alice@example.com".to_owned(),
    ] {
        assert!(
            d.resolve(&me, &reference, true, "assignee").await.is_err(),
            "{reference}"
        );
    }
    assert!(d.find(&me, "smith", true).await.unwrap().users.is_empty());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn without_the_search_right_only_ids_and_usernames_resolve(pool: PgPool) {
    let app = TestApp::new(pool);
    let (alice, _a, bob, _r) = people(&app).await;
    let me = viewer(&bob, false);
    let d = dir(&app);
    assert_eq!(
        d.resolve(&me, "alice", false, "assignee").await.unwrap(),
        alice.id
    );
    assert_eq!(
        d.resolve(&me, &alice.id.to_string(), false, "assignee")
            .await
            .unwrap(),
        alice.id
    );
    // Not by display name, fragment or email: that would be a user search.
    for reference in ["Alice Smith", "smith", "ali", "alice@example.com"] {
        assert!(
            d.resolve(&me, reference, false, "assignee").await.is_err(),
            "{reference}"
        );
    }
    // And no fuzzy search either.
    assert!(d.find(&me, "ali", false).await.is_err());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn email_fragments_are_for_administrators_only(pool: PgPool) {
    let app = TestApp::new(pool);
    let (alice, alicia, bob, root) = people(&app).await;
    app.set_email(alice.id, Some("a.smith@corp.example")).await;
    app.set_email(alicia.id, Some("alicia@other.example")).await;
    let d = dir(&app);
    let admin = viewer(&root, true);
    let plain = viewer(&bob, false);

    // An administrator finds people by any part of an address.
    let ids = |found: oxidocket::users::resolve::Found| -> Vec<Uuid> {
        found.users.iter().map(|u| u.id).collect()
    };
    assert_eq!(
        ids(d.find(&admin, "@corp.", true).await.unwrap()),
        [alice.id]
    );
    assert_eq!(
        d.resolve(&admin, "smith@corp", true, "assignee")
            .await
            .unwrap(),
        alice.id
    );
    // The same fragments find nobody for anyone else: no oracle for addresses.
    assert!(
        d.find(&plain, "@corp.", true)
            .await
            .unwrap()
            .users
            .is_empty()
    );
    assert!(
        d.resolve(&plain, "smith@corp", true, "assignee")
            .await
            .is_err()
    );
    // Not even a fragment that is also a person's whole local part.
    assert!(
        d.find(&plain, "a.smith@", true)
            .await
            .unwrap()
            .users
            .is_empty()
    );
    // The full address is an exact match for anyone with the search right.
    assert_eq!(
        d.resolve(&plain, "A.Smith@Corp.Example", true, "assignee")
            .await
            .unwrap(),
        alice.id
    );
    // Fragments of names still work for everyone.
    assert_eq!(
        ids(d.find(&plain, "smith", true).await.unwrap()),
        [alice.id]
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn emails_are_shown_only_where_the_directory_rules_allow(pool: PgPool) {
    let app = TestApp::new(pool);
    let (alice, _a, bob, root) = people(&app).await;
    let d = dir(&app);
    let shown = |found: &oxidocket::users::resolve::Found| -> Vec<Option<String>> {
        found.users.iter().map(|u| u.email.clone()).collect()
    };
    // A plain user sees no one's address but their own.
    let found = d.find(&viewer(&bob, false), "ali", true).await.unwrap();
    assert_eq!(found.users.len(), 2);
    assert!(shown(&found).iter().all(Option::is_none));
    let found = d.find(&viewer(&bob, false), "bob", true).await.unwrap();
    assert_eq!(shown(&found), [Some("bob@example.com".to_owned())]);
    // An administrator sees them.
    let found = d.find(&viewer(&root, true), "alice", true).await.unwrap();
    assert_eq!(found.users[0].id, alice.id);
    assert_eq!(shown(&found), [Some("alice@example.com".to_owned())]);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn minimum_length_cap_and_literal_wildcards(pool: PgPool) {
    let app = TestApp::new(pool);
    let (_alice, _a, bob, _r) = people(&app).await;
    let me = viewer(&bob, false);
    let d = dir(&app);
    for q in ["", " ", "a", " a "] {
        let err = d.find(&me, q, true).await.unwrap_err();
        assert!(
            message(&err, "query").contains("at least 2"),
            "{q:?}: {err:?}"
        );
    }
    assert!(d.resolve(&me, "a", true, "assignee").await.is_err());
    assert!(d.find(&me, &"x".repeat(201), true).await.is_err());
    assert!(d.find(&me, "al\0", true).await.is_err());
    // `%` and `_` are ordinary characters, not wildcards.
    assert!(d.find(&me, "%%", true).await.unwrap().users.is_empty());
    assert!(d.find(&me, "a_i", true).await.unwrap().users.is_empty());

    for i in 0..(MAX_MATCHES + 3) {
        app.user(&format!("crowd{i:02}")).await;
    }
    let found = d.find(&me, "crowd", true).await.unwrap();
    assert_eq!(found.users.len(), MAX_MATCHES);
    assert!(found.more);
    let found = d.find(&me, "crowd0", true).await.unwrap();
    assert_eq!(found.users.len(), 10);
    assert!(!found.more);
}

/// Two users that both match as an identifier (a username that is another
/// user's id) are ambiguous: the exact tier must not hand the choice to a
/// weaker one, such as a display name.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn two_identifier_matches_are_ambiguous(pool: PgPool) {
    let app = TestApp::new(pool);
    let (alice, _a, bob, root) = people(&app).await;
    let me = viewer(&bob, false);
    // Straight into the table: the username rules would refuse this.
    sqlx::query("UPDATE users SET username = $2 WHERE id = $1")
        .bind(bob.id)
        .bind(alice.id.to_string())
        .execute(app.db())
        .await
        .unwrap();
    // A third user whose display name is that same text: a weaker match.
    name(&app, &root, &alice.id.to_string()).await;
    let err = dir(&app)
        .resolve(&me, &alice.id.to_string(), true, "assignee")
        .await
        .unwrap_err();
    let msg = message(&err, "assignee");
    assert!(msg.contains("matches several users"), "{msg}");
    assert!(
        msg.contains("alice") && msg.contains("Bob Brown") && !msg.contains("root"),
        "{msg}"
    );
}
