// SPDX-License-Identifier: MPL-2.0

//! `crate::pi` against a database: tokenising and interpolating round trip
//! byte for byte, references cannot be forged or moved, owners own their
//! values and editing reuses them, concurrent edits leave nothing behind.
#![allow(clippy::unwrap_used, clippy::too_many_lines, clippy::assert_is_empty)]

mod common;
mod pi_support;
mod scan_support;
mod work_support;

use futures_util::future::join_all;
use oxidocket::{
    crypto::SecretKey,
    pi::{self, Batch, Mode, Owner, Scope, reference},
};
use pi_support::{ADA, BOB};
use serde_json::json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use common::TestApp;

fn key(app: &TestApp) -> &SecretKey {
    &app.state.config.secret_key
}

fn owner(id: Uuid, column: &'static str) -> Owner {
    Owner::new("issues", id, column)
}

async fn tokenise(
    conn: &mut PgConnection,
    app: &TestApp,
    o: &Owner,
    mode: Mode,
    text: &str,
) -> String {
    pi::tokenise(conn, key(app), o, Scope::None, mode, text)
        .await
        .unwrap()
}

async fn interpolate(conn: &mut PgConnection, app: &TestApp, o: &Owner, stored: &str) -> String {
    let mut text = stored.to_owned();
    let mut batch = Batch::new();
    batch.text(o.clone(), &mut text);
    batch.resolve(conn, key(app)).await.unwrap();
    text
}

async fn rows_of(pool: &PgPool, o: &Owner) -> Vec<Uuid> {
    sqlx::query_scalar(
        "SELECT id FROM pi_values WHERE owner_table = $1 AND owner_id = $2 AND owner_column = $3 ORDER BY id",
    )
    .bind(o.table)
    .bind(&o.id)
    .bind(o.column)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// The texts of the detection table, plus text that stresses the escaping:
/// every one must come back byte for byte.
const ROUND_TRIPS: &[&str] = &[
    "",
    "no personal data at all",
    "mail ada@example.com now",
    "Ada@Example.COM",
    "two a@x.org and b@y.net, done",
    "  leading and trailing whitespace ada@example.com \n\t",
    "[write](mailto:ada@example.com)",
    "[ada@example.com](mailto:ada@example.com)",
    "<ada@example.com>",
    "use `ada@example.com` here",
    "```\ncontact: ada@example.com\n```",
    "From: Ada Lovelace <ada@example.com>\nTo: bob@example.org",
    "josé@example.com пользователь@пример.рф ada@bücher.example",
    "git clone git@github.com:org/repo.git",
    "user@host @scope/pkg@1.0.2 pkg@1.0.0-beta ada at example dot com",
    "the same ada@example.com twice: ada@example.com and ADA@example.com",
    "\u{E000}",
    "\u{E000}\u{E000}ada@example.com\u{E000}",
    "\u{E000}\u{E010}\u{E011}\u{E001} ada@example.com \u{E001}",
    "emoji 🙂 and ada@example.com and 中文",
];

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn interpolating_a_tokenised_text_gives_it_back_byte_for_byte(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let mut conn = pool.acquire().await.unwrap();
    for (n, text) in ROUND_TRIPS.iter().enumerate() {
        let o = owner(Uuid::now_v7(), "description");
        let stored = tokenise(&mut conn, &app, &o, Mode::New, text).await;
        for needle in [
            "@example.com",
            "@x.org",
            "@y.net",
            "@example.org",
            "@bücher.example",
        ] {
            assert!(!stored.contains(needle), "case {n}: {stored:?}");
        }
        assert_eq!(
            &interpolate(&mut conn, &app, &o, &stored).await,
            text,
            "case {n}"
        );
        // Tokenising again (an edit that changes nothing) is stable.
        let again = tokenise(&mut conn, &app, &o, Mode::Replace, text).await;
        assert_eq!(again, stored, "case {n}: reuse the rows");
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_original_spelling_survives_but_search_ignores_case(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let mut conn = pool.acquire().await.unwrap();
    let o = owner(Uuid::now_v7(), "summary");
    let stored = tokenise(&mut conn, &app, &o, Mode::New, &format!("x {ADA}")).await;
    assert_eq!(
        interpolate(&mut conn, &app, &o, &stored).await,
        format!("x {ADA}")
    );
    let by_lower = pi::search::indexes(key(&app), &ADA.to_lowercase());
    let by_upper = pi::search::indexes(key(&app), &ADA.to_uppercase());
    assert_eq!(by_lower, by_upper);
    let found: i64 = sqlx::query_scalar("SELECT count(*) FROM pi_values WHERE value_bidx = $1")
        .bind(&by_lower[0])
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(found, 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_client_cannot_forge_a_reference(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let mut conn = pool.acquire().await.unwrap();
    let (victim, attacker) = (
        owner(Uuid::now_v7(), "description"),
        owner(Uuid::now_v7(), "description"),
    );
    let stored = tokenise(
        &mut conn,
        &app,
        &victim,
        Mode::New,
        &format!("secret {BOB}"),
    )
    .await;
    let reference_text = stored.strip_prefix("secret ").unwrap().to_owned();
    assert!(reference_text.starts_with(reference::OPEN));

    // 1. The reference typed into another row's text is escaped: it stays text.
    let forged = tokenise(&mut conn, &app, &attacker, Mode::New, &reference_text).await;
    let shown = interpolate(&mut conn, &app, &attacker, &forged).await;
    assert_eq!(shown, reference_text);
    assert!(!shown.contains(BOB));
    // 2. Defence in depth: the very same stored text copied by SQL into another
    //    row (or another column of the owner) renders the placeholder.
    let copied = interpolate(&mut conn, &app, &attacker, &stored).await;
    assert_eq!(copied, format!("secret {}", pi::REMOVED));
    let other_column = interpolate(&mut conn, &app, &victim.column("summary"), &stored).await;
    assert_eq!(other_column, format!("secret {}", pi::REMOVED));
    assert!(!copied.contains(BOB) && !other_column.contains(BOB));
    // 3. The owner still reads it.
    assert_eq!(
        interpolate(&mut conn, &app, &victim, &stored).await,
        format!("secret {BOB}")
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_tampered_or_moved_value_does_not_open(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let mut conn = pool.acquire().await.unwrap();
    let (a, b) = (
        owner(Uuid::now_v7(), "description"),
        owner(Uuid::now_v7(), "description"),
    );
    let stored_a = tokenise(&mut conn, &app, &a, Mode::New, &format!("a {ADA}")).await;
    let stored_b = tokenise(&mut conn, &app, &b, Mode::New, &format!("b {BOB}")).await;
    let id_a = rows_of(&pool, &a).await[0];
    let id_b = rows_of(&pool, &b).await[0];

    // The ciphertext of one row copied onto the other row.
    sqlx::query("UPDATE pi_values SET value_ct = (SELECT value_ct FROM pi_values WHERE id = $1) WHERE id = $2")
        .bind(id_b)
        .bind(id_a)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        interpolate(&mut conn, &app, &a, &stored_a).await,
        format!("a {}", pi::REMOVED),
        "a ciphertext bound to another row"
    );
    assert_eq!(
        interpolate(&mut conn, &app, &b, &stored_b).await,
        format!("b {BOB}")
    );

    // A flipped byte.
    sqlx::query("UPDATE pi_values SET value_ct = set_byte(value_ct, 30, get_byte(value_ct, 30) # 1) WHERE id = $1")
        .bind(id_b)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        interpolate(&mut conn, &app, &b, &stored_b).await,
        format!("b {}", pi::REMOVED)
    );

    // A row pointed at another owner (its owner columns edited).
    let c = owner(Uuid::now_v7(), "description");
    let stored_c = tokenise(&mut conn, &app, &c, Mode::New, &format!("c {ADA}")).await;
    sqlx::query("UPDATE pi_values SET owner_id = $2 WHERE owner_id = $1")
        .bind(&c.id)
        .bind(&a.id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        interpolate(&mut conn, &app, &a, &stored_c).await,
        format!("c {}", pi::REMOVED)
    );
    assert_eq!(
        interpolate(&mut conn, &app, &c, &stored_c).await,
        format!("c {}", pi::REMOVED)
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn editing_reuses_values_and_leaves_no_orphans(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let mut conn = pool.acquire().await.unwrap();
    let o = owner(Uuid::now_v7(), "description");
    let first = tokenise(&mut conn, &app, &o, Mode::New, &format!("{ADA} and {BOB}")).await;
    let rows = rows_of(&pool, &o).await;
    assert_eq!(rows.len(), 2);

    // Same addresses, different words: the same rows.
    let second = tokenise(
        &mut conn,
        &app,
        &o,
        Mode::Replace,
        &format!("{BOB} then {ADA}!"),
    )
    .await;
    assert_eq!(rows_of(&pool, &o).await, rows);
    assert_ne!(first, second);
    assert_eq!(
        interpolate(&mut conn, &app, &o, &second).await,
        format!("{BOB} then {ADA}!")
    );

    // One address dropped: its row goes, the other stays.
    let third = tokenise(&mut conn, &app, &o, Mode::Replace, &format!("only {ADA}")).await;
    let left = rows_of(&pool, &o).await;
    assert_eq!(left.len(), 1);
    assert!(rows.contains(&left[0]));
    assert!(third.contains(&reference::encode(left[0])));

    // A second spelling of the same address is its own value (spelling is kept).
    let fourth = tokenise(
        &mut conn,
        &app,
        &o,
        Mode::Replace,
        &format!("{ADA} {}", ADA.to_lowercase()),
    )
    .await;
    assert_eq!(rows_of(&pool, &o).await.len(), 2);
    assert_eq!(
        interpolate(&mut conn, &app, &o, &fourth).await,
        format!("{ADA} {}", ADA.to_lowercase())
    );

    // No address left: no rows left.
    tokenise(&mut conn, &app, &o, Mode::Replace, "nothing now").await;
    assert!(rows_of(&pool, &o).await.is_empty());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn too_many_addresses_in_one_text_are_refused(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let mut conn = pool.acquire().await.unwrap();
    let many = (0..=pi::MAX_VALUES)
        .map(|n| format!("u{n}@many.example"))
        .collect::<Vec<_>>()
        .join(" ");
    let err = pi::tokenise(
        &mut conn,
        key(&app),
        &owner(Uuid::now_v7(), "description"),
        Scope::None,
        Mode::New,
        &many,
    )
    .await
    .unwrap_err();
    let text = format!("{err:?}");
    assert!(text.contains("description"), "{text}");
    // Copies of one address count each (500 fit, 501 do not).
    let same = |n: usize| "same@many.example ".repeat(n);
    let o = owner(Uuid::now_v7(), "description");
    let stored = tokenise(&mut conn, &app, &o, Mode::New, &same(pi::MAX_VALUES)).await;
    assert_eq!(
        interpolate(&mut conn, &app, &o, &stored).await,
        same(pi::MAX_VALUES)
    );
    assert!(
        pi::tokenise(
            &mut conn,
            key(&app),
            &owner(Uuid::now_v7(), "description"),
            Scope::None,
            Mode::New,
            &same(pi::MAX_VALUES + 1)
        )
        .await
        .is_err()
    );
    let at_the_cap = (0..pi::MAX_VALUES)
        .map(|n| format!("u{n}@many.example"))
        .collect::<Vec<_>>()
        .join(" ");
    let o = owner(Uuid::now_v7(), "description");
    let stored = tokenise(&mut conn, &app, &o, Mode::New, &at_the_cap).await;
    assert_eq!(interpolate(&mut conn, &app, &o, &stored).await, at_the_cap);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_megabyte_of_addresses_is_bounded_in_time_and_refused(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let mut conn = pool.acquire().await.unwrap();
    let paste = "paste-me@bulk.example ".repeat(50_000);
    assert!(paste.len() > 1_000_000);
    let started = std::time::Instant::now();
    // Fifty thousand copies of one address are refused too: every occurrence
    // is a reference, so the stored text would be 14 times as large.
    let res = pi::tokenise(
        &mut conn,
        key(&app),
        &owner(Uuid::now_v7(), "description"),
        Scope::None,
        Mode::New,
        &paste,
    )
    .await;
    assert!(res.is_err());
    // Fifty thousand different ones are refused.
    let distinct: String = (0..50_000)
        .map(|n| format!("u{n}@bulk.example"))
        .collect::<Vec<_>>()
        .join(" ");
    let res = pi::tokenise(
        &mut conn,
        key(&app),
        &owner(Uuid::now_v7(), "description"),
        Scope::None,
        Mode::New,
        &distinct,
    )
    .await;
    assert!(res.is_err());
    assert!(
        started.elapsed() < std::time::Duration::from_secs(60),
        "{:?}",
        started.elapsed()
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn history_style_json_is_tokenised_in_every_string(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let mut conn = pool.acquire().await.unwrap();
    let o = Owner::new("issue_history", 77, "new_value");
    let value = json!({ "id": Uuid::nil(), "key": "OXI-1", "summary": format!("ask {ADA}"), "n": 3, "list": [BOB] });
    let stored = pi::tokenise_json(&mut conn, key(&app), &o, Scope::None, Mode::New, &value)
        .await
        .unwrap();
    assert!(!stored.to_string().contains("zz-pi-test"));
    let mut back = stored.clone();
    let mut batch = Batch::new();
    batch.json(&o, &mut back);
    batch.resolve(&mut conn, key(&app)).await.unwrap();
    assert_eq!(back, value);
    assert!(pi::holds_values(&value) && !pi::holds_values(&json!({ "a": "b" })));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn concurrent_edits_of_one_text_leave_no_orphans_and_no_deadlock(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let o = owner(Uuid::now_v7(), "description");
    {
        let mut conn = pool.acquire().await.unwrap();
        tokenise(&mut conn, &app, &o, Mode::New, &format!("start {ADA}")).await;
    }
    // Twenty writers, each in its own transaction, each with its own address.
    let writers = (0..20).map(|n| {
        let (pool, o, key) = (pool.clone(), o.clone(), key(&app).clone());
        async move {
            let mut tx = pool.begin().await.unwrap();
            let text = format!("writer {n} u{n}@race.example and shared {ADA}");
            let stored = pi::tokenise(&mut tx, &key, &o, Scope::None, Mode::Replace, &text)
                .await
                .unwrap();
            tx.commit().await.unwrap();
            stored
        }
    });
    let stored: Vec<String> = join_all(writers).await;
    // Whichever committed last wins; the rows are exactly the ones it points at.
    let rows = rows_of(&pool, &o).await;
    assert_eq!(rows.len(), 2, "one per address of the last text");
    let pointed: Vec<&String> = stored
        .iter()
        .filter(|s| rows.iter().all(|r| s.contains(&reference::encode(*r))))
        .collect();
    assert_eq!(
        pointed.len(),
        1,
        "exactly one text points at the surviving rows"
    );
}

#[test]
fn the_text_columns_the_search_uses_all_have_an_owner() {
    // `text_match` finds an address in a column only through its owner (the
    // blind index); a new text column added to a search field must be known
    // to `pi::search`, or addresses in it could not be searched.
    for column in ["i.summary", "i.description", "c.body"] {
        assert!(pi::search::is_searchable_column(column), "{column}");
    }
    assert!(!pi::search::is_searchable_column("x.unknown"));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_row_read_with_its_values_opens_without_another_query(pool: PgPool) {
    // What an export does: the row brings its values (`Known::select_sql`).
    let app = TestApp::new(pool.clone());
    let mut conn = pool.acquire().await.unwrap();
    let id = Uuid::now_v7();
    let o = owner(id, "description");
    let stored = tokenise(
        &mut conn,
        &app,
        &o,
        Mode::New,
        &format!("write {ADA} or {BOB}"),
    )
    .await;
    let sql = format!(
        "SELECT {} ",
        pi::Known::select_sql("issues", "$1::uuid", &[])
    );
    let pi_rows: serde_json::Value = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let known = pi::Known::from_json(key(&app), &pi_rows);
    let mut text = stored.clone();
    let mut batch = Batch::new();
    batch.text(o.clone(), &mut text);
    batch.apply(&known);
    assert_eq!(text, format!("write {ADA} or {BOB}"), "{pi_rows}");
    // Another owner's text never opens from them.
    let mut other = stored;
    let mut batch = Batch::new();
    batch.text(owner(Uuid::now_v7(), "description"), &mut other);
    batch.apply(&known);
    assert!(other.contains(pi::REMOVED));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_export_looks_up_the_values_of_a_row_only_when_its_text_holds_a_reference(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let mut conn = pool.acquire().await.unwrap();
    let id = Uuid::now_v7();
    let stored = tokenise(&mut conn, &app, &owner(id, "summary"), Mode::New, ADA).await;
    // The row's texts as columns of a table called `issues`.
    let lookup = |text: String, other: String| {
        let pool = pool.clone();
        async move {
            let sql = format!(
                "SELECT {} FROM (SELECT $1::uuid AS id, $2::text AS summary, $3::text AS description) issues",
                pi::Known::select_sql("issues", "issues.id", &["summary", "description"])
            );
            let rows: serde_json::Value = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
                .bind(id)
                .bind(text)
                .bind(other)
                .fetch_one(&pool)
                .await
                .unwrap();
            rows.as_array().unwrap().len()
        }
    };
    // The values are there for the row, but its texts hold no reference: not read.
    assert_eq!(lookup("plain".to_owned(), "text".to_owned()).await, 0);
    // A reference in either column reads them.
    assert_eq!(lookup(stored.clone(), "text".to_owned()).await, 1);
    assert_eq!(lookup("plain".to_owned(), stored).await, 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_value_is_bound_to_its_id_its_kind_and_its_owner(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let mut conn = pool.acquire().await.unwrap();
    let o = owner(Uuid::now_v7(), "description");
    let stored = tokenise(&mut conn, &app, &o, Mode::New, &format!("{ADA} then {BOB}")).await;
    let ids = rows_of(&pool, &o).await;
    assert_eq!(ids.len(), 2);
    // Two values of one owner swap ciphertexts: neither opens (the id is bound).
    sqlx::query(
        "UPDATE pi_values p SET value_ct = q.value_ct
           FROM pi_values q WHERE p.id <> q.id AND p.id = ANY($1) AND q.id = ANY($1)",
    )
    .bind(&ids)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        interpolate(&mut conn, &app, &o, &stored).await,
        format!("{0} then {0}", pi::REMOVED),
        "a ciphertext moved to another row of the same owner"
    );
    // The kind is bound as well.
    let o2 = owner(Uuid::now_v7(), "description");
    let stored = tokenise(&mut conn, &app, &o2, Mode::New, ADA).await;
    sqlx::query("UPDATE pi_values SET kind = 'phone' WHERE owner_id = $1")
        .bind(&o2.id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        interpolate(&mut conn, &app, &o2, &stored).await,
        pi::REMOVED
    );
    // So are the column and the table: a row edited to claim another.
    for (column, table) in [("summary", "issues"), ("description", "comments")] {
        let o = owner(Uuid::now_v7(), "description");
        let stored = tokenise(&mut conn, &app, &o, Mode::New, ADA).await;
        sqlx::query("UPDATE pi_values SET owner_column = $2, owner_table = $3 WHERE owner_id = $1")
            .bind(&o.id)
            .bind(column)
            .bind(table)
            .execute(&pool)
            .await
            .unwrap();
        let claimed = Owner::new(
            if table == "issues" {
                "issues"
            } else {
                "comments"
            },
            &o.id,
            if column == "summary" {
                "summary"
            } else {
                "description"
            },
        );
        assert_eq!(
            interpolate(&mut conn, &app, &claimed, &stored).await,
            pi::REMOVED,
            "{table}.{column}"
        );
    }
}

#[test]
fn the_blind_index_has_its_own_context() {
    // The index of an address in free text is not the index of the account
    // with that address (`users.email_bidx`): knowing one reveals nothing of the other.
    let key = SecretKey::from_bytes([7; 32]);
    let in_text = pi::search::indexes(&key, ADA);
    assert_eq!(in_text.len(), 1);
    assert_ne!(
        in_text[0],
        oxidocket::users::email::blind_index(&key, ADA).to_vec()
    );
    // The same address, differently written, has the same index; another does not.
    assert_eq!(in_text, pi::search::indexes(&key, &ADA.to_uppercase()));
    assert_ne!(in_text, pi::search::indexes(&key, BOB));
    // A different instance key gives an unrelated index.
    assert_ne!(
        in_text,
        pi::search::indexes(&SecretKey::from_bytes([8; 32]), ADA)
    );
}
