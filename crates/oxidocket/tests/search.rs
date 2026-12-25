// SPDX-License-Identifier: MPL-2.0

//! Search: OQL issue search, pagination, validation, autocomplete, quick
//! search, saved filters, and above all that nothing leaks across projects.

mod common;
mod work_support;

use base64::Engine;
use common::{TestApp, TestResponse, TestUser};
use oxidocket::search::{
    issues::bind_all,
    oql::compile::{Ctx, Sql, check},
    quick::issue_statement,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use work_support::{
    add_member, assert_invalid, create_issue, create_project, issue, keys, status_id, team,
};

async fn search(app: &TestApp, user: &TestUser, oql: &str) -> TestResponse {
    app.post("/api/v1/search/issues")
        .token(user)
        .json(json!({ "oql": oql, "limit": 200 }))
        .send()
        .await
}

/// Keys found by `oql`, in result order.
async fn found(app: &TestApp, user: &TestUser, oql: &str) -> Vec<String> {
    let res = search(app, user, oql).await;
    res.assert_status(200);
    keys(&res.json)
}

async fn sorted(app: &TestApp, user: &TestUser, oql: &str) -> Vec<String> {
    let mut k = found(app, user, oql).await;
    k.sort_by_key(|k| {
        k.rsplit_once('-')
            .map(|(p, n)| (p.to_owned(), n.parse::<i64>().unwrap_or(0)))
    });
    k
}

fn ks(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

/// OXI with five issues covering the fields the tests query.
async fn fixture(app: &TestApp) -> work_support::Team {
    let t = team(app, "OXI").await;
    let done = status_id(app, &t.admin, "OXI", "Done").await;
    let doing = status_id(app, &t.admin, "OXI", "In Progress").await;
    let epic = work_support::type_id(app, &t.admin, "OXI", "Epic").await;
    // OXI-1: an epic, assigned to the member.
    create_issue(
        app,
        &t.admin,
        "OXI",
        json!({ "summary": "Login epic", "type_id": epic, "assignee_id": t.member.id, "priority": "high", "labels": ["auth"] }),
    )
    .await;
    // OXI-2: child of OXI-1, in progress, login timeout text, due soon.
    create_issue(
        app,
        &t.member,
        "OXI",
        json!({ "summary": "Login times out", "description": "The session timeout is too short",
                "parent": "OXI-1", "status_id": doing, "priority": "highest", "labels": ["auth", "bug"],
                "due_date": "2026-01-10", "estimate": 3 }),
    )
    .await;
    // OXI-3: done, unassigned, no labels.
    create_issue(
        app,
        &t.admin,
        "OXI",
        json!({ "summary": "Export to CSV", "status_id": done, "priority": "low" }),
    )
    .await;
    // OXI-4: assigned to the admin, labelled ui, estimate 8.
    create_issue(
        app,
        &t.admin,
        "OXI",
        json!({ "summary": "Dark theme polish", "assignee_id": t.admin.id, "labels": ["ui"], "estimate": 8,
                "description": "100% of the sidebar" }),
    )
    .await;
    // OXI-5: reported by the member, watched by the viewer.
    issue(app, &t.member, "OXI", "Keyboard shortcuts").await;
    app.post("/api/v1/issues/OXI-5/watchers")
        .token(&t.viewer)
        .json(json!({ "user_id": t.viewer.id }))
        .send()
        .await;
    t
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn oql_finds_issues_by_every_field(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let m = &t.member;
    let cases: &[(&str, &[&str])] = &[
        ("", &["OXI-1", "OXI-2", "OXI-3", "OXI-4", "OXI-5"]),
        (
            "project = OXI",
            &["OXI-1", "OXI-2", "OXI-3", "OXI-4", "OXI-5"],
        ),
        (
            "project = \"Project OXI\"",
            &["OXI-1", "OXI-2", "OXI-3", "OXI-4", "OXI-5"],
        ),
        ("project = NOPE", &[]),
        ("key = OXI-3", &["OXI-3"]),
        ("key IN (oxi-1, OXI-4)", &["OXI-1", "OXI-4"]),
        ("key > OXI-3", &["OXI-4", "OXI-5"]),
        ("status = \"in progress\"", &["OXI-2"]),
        ("status != Done", &["OXI-1", "OXI-2", "OXI-4", "OXI-5"]),
        ("status ~ prog", &["OXI-2"]),
        ("category = done", &["OXI-3"]),
        (
            "category IN (todo, \"in progress\")",
            &["OXI-1", "OXI-2", "OXI-4", "OXI-5"],
        ),
        ("type = epic", &["OXI-1"]),
        ("priority >= high", &["OXI-1", "OXI-2"]),
        ("priority < medium", &["OXI-3"]),
        ("assignee = me()", &["OXI-1"]),
        ("assignee = oxi_member", &["OXI-1"]),
        ("assignee IS EMPTY", &["OXI-2", "OXI-3", "OXI-5"]),
        (
            "assignee != oxi_member",
            &["OXI-2", "OXI-3", "OXI-4", "OXI-5"],
        ),
        ("assignee ~ ADMIN", &["OXI-4"]),
        ("reporter = me()", &["OXI-2", "OXI-5"]),
        ("watcher = oxi_viewer", &["OXI-5"]),
        ("label = auth", &["OXI-1", "OXI-2"]),
        ("label IN (ui, bug)", &["OXI-2", "OXI-4"]),
        ("label NOT IN (auth)", &["OXI-3", "OXI-4", "OXI-5"]),
        ("label IS EMPTY", &["OXI-3", "OXI-5"]),
        ("label ~ ut", &["OXI-1", "OXI-2"]),
        ("parent = OXI-1", &["OXI-2"]),
        ("parent IS NOT EMPTY", &["OXI-2"]),
        ("text ~ \"timeout session\"", &["OXI-2"]),
        ("\"login\"", &["OXI-1", "OXI-2"]),
        ("~ export", &["OXI-3"]),
        ("summary ~ login AND NOT summary ~ epic", &["OXI-2"]),
        ("description ~ \"100%\"", &["OXI-4"]),
        ("description IS EMPTY", &["OXI-1", "OXI-3", "OXI-5"]),
        (
            "created >= -1d AND created <= now()",
            &["OXI-1", "OXI-2", "OXI-3", "OXI-4", "OXI-5"],
        ),
        ("created < -1d", &[]),
        (
            "updated >= startOfDay()",
            &["OXI-1", "OXI-2", "OXI-3", "OXI-4", "OXI-5"],
        ),
        ("resolved IS NOT EMPTY", &["OXI-3"]),
        ("due = 2026-01-10", &["OXI-2"]),
        ("due < 2026-01-10", &[]),
        (
            "due IS EMPTY AND estimate IS EMPTY",
            &["OXI-1", "OXI-3", "OXI-5"],
        ),
        ("estimate > 3", &["OXI-4"]),
        ("estimate IN (3, 8)", &["OXI-2", "OXI-4"]),
        (
            "(label = ui OR label = bug) AND priority = highest",
            &["OXI-2"],
        ),
        (
            "NOT (status = Done OR assignee IS NOT EMPTY)",
            &["OXI-2", "OXI-5"],
        ),
    ];
    for (oql, expected) in cases {
        assert_eq!(sorted(&app, m, oql).await, ks(expected), "{oql}");
    }
    // me() is whoever runs the query.
    assert_eq!(
        sorted(&app, &t.admin, "assignee = me()").await,
        ks(&["OXI-4"])
    );
    assert_eq!(
        sorted(&app, &t.viewer, "watcher = currentUser()").await,
        ks(&["OXI-5"])
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn results_use_the_slim_list_shape(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let res = search(&app, &t.member, "key = OXI-2").await;
    res.assert_status(200);
    let item = &res.json["items"][0];
    let list = app
        .get("/api/v1/projects/OXI/issues?parent=OXI-1")
        .token(&t.member)
        .send()
        .await;
    assert_eq!(
        item, &list.json["items"][0],
        "same shape as the work list endpoint"
    );
    assert!(item.get("description").is_none());
    assert_eq!(item["parent"]["key"], "OXI-1");
    let res = app
        .post("/api/v1/search/issues")
        .token(&t.member)
        .json(json!({ "oql": "key = OXI-2", "include": ["description"] }))
        .send()
        .await;
    assert_eq!(
        res.json["items"][0]["description"],
        "The session timeout is too short"
    );
    let res = app
        .post("/api/v1/search/issues")
        .token(&t.member)
        .json(json!({ "oql": "", "include": ["secrets"] }))
        .send()
        .await;
    assert_invalid(&res, "include");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn ordering_by_any_field(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let m = &t.member;
    assert_eq!(
        found(&app, m, "ORDER BY key").await,
        ks(&["OXI-1", "OXI-2", "OXI-3", "OXI-4", "OXI-5"])
    );
    assert_eq!(
        found(&app, m, "").await,
        ks(&["OXI-5", "OXI-4", "OXI-3", "OXI-2", "OXI-1"]),
        "newest first"
    );
    assert_eq!(
        found(&app, m, "ORDER BY priority DESC, key").await,
        ks(&["OXI-2", "OXI-1", "OXI-4", "OXI-5", "OXI-3"])
    );
    // NULLs last ascending, first descending.
    assert_eq!(
        found(
            &app,
            m,
            "estimate IS NOT EMPTY OR key = OXI-1 ORDER BY estimate"
        )
        .await,
        ks(&["OXI-2", "OXI-4", "OXI-1"])
    );
    assert_eq!(
        found(
            &app,
            m,
            "estimate IS NOT EMPTY OR key = OXI-1 ORDER BY estimate DESC"
        )
        .await,
        ks(&["OXI-1", "OXI-4", "OXI-2"])
    );
    // Status sorts by workflow category: to do, in progress, done.
    let order = found(&app, m, "ORDER BY status, key").await;
    assert_eq!(order.first().map(String::as_str), Some("OXI-1"));
    assert_eq!(order[3..], ks(&["OXI-2", "OXI-3"]));
    assert_eq!(
        found(&app, m, "ORDER BY rank").await,
        ks(&["OXI-1", "OXI-2", "OXI-3", "OXI-4", "OXI-5"])
    );
}

/// Walk every page of `oql` at `limit` and return the keys.
async fn walk(app: &TestApp, user: &TestUser, oql: &str, limit: u32) -> Vec<String> {
    let mut out = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..200 {
        let res = app
            .post("/api/v1/search/issues")
            .token(user)
            .json(json!({ "oql": oql, "limit": limit, "cursor": cursor }))
            .send()
            .await;
        res.assert_status(200);
        assert!(res.json["items"].as_array().expect("items").len() <= limit as usize);
        out.extend(keys(&res.json));
        match res.json["next_cursor"].as_str() {
            Some(c) => cursor = Some(c.to_owned()),
            None => return out,
        }
    }
    panic!("pagination did not end for {oql}");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn pagination_is_exact_under_any_sort_order(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "PAG").await;
    let other = create_project(&app, &t.admin, "ZED").await;
    assert_eq!(other["key"], "ZED");
    // Many ties and NULLs: few priorities, sparse estimates, due dates and assignees.
    let priorities = ["low", "medium", "high"];
    for n in 0..23u32 {
        let mut body = json!({ "summary": format!("Issue {}", n % 4), "priority": priorities[(n % 3) as usize] });
        if n % 3 == 0 {
            body["estimate"] = json!(f64::from(n % 2) + 0.5);
        }
        if n % 4 != 0 {
            body["due_date"] = json!(format!("2026-02-0{}", 1 + n % 3));
        }
        if n % 5 == 1 && n % 6 != 5 {
            body["assignee_id"] = json!(t.member.id);
        }
        let project = if n % 6 == 5 { "ZED" } else { "PAG" };
        create_issue(&app, &t.admin, project, body).await;
    }
    for oql in [
        "",
        "ORDER BY key DESC",
        "ORDER BY priority",
        "ORDER BY priority DESC, estimate",
        "ORDER BY estimate DESC, due",
        "ORDER BY due, assignee DESC, summary",
        "ORDER BY assignee, priority DESC",
        "ORDER BY project DESC, status, created",
        "ORDER BY summary DESC, updated",
        "priority != high ORDER BY due DESC, estimate DESC",
        "ORDER BY resolved, type, category DESC, reporter",
    ] {
        let all = found(&app, &t.admin, oql).await;
        assert_eq!(
            all.len(),
            if oql.starts_with("priority") { 16 } else { 23 },
            "{oql}"
        );
        for limit in [1, 3, 7] {
            assert_eq!(
                walk(&app, &t.admin, oql, limit).await,
                all,
                "{oql} at limit {limit}"
            );
        }
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn cursors_are_tied_to_their_order_and_validated(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let res = app
        .post("/api/v1/search/issues")
        .token(&t.member)
        .json(json!({ "oql": "ORDER BY priority", "limit": 2 }))
        .send()
        .await;
    let cursor = res.json["next_cursor"].as_str().expect("cursor").to_owned();
    let res = app
        .post("/api/v1/search/issues")
        .token(&t.member)
        .json(json!({ "oql": "ORDER BY due", "limit": 2, "cursor": cursor }))
        .send()
        .await;
    assert_invalid(&res, "cursor");
    // Forged cursors: wrong types, wrong lengths, junk. Never a 500.
    let b64 = |v: Value| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string());
    for forged in [
        b64(json!({ "o": "priority:a", "k": ["'; DROP TABLE issues; --", "x"] })),
        b64(json!({ "o": "priority:a", "k": [1] })),
        b64(json!({ "o": "priority:a", "k": [null, "00000000-0000-0000-0000-000000000000"] })),
        b64(json!([1, 2])),
        "!!!".to_owned(),
    ] {
        let res = app
            .post("/api/v1/search/issues")
            .token(&t.member)
            .json(json!({ "oql": "ORDER BY priority", "cursor": forged }))
            .send()
            .await;
        assert_invalid(&res, "cursor");
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn outsiders_never_see_private_projects(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let o = &t.outsider;
    for oql in [
        "",
        "project = OXI",
        "key = OXI-1",
        "\"login\"",
        "assignee = oxi_member OR assignee IS EMPTY",
        "label = auth",
        "status = Done",
        "ORDER BY priority DESC",
        "ORDER BY key, summary, assignee",
        "parent = OXI-1",
        "watcher = oxi_viewer",
    ] {
        assert_eq!(found(&app, o, oql).await, Vec::<String>::new(), "{oql}");
    }
    // The outsider's own internal project is visible to everyone; OXI stays hidden.
    let pub_ = create_project(&app, o, "PUB").await;
    app.patch("/api/v1/projects/PUB")
        .token(o)
        .json(json!({ "visibility": "internal" }))
        .send()
        .await
        .assert_status(200);
    issue(&app, o, "PUB", "Login page copy").await;
    assert_eq!(pub_["key"], "PUB");
    assert_eq!(found(&app, o, "\"login\"").await, ks(&["PUB-1"]));
    assert_eq!(
        sorted(&app, &t.viewer, "\"login\"").await,
        ks(&["OXI-1", "OXI-2", "PUB-1"])
    );
    // Errors never depend on what exists: a hidden project and a missing one look alike.
    let hidden = search(&app, o, "project = OXI ORDER BY nope").await;
    let missing = search(&app, o, "project = ZZZ ORDER BY nope").await;
    assert_eq!(hidden.json, missing.json);
    // Quick search and autocomplete see nothing of OXI either.
    let quick = app.get("/api/v1/search?q=OXI-1").token(o).send().await;
    assert_eq!(quick.json["issues"], json!([]));
    let quick = app.get("/api/v1/search?q=login").token(o).send().await;
    let found_keys: Vec<&str> = quick.json["issues"]
        .as_array()
        .expect("issues")
        .iter()
        .map(|h| h["issue"]["key"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(found_keys, ["PUB-1"]);
    assert_eq!(
        app.get("/api/v1/search?q=OXI").token(o).send().await.json["projects"],
        json!([])
    );
    for (oql, secret) in [
        ("project = ", "OXI"),
        ("label = ", "auth"),
        ("label = au", "auth"),
        ("type = Ep", "OXI"),
        ("key = OXI", "OXI-1"),
        ("parent = ", "OXI-1"),
    ] {
        let res = app
            .get(&format!("/api/v1/search/suggest?oql={}", urlencode(oql)))
            .token(o)
            .send()
            .await;
        res.assert_status(200);
        assert!(!res.text().contains(secret), "{oql}: {}", res.text());
    }
    // ... while a member does get them.
    let res = app
        .get(&format!(
            "/api/v1/search/suggest?oql={}",
            urlencode("label = au")
        ))
        .token(&t.member)
        .send()
        .await;
    assert!(res.text().contains("auth"), "{}", res.text());
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn sql_injection_attempts_are_harmless(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let m = &t.member;
    for evil in [
        "x' OR '1'='1",
        "x\" OR 1=1 --",
        "'); DROP TABLE issues; --",
        "%",
        "_",
        "\\",
        "$1",
        "OXI-1' OR 'a'='a",
        "00000000-0000-0000-0000-000000000000' OR true --",
    ] {
        let quoted = format!("\"{}\"", evil.replace('\\', "\\\\").replace('"', "\\\""));
        for field in [
            "project", "status", "type", "assignee", "reporter", "watcher", "label",
        ] {
            let res = search(
                &app,
                m,
                &format!("{field} = {quoted} OR {field} IN ({quoted}, x)"),
            )
            .await;
            res.assert_status(200);
            assert_eq!(keys(&res.json), Vec::<String>::new(), "{field} = {evil}");
        }
        let res = search(&app, m, &format!("text ~ {quoted}")).await;
        res.assert_status(200);
        // Wildcards are literal: only OXI-4 ("100% of the sidebar") has a "%",
        // and nothing has a "_".
        match evil {
            "%" => assert_eq!(keys(&res.json), ks(&["OXI-4"])),
            "_" => assert_eq!(keys(&res.json), Vec::<String>::new()),
            _ => {}
        }
        for oql in [
            format!("key = {quoted}"),
            format!("created > {quoted}"),
            format!("estimate > {quoted}"),
        ] {
            assert_invalid(&search(&app, m, &oql).await, "oql");
        }
    }
    // Field names, operators and ORDER BY are allow-listed.
    for oql in [
        "summary; DROP TABLE issues = 1",
        "\"summary\" = x",
        "i.summary ~ x",
        "1=1",
        "status = Done ORDER BY id; DROP TABLE issues",
        "ORDER BY (SELECT 1)",
        "ORDER BY summary DESC; --",
        "status = Done) OR (1 = 1",
        "assignee = pg_sleep(10)",
    ] {
        let res = search(&app, m, oql).await;
        assert_invalid(&res, "oql");
    }
    assert_eq!(
        found(&app, m, "").await.len(),
        5,
        "the issues table is intact"
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn values_no_visible_project_has_are_warned_about(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    // A status only a project the member cannot see has.
    let hidden = team(&app, "HID").await;
    sqlx::query(
        "INSERT INTO statuses (id, project_id, name, category, color)
         SELECT gen_random_uuid(), id, 'Secret Stage', 'todo', '#888888' FROM projects WHERE key = 'HID'",
    )
    .execute(app.db())
    .await
    .expect("status");
    let validate = |u: &TestUser, oql: &str| {
        let url = format!("/api/v1/search/validate?oql={}", urlencode(oql));
        let (app, u) = (&app, u.clone());
        async move {
            let res = app.get(&url).token(&u).send().await;
            res.assert_status(200);
            res.json.clone()
        }
    };
    let res = validate(
        &t.member,
        "status = Done AND type IN (Bug, Gremlin) AND project = NOPE",
    )
    .await;
    assert_eq!(res["valid"], true);
    let warnings = res["warnings"].as_array().expect("warnings");
    let at: Vec<(i64, i64)> = warnings
        .iter()
        .map(|w| {
            (
                w["position"].as_i64().unwrap_or(-1),
                w["length"].as_i64().unwrap_or(-1),
            )
        })
        .collect();
    assert_eq!(at, [(32, 7), (55, 4)], "{warnings:?}");
    assert!(
        warnings[0]["message"]
            .as_str()
            .unwrap_or("")
            .contains("Gremlin")
    );
    // Names of projects the caller cannot see read exactly like names that do not exist.
    let secret = validate(&t.member, "status = \"Secret Stage\"").await;
    let missing = validate(&t.member, "status = \"Nothing Stage\"").await;
    assert_eq!(
        secret["warnings"][0]["message"]
            .as_str()
            .map(|m| m.replace("Secret", "X")),
        missing["warnings"][0]["message"]
            .as_str()
            .map(|m| m.replace("Nothing", "X")),
    );
    assert_eq!(
        validate(&hidden.admin, "status = \"Secret Stage\"").await["warnings"],
        json!([])
    );
    // `~`, ids and functions are not names to check.
    assert_eq!(
        validate(&t.member, "status ~ zzz AND project = OXI").await["warnings"],
        json!([])
    );
    // Searching says the same, and so does a saved filter (still valid).
    let res = app
        .get("/api/v1/search/issues?oql=status%20%3D%20Gone")
        .token(&t.member)
        .send()
        .await;
    res.assert_status(200);
    assert!(
        res.json["warnings"][0]["message"]
            .as_str()
            .unwrap_or("")
            .contains("Gone")
    );
    let f = create_filter(
        &app,
        &t.member,
        json!({ "name": "Gone", "oql": "status = Gone" }),
    )
    .await;
    assert_eq!(f["validation"]["valid"], true);
    assert!(
        f["validation"]["warnings"][0]["message"]
            .as_str()
            .unwrap_or("")
            .contains("Gone")
    );
    let list = app
        .get("/api/v1/filters?scope=mine")
        .token(&t.member)
        .send()
        .await;
    assert!(
        list.json["items"][0]["validation"]["warnings"][0]["message"]
            .as_str()
            .unwrap_or("")
            .contains("Gone")
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn searches_count_only_what_the_caller_may_see(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let other = team(&app, "HID").await;
    for n in 0..3 {
        create_issue(
            &app,
            &other.admin,
            "HID",
            json!({ "summary": format!("Hidden {n}") }),
        )
        .await;
    }
    let total = |u: &TestUser, query: &str| {
        let (app, u, url) = (&app, u.clone(), format!("/api/v1/search/issues?{query}"));
        async move {
            let res = app.get(&url).token(&u).send().await;
            res.assert_status(200);
            res.json.clone()
        }
    };
    // OXI has five issues; HID's three are invisible to OXI's member.
    let page = total(&t.member, "oql=&limit=2").await;
    assert_eq!(page["total"], json!({ "count": 5, "exact": true }));
    let cursor = page["next_cursor"].as_str().expect("cursor").to_owned();
    // Counted once per search, on the first page.
    assert!(total(&t.member, &format!("oql=&limit=2&cursor={cursor}")).await["total"].is_null());
    assert_eq!(
        total(&other.admin, "oql=").await["total"],
        json!({ "count": 3, "exact": true })
    );
    assert_eq!(
        total(&t.outsider, "oql=").await["total"],
        json!({ "count": 0, "exact": true })
    );
    assert_eq!(
        total(&t.member, "oql=status%20%3D%20Done").await["total"]["count"],
        total(&t.member, "oql=status%20%3D%20Done&limit=200").await["items"]
            .as_array()
            .map_or(0, Vec::len)
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn status_facets_count_every_status_the_caller_can_see(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let other = team(&app, "HID").await;
    create_issue(&app, &other.admin, "HID", json!({ "summary": "Hidden" })).await;
    let get = |u: &TestUser, query: &str| {
        let (app, u, url) = (&app, u.clone(), format!("/api/v1/search/facets?{query}"));
        async move { app.get(&url).token(&u).send().await }
    };
    let res = get(&t.member, "by=status&oql=").await;
    res.assert_status(200);
    let items = res.json["items"].as_array().expect("items").clone();
    // Every status with matches, most first; counts add up to the total.
    let sum: i64 = items.iter().map(|i| i["count"].as_i64().unwrap_or(0)).sum();
    assert_eq!(sum, 5);
    assert_eq!(res.json["total"], json!({ "count": 5, "exact": true }));
    for i in &items {
        let name = i["name"].as_str().expect("name");
        assert!(i["category"].is_string() && i["color"].is_string(), "{i}");
        let oql = urlencode(&format!("status = \"{name}\""));
        let page = app
            .get(&format!("/api/v1/search/issues?oql={oql}"))
            .token(&t.member)
            .send()
            .await;
        assert_eq!(page.json["total"]["count"], i["count"], "{name}");
    }
    let counts: Vec<i64> = items
        .iter()
        .map(|i| i["count"].as_i64().unwrap_or(0))
        .collect();
    assert!(counts.windows(2).all(|w| w[0] >= w[1]), "{counts:?}");
    // Narrowed by the query, and only visible issues count.
    let mine = get(&t.member, "by=status&oql=assignee%20%3D%20me()").await;
    assert_eq!(mine.json["total"]["count"], 1);
    assert_eq!(
        get(&t.outsider, "by=status&oql=").await.json["items"],
        json!([])
    );
    assert_eq!(
        get(&other.admin, "by=status&oql=").await.json["total"]["count"],
        1
    );
    // Only statuses can be faceted; bad OQL is the usual 422.
    get(&t.member, "by=assignee&oql=").await.assert_status(422);
    let bad = get(&t.member, "by=status&oql=stauts%20%3D%20x").await;
    bad.assert_status(422);
    assert!(bad.json["oql_error"].is_object());
    app.get("/api/v1/search/facets?by=status")
        .send()
        .await
        .assert_status(401);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn searching_by_post_keeps_working_in_maintenance(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let root = app.admin("root").await;
    app.patch("/api/v1/admin/settings")
        .token(&root)
        .json(json!({ "maintenance": { "enabled": true } }))
        .send()
        .await
        .assert_status(200);
    // A search is a read, even as a POST (long queries); saving a filter is a write.
    let res = app
        .post("/api/v1/search/issues")
        .token(&t.member)
        .json(json!({ "oql": "project = OXI" }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["items"].as_array().map_or(0, Vec::len), 5);
    app.post("/api/v1/filters")
        .token(&t.member)
        .json(json!({ "name": "Mine", "oql": "assignee = me()" }))
        .send()
        .await
        .assert_status(503);
    let doc = app.get("/api/v1/openapi.json").send().await.json;
    assert!(doc["paths"]["/api/v1/search/issues"]["post"]["responses"]["503"].is_null());
    assert!(doc["paths"]["/api/v1/filters"]["post"]["responses"]["503"].is_object());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn recently_viewed_issues_are_kept_per_user_and_stay_private(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let other = team(&app, "HID").await;
    create_issue(&app, &other.admin, "HID", json!({ "summary": "Hidden" })).await;
    let view = |u: &TestUser, issue: &str| {
        let (app, u, body) = (&app, u.clone(), json!({ "issue": issue }));
        async move {
            app.post("/api/v1/search/recent")
                .token(&u)
                .json(body)
                .send()
                .await
                .status
                .as_u16()
        }
    };
    let recent = |u: &TestUser| {
        let (app, u) = (&app, u.clone());
        async move {
            let res = app.get("/api/v1/search/recent").token(&u).send().await;
            res.assert_status(200);
            res.json["items"]
                .as_array()
                .expect("items")
                .iter()
                .map(|i| i["key"].as_str().unwrap_or("").to_owned())
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(recent(&t.member).await, Vec::<String>::new());
    for key in ["OXI-1", "OXI-2", "OXI-1", "OXI-3"] {
        assert_eq!(view(&t.member, key).await, 204);
    }
    // Most recent first, each once.
    assert_eq!(recent(&t.member).await, ["OXI-3", "OXI-1", "OXI-2"]);
    assert_eq!(recent(&t.viewer).await, Vec::<String>::new());
    // Issues you cannot see are 404, like everywhere, and never listed.
    assert_eq!(view(&t.member, "HID-1").await, 404);
    assert_eq!(view(&t.member, "NOPE-9").await, 404);
    assert_eq!(
        app.post("/api/v1/search/recent")
            .token(&t.member)
            .json(json!({}))
            .send()
            .await
            .status
            .as_u16(),
        422
    );
    assert_eq!(
        app.get("/api/v1/search/recent")
            .send()
            .await
            .status
            .as_u16(),
        401
    );
    // Losing access hides them from the list.
    assert_eq!(view(&other.admin, "HID-1").await, 204);
    assert_eq!(recent(&other.admin).await, ["HID-1"]);
    sqlx::query("DELETE FROM project_members WHERE user_id = $1::uuid")
        .bind(other.admin.id.to_string())
        .execute(app.db())
        .await
        .expect("remove");
    sqlx::query("UPDATE projects SET visibility = 'private' WHERE key = 'HID'")
        .execute(app.db())
        .await
        .expect("private");
    assert_eq!(recent(&other.admin).await, Vec::<String>::new());
    // Only the latest few are kept.
    for _ in 0..3 {
        for key in ["OXI-1", "OXI-2", "OXI-3", "OXI-4", "OXI-5"] {
            view(&t.member, key).await;
        }
    }
    assert!(recent(&t.member).await.len() <= 5);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn validate_reports_position_and_hint(pool: PgPool) {
    let app = TestApp::new(pool);
    let u = fixture(&app).await.member;
    let check = |oql: &str| {
        let url = format!("/api/v1/search/validate?oql={}", urlencode(oql));
        let app = &app;
        let u = &u;
        async move { app.get(&url).token(u).send().await.json }
    };
    assert_eq!(
        check("status = Done AND assignee = me()").await,
        json!({ "valid": true, "error": null, "warnings": [] })
    );
    let res = check("project = OXI AND stauts = Done").await;
    assert_eq!(res["valid"], false);
    assert_eq!(res["error"]["position"], 18);
    assert_eq!(res["error"]["length"], 6);
    assert_eq!(res["error"]["hint"], "did you mean `status`?");
    assert_eq!(res["error"]["message"], "unknown field `stauts`");
    let res = check("label = é AND (status = x").await;
    assert_eq!(res["error"]["position"], 25, "positions count characters");
    let res = check("priority = hihg").await;
    assert_eq!(res["error"]["hint"], "did you mean `high`?");
    // Anonymous callers are rejected everywhere.
    for path in [
        "/api/v1/search/validate?oql=x",
        "/api/v1/search?q=x",
        "/api/v1/search/suggest?oql=x",
        "/api/v1/search/issues",
        "/api/v1/filters",
    ] {
        app.get(path).send().await.assert_status(401);
    }
    app.post("/api/v1/search/issues")
        .json(json!({ "oql": "" }))
        .send()
        .await
        .assert_status(401);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn suggest_offers_fields_operators_and_values(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let suggest = |oql: &str, cursor: Option<usize>| {
        let at = cursor
            .map(|c| format!("&cursor_pos={c}"))
            .unwrap_or_default();
        let url = format!("/api/v1/search/suggest?oql={}{at}", urlencode(oql));
        let app = &app;
        let m = &t.member;
        async move {
            let res = app.get(&url).token(m).send().await;
            res.assert_status(200);
            res.json
        }
    };
    let labels = |v: &Value| -> Vec<String> {
        v["suggestions"]
            .as_array()
            .expect("list")
            .iter()
            .map(|s| s["label"].as_str().unwrap_or("").to_owned())
            .collect()
    };
    let res = suggest("sta", None).await;
    assert_eq!(res["context"], "field");
    assert_eq!(labels(&res), ["status"]);
    assert_eq!(res["replace"], json!({ "start": 0, "end": 3 }));
    let res = suggest("assignee ", None).await;
    assert_eq!(res["context"], "operator");
    assert!(labels(&res).contains(&"IS EMPTY".to_owned()));
    let res = suggest("status = in", None).await;
    assert_eq!(res["context"], "value");
    assert_eq!(res["field"], "status");
    let s = &res["suggestions"][0];
    assert_eq!(s["label"], "In Progress");
    assert_eq!(s["insert"], "\"In Progress\"");
    assert_eq!(s["detail"], "in OXI");
    let res = suggest("assignee = oxi_m", None).await;
    assert_eq!(labels(&res), ["oxi_member"]);
    let res = suggest("assignee = ", None).await;
    assert_eq!(labels(&res)[0], "me()");
    let res = suggest("label IN (ui, ", None).await;
    assert_eq!(labels(&res)[..2], ["auth", "bug"], "most used first");
    let res = suggest("project = o", None).await;
    assert_eq!(labels(&res), ["OXI"]);
    let res = suggest("parent = OXI-", None).await;
    assert!(labels(&res).contains(&"OXI-1".to_owned()));
    let res = suggest("label = ui ", None).await;
    assert_eq!(labels(&res), ["AND", "OR", "ORDER BY"]);
    // Cursor in the middle: completes the word under the cursor.
    let res = suggest("prio = high", Some(3)).await;
    assert_eq!(res["context"], "field");
    assert_eq!(labels(&res), ["priority"]);
    assert_eq!(res["replace"], json!({ "start": 0, "end": 4 }));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn quick_search_ranks_keys_then_summaries_then_descriptions(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    issue(&app, &t.admin, "OXI", "Rename the session cookie").await; // OXI-6
    let q = |q: &str| {
        let url = format!("/api/v1/search?q={}", urlencode(q));
        let app = &app;
        let m = &t.member;
        async move {
            let res = app.get(&url).token(m).send().await;
            res.assert_status(200);
            res.json
        }
    };
    let hits = |v: &Value| -> Vec<(String, String)> {
        v["issues"]
            .as_array()
            .expect("issues")
            .iter()
            .map(|h| {
                (
                    h["issue"]["key"].as_str().unwrap_or("").to_owned(),
                    h["matched"].as_str().unwrap_or("").to_owned(),
                )
            })
            .collect()
    };
    let res = q("oxi-3").await;
    assert_eq!(hits(&res)[0], ("OXI-3".to_owned(), "key".to_owned()));
    let res = q("session").await;
    // Summary matches outrank description matches.
    assert_eq!(
        hits(&res),
        [
            ("OXI-6".to_owned(), "summary".to_owned()),
            ("OXI-2".to_owned(), "description".to_owned())
        ]
    );
    assert!(res["issues"][0]["issue"].get("description").is_none());
    let res = q("login").await;
    assert_eq!(hits(&res).len(), 2);
    let res = q("5").await;
    assert_eq!(hits(&res), [("OXI-5".to_owned(), "key".to_owned())]);
    let res = q("ox").await;
    assert_eq!(res["projects"][0]["key"], "OXI");
    assert_eq!(hits(&res), [], "too short for text search");
    let res = q("zzz").await;
    assert_eq!(res["projects"], json!([]), "projects match by key or name");
    let res = q("Project O").await;
    assert_eq!(res["projects"][0]["key"], "OXI");
    let res = q("").await;
    assert_eq!(
        res,
        json!({ "query": "", "issues": [], "projects": [], "pages": [], "pages_incomplete": false })
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn read_only_tokens_search_with_get(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let reader = app.user_with_scopes("reader", &["read"]).await;
    add_member(&app, "OXI", &t.admin, &reader, "viewer").await;
    let res = app
        .get("/api/v1/search/issues?oql=label%20%3D%20auth&limit=1")
        .token(&reader)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(keys(&res.json).len(), 1);
    let cursor = res.json["next_cursor"].as_str().expect("more").to_owned();
    let res = app
        .get(&format!("/api/v1/search/issues?oql=label%20%3D%20auth&limit=1&cursor={cursor}&include=description"))
        .token(&reader)
        .send()
        .await;
    res.assert_status(200);
    assert!(res.json["items"][0].get("description").is_some());
    let res = app
        .get("/api/v1/search/issues?oql=nope%20%3D%201")
        .token(&reader)
        .send()
        .await;
    assert_invalid(&res, "oql");
    // Unsafe methods need the write scope (foundation rule).
    app.post("/api/v1/search/issues")
        .token(&reader)
        .json(json!({ "oql": "" }))
        .send()
        .await
        .assert_status(403);
}

// ------------------------------------------------------------- saved filters

async fn create_filter(app: &TestApp, user: &TestUser, body: Value) -> Value {
    let res = app
        .post("/api/v1/filters")
        .token(user)
        .json(body)
        .send()
        .await;
    res.assert_status(201);
    res.json.clone()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn saved_filters_count_runs_and_say_who_may_delete(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let f = create_filter(
        &app,
        &t.member,
        json!({ "name": "Team", "oql": "project = OXI ORDER BY key", "visibility": "project", "project": "OXI" }),
    )
    .await;
    assert_eq!(f["run_count"], 0);
    assert!(f["last_run_at"].is_null());
    assert_eq!(f["can_delete"], true);
    let id = f["id"].as_str().expect("id");
    let get = |u: &TestUser| {
        let (app, u, path) = (&app, u.clone(), format!("/api/v1/filters/{id}"));
        async move {
            let res = app.get(&path).token(&u).send().await;
            res.assert_status(200);
            res.json.clone()
        }
    };
    // Running it counts once per run: the first page, whoever runs it;
    // further pages of the same run do not count.
    let first = app
        .get(&format!("/api/v1/filters/{id}/issues?limit=2"))
        .token(&t.viewer)
        .send()
        .await;
    first.assert_status(200);
    let cursor = first.json["next_cursor"].as_str().expect("cursor");
    app.get(&format!(
        "/api/v1/filters/{id}/issues?limit=2&cursor={cursor}"
    ))
    .token(&t.viewer)
    .send()
    .await
    .assert_status(200);
    app.get(&format!("/api/v1/filters/{id}/issues"))
        .token(&t.member)
        .send()
        .await
        .assert_status(200);
    let seen = get(&t.member).await;
    assert_eq!(seen["run_count"], 2);
    assert!(seen["last_run_at"].is_string());
    // Deletable by its owner and the admin of the project it is shared with.
    assert_eq!(get(&t.admin).await["can_delete"], true);
    assert_eq!(get(&t.viewer).await["can_delete"], false);
}

fn names(page: &Value) -> Vec<String> {
    page["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|f| f["name"].as_str().unwrap_or("").to_owned())
        .collect()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn saved_filters_crud_and_validation(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let m = &t.member;
    let f = create_filter(&app, m, json!({ "name": "My work", "oql": "assignee = me() ORDER BY priority DESC", "description": "Mine" })).await;
    assert_eq!(f["visibility"], "private");
    assert_eq!(f["is_owner"], true);
    assert_eq!(f["owner"]["username"], "oxi_member");
    assert_eq!(f["validation"]["valid"], true);
    assert_eq!(f["project"], Value::Null);
    let id = f["id"].as_str().expect("id");

    // Validation: bad OQL, duplicate names, missing project, stray project.
    let res = app
        .post("/api/v1/filters")
        .token(m)
        .json(json!({ "name": "Bad", "oql": "stauts = x" }))
        .send()
        .await;
    assert_invalid(&res, "oql");
    assert!(
        res.json["errors"]["oql"][0]
            .as_str()
            .unwrap_or("")
            .contains("did you mean `status`")
    );
    let res = app
        .post("/api/v1/filters")
        .token(m)
        .json(json!({ "name": "my WORK", "oql": "" }))
        .send()
        .await;
    assert_invalid(&res, "name");
    let res = app
        .post("/api/v1/filters")
        .token(m)
        .json(json!({ "name": "P", "oql": "", "visibility": "project" }))
        .send()
        .await;
    assert_invalid(&res, "project");
    let res = app
        .post("/api/v1/filters")
        .token(m)
        .json(json!({ "name": "P", "oql": "", "project": "OXI" }))
        .send()
        .await;
    assert_invalid(&res, "project");
    let res = app
        .post("/api/v1/filters")
        .token(&t.outsider)
        .json(json!({ "name": "P", "oql": "", "visibility": "project", "project": "OXI" }))
        .send()
        .await;
    assert_invalid(&res, "project");
    let res = app
        .post("/api/v1/filters")
        .token(m)
        .json(json!({ "name": " ", "oql": "" }))
        .send()
        .await;
    assert_invalid(&res, "name");

    // Read, update, run.
    let res = app
        .get(&format!("/api/v1/filters/{id}"))
        .token(m)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["name"], "My work");
    let res = app
        .patch(&format!("/api/v1/filters/{id}"))
        .token(m)
        .json(json!({ "name": "Assigned to me", "oql": "assignee = me() OR reporter = me()" }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["name"], "Assigned to me");
    let res = app
        .patch(&format!("/api/v1/filters/{id}"))
        .token(m)
        .json(json!({ "oql": "status >" }))
        .send()
        .await;
    assert_invalid(&res, "oql");
    let res = app
        .get(&format!("/api/v1/filters/{id}/issues"))
        .token(m)
        .send()
        .await;
    res.assert_status(200);
    let mut k = keys(&res.json);
    k.sort();
    assert_eq!(k, ks(&["OXI-1", "OXI-2", "OXI-5"]));

    // The audit log records changes.
    let actions: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_log WHERE target_type = 'saved_filter' ORDER BY id",
    )
    .fetch_all(app.db())
    .await
    .expect("audit");
    assert_eq!(actions, ["filter.create", "filter.update"]);

    // Delete.
    app.delete(&format!("/api/v1/filters/{id}"))
        .token(m)
        .send()
        .await
        .assert_status(204);
    app.get(&format!("/api/v1/filters/{id}"))
        .token(m)
        .send()
        .await
        .assert_status(404);
    app.get("/api/v1/filters/not-a-uuid")
        .token(m)
        .send()
        .await
        .assert_status(404);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn saved_filter_visibility_and_stars(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let private = create_filter(
        &app,
        &t.member,
        json!({ "name": "Private", "oql": "label = auth" }),
    )
    .await;
    let shared = create_filter(
        &app,
        &t.member,
        json!({ "name": "Team", "oql": "assignee = me()", "visibility": "project", "project": "OXI" }),
    )
    .await;
    assert_eq!(shared["project"]["key"], "OXI");
    let public = create_filter(
        &app,
        &t.member,
        json!({ "name": "Everyone", "oql": "project = OXI", "visibility": "public" }),
    )
    .await;
    let id = |f: &Value| f["id"].as_str().expect("id").to_owned();

    let list = |u: &TestUser, query: &str| {
        let url = format!("/api/v1/filters{query}");
        let app = &app;
        let u = u.clone();
        async move {
            let res = app.get(&url).token(&u).send().await;
            res.assert_status(200);
            names(&res.json)
        }
    };
    assert_eq!(list(&t.member, "").await, ["Everyone", "Private", "Team"]);
    assert_eq!(list(&t.viewer, "").await, ["Everyone", "Team"]);
    assert_eq!(list(&t.outsider, "").await, ["Everyone"]);
    assert_eq!(list(&t.viewer, "?scope=mine").await, Vec::<String>::new());
    assert_eq!(list(&t.viewer, "?scope=shared").await, ["Everyone", "Team"]);
    assert_eq!(list(&t.member, "?q=tea").await, ["Team"]);
    assert_eq!(list(&t.member, "?limit=1").await, ["Everyone"]);

    // Invisible filters are 404 for every operation; visible ones are read-only to others.
    for f in [&private, &shared] {
        let path = format!("/api/v1/filters/{}", id(f));
        app.get(&path)
            .token(&t.outsider)
            .send()
            .await
            .assert_status(404);
        app.get(&format!("{path}/issues"))
            .token(&t.outsider)
            .send()
            .await
            .assert_status(404);
        app.put(&format!("{path}/star"))
            .token(&t.outsider)
            .send()
            .await
            .assert_status(404);
        app.patch(&path)
            .token(&t.outsider)
            .json(json!({ "name": "x" }))
            .send()
            .await
            .assert_status(404);
        app.delete(&path)
            .token(&t.outsider)
            .send()
            .await
            .assert_status(404);
    }
    let path = format!("/api/v1/filters/{}", id(&public));
    app.patch(&path)
        .token(&t.outsider)
        .json(json!({ "name": "Mine now" }))
        .send()
        .await
        .assert_status(403);
    app.delete(&path)
        .token(&t.outsider)
        .send()
        .await
        .assert_status(403);

    // Running a shared filter applies the caller's access, and me() is the caller.
    let run = |u: &TestUser, f: &Value| {
        let url = format!("/api/v1/filters/{}/issues", id(f));
        let app = &app;
        let u = u.clone();
        async move {
            let res = app.get(&url).token(&u).send().await;
            res.assert_status(200);
            keys(&res.json)
        }
    };
    assert_eq!(run(&t.member, &shared).await, ks(&["OXI-1"]));
    assert_eq!(run(&t.admin, &shared).await, ks(&["OXI-4"]));
    assert_eq!(
        run(&t.outsider, &public).await,
        Vec::<String>::new(),
        "public filter, private issues"
    );
    assert_eq!(run(&t.viewer, &public).await.len(), 5);

    // Stars are per user and idempotent.
    let star = app
        .put(&format!("{path}/star"))
        .token(&t.outsider)
        .send()
        .await;
    star.assert_status(200);
    assert_eq!(star.json["starred"], true);
    app.put(&format!("{path}/star"))
        .token(&t.outsider)
        .send()
        .await
        .assert_status(200);
    app.put(&format!("{path}/star"))
        .token(&t.viewer)
        .send()
        .await
        .assert_status(200);
    let res = app.get(&path).token(&t.member).send().await;
    assert_eq!(
        (res.json["starred"].clone(), res.json["stars"].clone()),
        (json!(false), json!(2))
    );
    assert_eq!(list(&t.outsider, "?scope=starred").await, ["Everyone"]);
    app.delete(&format!("{path}/star"))
        .token(&t.outsider)
        .send()
        .await
        .assert_status(204);
    assert_eq!(
        list(&t.outsider, "?scope=starred").await,
        Vec::<String>::new()
    );

    // Losing project access hides a project filter.
    app.delete(&format!("/api/v1/projects/OXI/members/{}", t.viewer.id))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
    assert_eq!(list(&t.viewer, "").await, ["Everyone"]);

    // A system administrator may delete (moderate) a shared filter.
    let root = app.admin("root").await;
    app.delete(&path)
        .token(&root)
        .send()
        .await
        .assert_status(204);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn saved_filters_record_their_last_validation(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let f = create_filter(
        &app,
        &t.member,
        json!({ "name": "Old", "oql": "status = Done" }),
    )
    .await;
    let id = f["id"].as_str().expect("id");
    // Simulate a language change that makes the stored OQL invalid.
    sqlx::query("UPDATE saved_filters SET oql = 'statu = Done' WHERE id = $1::uuid")
        .bind(id)
        .execute(app.db())
        .await
        .expect("update");
    let res = app
        .get(&format!("/api/v1/filters/{id}/issues"))
        .token(&t.member)
        .send()
        .await;
    assert_invalid(&res, "oql");
    let res = app
        .get(&format!("/api/v1/filters/{id}"))
        .token(&t.member)
        .send()
        .await;
    assert_eq!(res.json["validation"]["valid"], false);
    assert_eq!(
        res.json["validation"]["error"]["hint"],
        "did you mean `status`?"
    );
    assert_eq!(res.json["validation"]["error"]["position"], 0);
    // Fixing it clears the error.
    let res = app
        .patch(&format!("/api/v1/filters/{id}"))
        .token(&t.member)
        .json(json!({ "oql": "status = Done" }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["validation"]["valid"], true);
    assert_eq!(res.json["validation"]["error"], Value::Null);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn saved_filters_page_by_name_without_gaps(pool: PgPool) {
    let app = TestApp::new(pool);
    let u = app.user("pager").await;
    let list = [
        "alpha",
        "Beta",
        "ÉCLAIR",
        "éclair two",
        "Ärger",
        "zeta",
        "Zulu",
        "ǅemal",
        "Ωmega",
        "beta 2",
        "ALPHA 2",
    ];
    for name in list {
        create_filter(&app, &u, json!({ "name": name, "oql": "" })).await;
    }
    let all = names_of(&app, &u, "?limit=200").await;
    assert_eq!(all.len(), list.len());
    for limit in [1, 2, 4] {
        let mut seen = Vec::new();
        let mut cursor = String::new();
        loop {
            let res = app
                .get(&format!("/api/v1/filters?limit={limit}{cursor}"))
                .token(&u)
                .send()
                .await;
            res.assert_status(200);
            seen.extend(names(&res.json));
            match res.json["next_cursor"].as_str() {
                Some(c) => cursor = format!("&cursor={c}"),
                None => break,
            }
        }
        assert_eq!(seen, all, "limit {limit}");
    }
}

async fn names_of(app: &TestApp, u: &TestUser, query: &str) -> Vec<String> {
    let res = app
        .get(&format!("/api/v1/filters{query}"))
        .token(u)
        .send()
        .await;
    res.assert_status(200);
    names(&res.json)
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn ex_members_cannot_keep_editing_filters_shared_with_a_project(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let f = create_filter(
        &app,
        &t.member,
        json!({ "name": "Team board", "oql": "project = OXI", "visibility": "project", "project": "OXI" }),
    )
    .await;
    let path = format!("/api/v1/filters/{}", f["id"].as_str().expect("id"));
    app.put(&format!("{path}/star"))
        .token(&t.viewer)
        .send()
        .await
        .assert_status(200);
    app.delete(&format!("/api/v1/projects/OXI/members/{}", t.member.id))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);

    // The ex-member cannot rename it (e.g. to phishing text) for the members to see.
    let res = app
        .patch(&path)
        .token(&t.member)
        .json(json!({ "name": "URGENT: re-enter your password at evil.example" }))
        .send()
        .await;
    assert_invalid(&res, "project");
    // It is no longer shared: members don't see it, and its stars don't count.
    app.get(&path)
        .token(&t.viewer)
        .send()
        .await
        .assert_status(404);
    let own = app.get(&path).token(&t.member).send().await;
    own.assert_status(200);
    assert_eq!(own.json["visibility"], "private");
    assert_eq!(own.json["project"], Value::Null);
    assert_eq!(own.json["stars"], 0);
    // Making it private is allowed, and prunes the stale star.
    let res = app
        .patch(&path)
        .token(&t.member)
        .json(json!({ "visibility": "private" }))
        .send()
        .await;
    res.assert_status(200);
    let stars: i64 = sqlx::query_scalar("SELECT count(*) FROM saved_filter_stars")
        .fetch_one(app.db())
        .await
        .expect("stars");
    assert_eq!(stars, 0);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn project_admins_may_delete_filters_shared_with_their_project(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let shared = create_filter(
        &app,
        &t.member,
        json!({ "name": "Shared", "oql": "", "visibility": "project", "project": "OXI" }),
    )
    .await;
    let public = create_filter(
        &app,
        &t.member,
        json!({ "name": "Public", "oql": "", "visibility": "public" }),
    )
    .await;
    let path = |f: &Value| format!("/api/v1/filters/{}", f["id"].as_str().expect("id"));
    app.delete(&path(&shared))
        .token(&t.viewer)
        .send()
        .await
        .assert_status(403);
    app.delete(&path(&public))
        .token(&t.admin)
        .send()
        .await
        .assert_status(403);
    app.delete(&path(&shared))
        .token(&t.admin)
        .send()
        .await
        .assert_status(204);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn oql_errors_are_structured_on_every_endpoint(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let check = |res: &TestResponse| {
        assert_invalid(res, "oql");
        assert_eq!(res.json["oql_error"]["position"], 0, "{}", res.text());
        assert_eq!(res.json["oql_error"]["hint"], "did you mean `status`?");
        assert_eq!(res.header("content-type"), Some("application/problem+json"));
    };
    check(&search(&app, &t.member, "stauts = Done").await);
    check(
        &app.get("/api/v1/search/issues?oql=stauts%20%3D%20Done")
            .token(&t.member)
            .send()
            .await,
    );
    check(
        &app.post("/api/v1/filters")
            .token(&t.member)
            .json(json!({ "name": "x", "oql": "stauts = Done" }))
            .send()
            .await,
    );
    let f = create_filter(
        &app,
        &t.member,
        json!({ "name": "ok", "oql": "status = Done" }),
    )
    .await;
    let path = format!("/api/v1/filters/{}", f["id"].as_str().expect("id"));
    check(
        &app.patch(&path)
            .token(&t.member)
            .json(json!({ "oql": "stauts = Done" }))
            .send()
            .await,
    );
    sqlx::query("UPDATE saved_filters SET oql = 'stauts = Done'")
        .execute(app.db())
        .await
        .expect("update");
    check(
        &app.get(&format!("{path}/issues"))
            .token(&t.member)
            .send()
            .await,
    );
    // Escaped NUL characters are invalid OQL, never a database error.
    let res = search(&app, &t.member, "label = \"a\\\u{0}b\"").await;
    assert_invalid(&res, "oql");
    assert!(
        res.json["oql_error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("NUL")
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn forged_cursors_with_nul_are_reported_on_cursor(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let b64 = |v: Value| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string());
    let cursor = b64(json!({ "o": "summary:a", "k": ["a\u{0}b", uuid::Uuid::nil().to_string()] }));
    let res = app
        .post("/api/v1/search/issues")
        .token(&t.member)
        .json(json!({ "oql": "ORDER BY summary", "cursor": cursor }))
        .send()
        .await;
    assert_invalid(&res, "cursor");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn expensive_queries_are_refused_up_front(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let heavy = (1..=100)
        .map(|n| format!("text ~ \"e{n}\""))
        .collect::<Vec<_>>()
        .join(" OR ");
    let res = search(&app, &t.member, &heavy).await;
    assert_invalid(&res, "oql");
    assert!(
        res.json["oql_error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("too expensive")
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn comments_due_dates_and_jira_habits(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    app.post("/api/v1/issues/OXI-3/comments")
        .token(&t.member)
        .json(json!({ "body": "Needs a security review first" }))
        .send()
        .await
        .assert_status(201);
    assert_eq!(
        sorted(&app, &t.member, "comment ~ \"security review\"").await,
        ks(&["OXI-3"])
    );
    assert_eq!(
        sorted(&app, &t.member, "comment !~ security").await.len(),
        4
    );
    // A trailing `*` works (it is ignored) and validation says so.
    assert_eq!(
        sorted(&app, &t.member, "summary ~ \"logi*\"").await,
        ks(&["OXI-1", "OXI-2"])
    );
    let v = app
        .get("/api/v1/search/validate?oql=summary%20~%20logi*")
        .token(&t.member)
        .send()
        .await;
    assert_eq!(v.json["valid"], true);
    assert_eq!(v.json["warnings"].as_array().map(Vec::len), Some(1));
    // Due today counts as due before the end of today.
    set_due_today(&app, &t).await;
    assert_eq!(
        sorted(&app, &t.member, "due < endOfDay() AND due >= startOfDay()").await,
        ks(&["OXI-5"])
    );
    assert_eq!(
        sorted(&app, &t.member, "due <= now() AND due > startOfDay(-1d)").await,
        ks(&["OXI-5"])
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn search_responses_carry_warnings_and_reject_nul(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let res = search(&app, &t.member, "summary ~ logi*").await;
    res.assert_status(200);
    assert_eq!(keys(&res.json).len(), 2);
    assert_eq!(res.json["warnings"].as_array().map(Vec::len), Some(1));
    assert!(
        res.json["warnings"][0]["message"]
            .as_str()
            .unwrap_or("")
            .contains("wildcard")
    );
    let res = search(&app, &t.member, "label = ui").await;
    assert_eq!(res.json["warnings"], json!([]));
    assert_invalid(
        &app.get("/api/v1/search?q=a%00b")
            .token(&t.member)
            .send()
            .await,
        "q",
    );
    assert_invalid(
        &app.get("/api/v1/search/suggest?oql=label%20%3D%20a%00")
            .token(&t.member)
            .send()
            .await,
        "oql",
    );
    assert_invalid(
        &app.get("/api/v1/search/suggest?oql=x&cursor_pos=far")
            .token(&t.member)
            .send()
            .await,
        "cursor_pos",
    );
    // JQL-style functions without parentheses get the friendly message.
    let res = search(&app, &t.member, "issue in linkedIssues(OXI-1)").await;
    assert_invalid(&res, "oql");
    assert!(
        res.json["oql_error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("not supported")
    );
    // `>=` is `>` or `=`: due today counts as due on or after now.
    set_due_today(&app, &t).await;
    let eq = sorted(&app, &t.member, "due = now()").await;
    let gt = sorted(&app, &t.member, "due > now()").await;
    let ge = sorted(&app, &t.member, "due >= now()").await;
    assert_eq!(eq, ks(&["OXI-5"]));
    let mut union = [eq, gt].concat();
    union.sort();
    assert_eq!(ge, union);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn quick_search_keeps_an_old_exact_match_among_many_newer_ones(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "AAA").await;
    issue(&app, &t.member, "AAA", "Deadlocks in the scheduler").await;
    sqlx::query("UPDATE issues SET updated_at = now() - interval '2 years'")
        .execute(app.db())
        .await
        .expect("age");
    // 700 newer issues that mention the word, but not at the start.
    sqlx::query(
        "INSERT INTO issues (id, project_id, number, type_id, status_id, summary, priority,
                             reporter_id, rank, created_at, updated_at)
         SELECT gen_random_uuid(), i.project_id, 100 + g, i.type_id, i.status_id,
                'Investigate more deadlocks, part ' || g, 'medium', i.reporter_id,
                lpad((100 + g)::text, 12, '0'), now(), now() - make_interval(secs => g)
           FROM issues i CROSS JOIN generate_series(1, 700) g",
    )
    .execute(app.db())
    .await
    .expect("newer");
    let res = app
        .get("/api/v1/search?q=deadlocks")
        .token(&t.member)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(
        res.json["issues"][0]["issue"]["key"],
        "AAA-1",
        "{}",
        res.text()
    );
    assert_eq!(res.json["issues"][0]["matched"], "summary");
}

// ------------------------------------------------------------------- agile

async fn board(app: &TestApp, user: &TestUser, key: &str, body: Value) -> String {
    let res = app
        .post(&format!("/api/v1/projects/{key}/boards"))
        .token(user)
        .json(body)
        .send()
        .await;
    res.assert_status(201);
    res.json["id"].as_str().expect("id").to_owned()
}

async fn new_sprint(app: &TestApp, user: &TestUser, board: &str, name: &str) -> String {
    let res = app
        .post(&format!("/api/v1/boards/{board}/sprints"))
        .token(user)
        .json(json!({ "name": name }))
        .send()
        .await;
    res.assert_status(201);
    res.json["id"].as_str().expect("id").to_owned()
}

async fn sprint_post(app: &TestApp, user: &TestUser, path: String, body: Value) {
    let res = app.post(&path).token(user).json(body).send().await;
    assert!(res.status.is_success(), "{path}: {}", res.text());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn sprint_fields_and_functions(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let b = board(
        &app,
        &t.admin,
        "OXI",
        json!({ "name": "Team", "kind": "scrum" }),
    )
    .await;
    let one = new_sprint(&app, &t.admin, &b, "Alpha").await;
    let two = new_sprint(&app, &t.admin, &b, "Beta").await;
    sprint_post(
        &app,
        &t.member,
        format!("/api/v1/sprints/{one}/issues"),
        json!({ "issues": ["OXI-1", "OXI-2"] }),
    )
    .await;
    sprint_post(
        &app,
        &t.member,
        format!("/api/v1/sprints/{two}/issues"),
        json!({ "issues": ["OXI-4"] }),
    )
    .await;
    sprint_post(
        &app,
        &t.admin,
        format!("/api/v1/sprints/{one}/start"),
        json!({ "end_date": "2099-01-14" }),
    )
    .await;
    let m = &t.member;
    assert_eq!(
        sorted(&app, m, "sprint = currentSprint()").await,
        ks(&["OXI-1", "OXI-2"])
    );
    assert_eq!(
        sorted(&app, m, "sprint in currentSprint()").await,
        ks(&["OXI-1", "OXI-2"])
    );
    assert_eq!(
        sorted(&app, m, "sprint IN openSprints()").await,
        ks(&["OXI-1", "OXI-2", "OXI-4"])
    );
    assert_eq!(
        sorted(&app, m, "sprint IN futureSprints()").await,
        ks(&["OXI-4"])
    );
    assert_eq!(sorted(&app, m, "sprint = beta").await, ks(&["OXI-4"]));
    assert_eq!(
        sorted(&app, m, &format!("sprint = {one}")).await,
        ks(&["OXI-1", "OXI-2"])
    );
    assert_eq!(
        sorted(&app, m, "sprint IS EMPTY").await,
        ks(&["OXI-3", "OXI-5"])
    );
    assert_eq!(
        sorted(&app, m, "sprint IN closedSprints()").await,
        Vec::<String>::new()
    );
    // Completing keeps the issues findable by the closed sprint.
    sprint_post(
        &app,
        &t.admin,
        format!("/api/v1/sprints/{one}/complete"),
        json!({}),
    )
    .await;
    assert_eq!(
        sorted(&app, m, "sprint IN closedSprints()").await,
        ks(&["OXI-1", "OXI-2"])
    );
    assert_eq!(
        sorted(&app, m, "sprint = Alpha").await,
        ks(&["OXI-1", "OXI-2"])
    );
    // Helpful errors; outsiders see nothing; autocomplete offers sprints.
    let res = search(&app, m, "key IN currentSprint()").await;
    assert_invalid(&res, "oql");
    assert!(
        res.json["oql_error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("only be used with `sprint`")
    );
    assert_eq!(
        found(
            &app,
            &t.outsider,
            "sprint IN openSprints() OR sprint = Alpha"
        )
        .await,
        Vec::<String>::new()
    );
    let s = app
        .get("/api/v1/search/suggest?oql=sprint%20%3D%20")
        .token(m)
        .send()
        .await;
    let labels: Vec<&str> = s.json["suggestions"]
        .as_array()
        .expect("list")
        .iter()
        .map(|x| x["label"].as_str().unwrap_or(""))
        .collect();
    assert!(
        labels.contains(&"currentSprint()") && labels.contains(&"Beta"),
        "{labels:?}"
    );
    let s = app
        .get("/api/v1/search/suggest?oql=sprint%20%3D%20")
        .token(&t.outsider)
        .send()
        .await;
    assert!(!s.text().contains("Beta"), "{}", s.text());
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn boards_filter_by_oql_as_the_viewer(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let cards = |v: &Value| -> Vec<String> {
        let mut k: Vec<String> = v["columns"]
            .as_array()
            .expect("columns")
            .iter()
            .flat_map(|c| c["lanes"].as_array().expect("lanes").clone())
            .flat_map(|l| l["cards"].as_array().expect("cards").clone())
            .map(|c| c["key"].as_str().expect("key").to_owned())
            .collect();
        k.sort();
        k
    };
    let view = |u: &TestUser, b: &str| {
        let url = format!("/api/v1/boards/{b}/view");
        let app = &app;
        let u = u.clone();
        async move { app.get(&url).token(&u).send().await }
    };
    let labelled = board(
        &app,
        &t.admin,
        "OXI",
        json!({ "name": "Auth", "kind": "kanban", "filter_oql": "label = auth" }),
    )
    .await;
    let v = view(&t.viewer, &labelled).await;
    v.assert_status(200);
    assert_eq!(v.json["filter_applied"], true);
    assert_eq!(cards(&v.json), ks(&["OXI-1", "OXI-2"]));
    // me() is whoever looks at the board.
    let mine = board(
        &app,
        &t.admin,
        "OXI",
        json!({ "name": "Mine", "kind": "kanban", "filter_oql": "assignee = me()" }),
    )
    .await;
    assert_eq!(cards(&view(&t.member, &mine).await.json), ks(&["OXI-1"]));
    assert_eq!(cards(&view(&t.admin, &mine).await.json), ks(&["OXI-4"]));
    // A board's OQL cannot reach into other projects.
    create_project(&app, &t.admin, "ZZZ").await;
    issue(&app, &t.admin, "ZZZ", "Login elsewhere").await;
    let cross = board(
        &app,
        &t.admin,
        "OXI",
        json!({ "name": "X", "kind": "kanban", "filter_oql": "project = ZZZ OR summary ~ login" }),
    )
    .await;
    assert_eq!(
        cards(&view(&t.admin, &cross).await.json),
        ks(&["OXI-1", "OXI-2"])
    );
    // OQL is checked on save (see board_oql_is_validated_on_save); OQL that
    // became invalid later (e.g. stored before search was available) makes
    // the view a 422 on filter_oql.
    let stale = board(
        &app,
        &t.admin,
        "OXI",
        json!({ "name": "Stale", "kind": "kanban", "filter_oql": "status = Done" }),
    )
    .await;
    sqlx::query("UPDATE boards SET filter_oql = 'stauts = Done' WHERE id = $1::uuid")
        .bind(&stale)
        .execute(app.db())
        .await
        .expect("stale");
    assert_invalid(&view(&t.member, &stale).await, "filter_oql");
}

/// The board's columns with a hard `max` on the named one.
fn hard_columns(board: &Value, name: &str, max: i64) -> Value {
    json!(
        board["columns"]
            .as_array()
            .expect("columns")
            .iter()
            .map(
                |c| json!({ "id": c["id"], "name": c["name"], "status_ids": c["status_ids"],
                             "max_wip": if c["name"] == name { json!(max) } else { Value::Null },
                             "enforce": "hard" })
            )
            .collect::<Vec<_>>()
    )
}

async fn board_json(app: &TestApp, user: &TestUser, id: &str) -> Value {
    let res = app
        .get(&format!("/api/v1/boards/{id}"))
        .token(user)
        .send()
        .await;
    res.assert_status(200);
    res.json.clone()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn hard_wip_on_an_oql_board_counts_only_its_cards(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let doing = status_id(&app, &t.admin, "OXI", "In Progress").await;
    let todo = status_id(&app, &t.admin, "OXI", "To Do").await;
    // The validator's repro: a "wip oql" board scoped to `label = wiptest`
    // with a hard limit of 1 in "In Progress".
    let b = board(
        &app,
        &t.admin,
        "OXI",
        json!({ "name": "wip oql", "kind": "kanban", "filter_oql": "label = wiptest" }),
    )
    .await;
    let cols = hard_columns(&board_json(&app, &t.admin, &b).await, "In Progress", 1);
    app.put(&format!("/api/v1/boards/{b}/columns"))
        .token(&t.admin)
        .json(json!({ "columns": cols }))
        .send()
        .await
        .assert_status(200);
    let patch = |key: &str, body: Value| {
        let url = format!("/api/v1/issues/{key}");
        let app = &app;
        let m = t.member.clone();
        async move { app.patch(&url).token(&m).json(body).send().await }
    };
    // OXI-2 is already in progress but not on the board: nothing counts yet.
    patch(
        "OXI-1",
        json!({ "labels": ["wiptest"], "status_id": doing }),
    )
    .await
    .assert_status(200);
    // Issues off the board move freely, though the board's column is full.
    patch("OXI-3", json!({ "status_id": doing }))
        .await
        .assert_status(200);
    patch("OXI-5", json!({ "status_id": doing }))
        .await
        .assert_status(200);
    // A second board card cannot enter the full column...
    patch("OXI-4", json!({ "labels": ["wiptest"] }))
        .await
        .assert_status(200);
    patch("OXI-4", json!({ "status_id": doing }))
        .await
        .assert_status(409);
    // ...nor can an issue already in progress join the board by its new label.
    patch("OXI-5", json!({ "add_labels": ["wiptest"] }))
        .await
        .assert_status(409);
    // Freeing the slot lets it in; the view counts the same cards.
    patch("OXI-1", json!({ "status_id": todo }))
        .await
        .assert_status(200);
    patch("OXI-5", json!({ "add_labels": ["wiptest"] }))
        .await
        .assert_status(200);
    let v = app
        .get(&format!("/api/v1/boards/{b}/view"))
        .token(&t.viewer)
        .send()
        .await;
    v.assert_status(200);
    let col = v.json["columns"]
        .as_array()
        .expect("columns")
        .iter()
        .find(|c| c["name"] == "In Progress")
        .expect("col")
        .clone();
    assert_eq!(col["count"], 1, "{col}");
}

/// A kanban board scoped by `oql` with a hard limit of 1 on "In Progress".
async fn hard_board(app: &TestApp, t: &work_support::Team, name: &str, oql: &str) -> String {
    let b = board(
        app,
        &t.admin,
        "OXI",
        json!({ "name": name, "kind": "kanban", "filter_oql": oql }),
    )
    .await;
    let cols = hard_columns(&board_json(app, &t.admin, &b).await, "In Progress", 1);
    app.put(&format!("/api/v1/boards/{b}/columns"))
        .token(&t.admin)
        .json(json!({ "columns": cols }))
        .send()
        .await
        .assert_status(200);
    b
}

fn column_count(view: &Value, name: &str) -> Value {
    view["columns"]
        .as_array()
        .expect("columns")
        .iter()
        .find(|c| c["name"] == name)
        .expect("column")["count"]
        .clone()
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn hard_wip_judges_the_written_issue_whatever_the_fields(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let doing = status_id(&app, &t.admin, "OXI", "In Progress").await;
    let todo = status_id(&app, &t.admin, "OXI", "To Do").await;
    let patch = |key: &str, body: Value| {
        let url = format!("/api/v1/issues/{key}");
        let app = &app;
        let m = t.member.clone();
        async move { app.patch(&url).token(&m).json(body).send().await }
    };
    // The validator's repro: fields the proposed values do not carry.
    let b = hard_board(
        &app,
        &t,
        "wip est",
        "project = OXI AND estimate >= 50 AND summary ~ zzwip",
    )
    .await;
    patch(
        "OXI-1",
        json!({ "estimate": 99, "summary": "zzwip one", "status_id": doing }),
    )
    .await
    .assert_status(200);
    // Estimate, summary and status together.
    let res = patch(
        "OXI-3",
        json!({ "status_id": doing, "estimate": 99, "summary": "zzwip two" }),
    )
    .await;
    res.assert_status(409);
    assert!(res.text().contains("wip est"), "{}", res.text());
    // Created straight into the full column.
    let res = app
        .post("/api/v1/projects/OXI/issues")
        .token(&t.member)
        .json(json!({ "summary": "zzwip three", "estimate": 99, "status_id": doing }))
        .send()
        .await;
    res.assert_status(409);
    // Summary only: an issue already in progress joins the board by its text.
    patch("OXI-4", json!({ "status_id": doing, "estimate": 99 }))
        .await
        .assert_status(200);
    patch("OXI-4", json!({ "summary": "zzwip four" }))
        .await
        .assert_status(409);
    // Bulk: all or nothing.
    patch("OXI-1", json!({ "status_id": todo }))
        .await
        .assert_status(200);
    patch("OXI-5", json!({ "estimate": 99, "summary": "zzwip five" }))
        .await
        .assert_status(200);
    let res = app
        .post("/api/v1/projects/OXI/issues/bulk-update")
        .token(&t.member)
        .json(json!({ "issues": ["OXI-1", "OXI-5"], "changes": { "status_id": doing } }))
        .send()
        .await;
    res.assert_status(409);
    let v = app
        .get(&format!("/api/v1/boards/{b}/view"))
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(
        column_count(&v.json, "In Progress"),
        0,
        "nothing was half-applied"
    );
    // Rejected changes left no trace; allowed ones still work.
    let oxi3 = app
        .get("/api/v1/issues/OXI-3")
        .token(&t.member)
        .send()
        .await;
    assert_ne!(oxi3.json["summary"], "zzwip two");
    patch("OXI-5", json!({ "status_id": doing }))
        .await
        .assert_status(200);
    // Due date only, on a second board.
    let due = hard_board(&app, &t, "wip due", "due IS NOT EMPTY AND label = duewip").await;
    patch(
        "OXI-2",
        json!({ "labels": ["duewip"], "due_date": "2027-01-01" }),
    )
    .await
    .assert_status(200);
    patch("OXI-3", json!({ "labels": ["duewip"], "status_id": doing }))
        .await
        .assert_status(200);
    patch("OXI-3", json!({ "due_date": "2027-02-01" }))
        .await
        .assert_status(409);
    let v = app
        .get(&format!("/api/v1/boards/{due}/view"))
        .token(&t.viewer)
        .send()
        .await;
    assert_eq!(column_count(&v.json, "In Progress"), 1);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn hard_wip_oql_has_a_stricter_budget_and_fails_cleanly(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let doing = status_id(&app, &t.admin, "OXI", "In Progress").await;
    // Fine for a search (and a soft board), too costly for a hard limit.
    let costly = "text ~ alpha OR text ~ beta";
    let soft = board(
        &app,
        &t.admin,
        "OXI",
        json!({ "name": "Costly", "kind": "kanban", "filter_oql": costly }),
    )
    .await;
    let cols = hard_columns(&board_json(&app, &t.admin, &soft).await, "In Progress", 1);
    let res = app
        .put(&format!("/api/v1/boards/{soft}/columns"))
        .token(&t.admin)
        .json(json!({ "columns": cols.clone() }))
        .send()
        .await;
    res.assert_status(409);
    assert!(
        res.text()
            .contains("hard WIP limits allow OQL costing at most"),
        "{}",
        res.text()
    );
    let res = app
        .post("/api/v1/projects/OXI/boards")
        .token(&t.admin)
        .json(json!({ "name": "Costly hard", "kind": "kanban", "filter_oql": costly, "columns": cols }))
        .send()
        .await;
    assert_invalid(&res, "filter_oql");
    // A filter that cannot be checked (here: stored over the budget, as an
    // older version could) refuses changes with a clear 409, not a 422 about
    // the issue.
    let b = hard_board(&app, &t, "Slow board", "label = slow").await;
    sqlx::query("UPDATE boards SET filter_oql = $2 WHERE id = $1::uuid")
        .bind(&b)
        .bind(costly)
        .execute(app.db())
        .await
        .expect("stale");
    let res = app
        .patch("/api/v1/issues/OXI-1")
        .token(&t.member)
        .json(json!({ "status_id": doing }))
        .send()
        .await;
    res.assert_status(409);
    assert_eq!(res.json["type"], "wip_check_unavailable", "{}", res.text());
    assert!(
        res.json["detail"]
            .as_str()
            .unwrap_or("")
            .contains("Slow board")
    );
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn board_oql_is_validated_on_save(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let create = |body: Value| {
        let app = &app;
        let a = t.admin.clone();
        async move {
            app.post("/api/v1/projects/OXI/boards")
                .token(&a)
                .json(body)
                .send()
                .await
        }
    };
    let res =
        create(json!({ "name": "Bad", "kind": "kanban", "filter_oql": "stauts = Done" })).await;
    assert_invalid(&res, "filter_oql");
    assert_eq!(res.json["oql_error"]["hint"], "did you mean `status`?");
    let heavy = (1..=40)
        .map(|n| format!("label ~ x{n}"))
        .collect::<Vec<_>>()
        .join(" OR ");
    let res = create(json!({ "name": "Costly", "kind": "kanban", "filter_oql": heavy })).await;
    assert_invalid(&res, "filter_oql");
    assert!(
        res.json["oql_error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("too expensive")
    );
    // Viewer-dependent OQL and hard limits do not mix.
    let mine = board(
        &app,
        &t.admin,
        "OXI",
        json!({ "name": "Mine", "kind": "kanban", "filter_oql": "assignee = me()" }),
    )
    .await;
    let cols = hard_columns(&board_json(&app, &t.admin, &mine).await, "In Progress", 3);
    let res = app
        .put(&format!("/api/v1/boards/{mine}/columns"))
        .token(&t.admin)
        .json(json!({ "columns": cols }))
        .send()
        .await;
    res.assert_status(409);
    assert!(
        res.text().contains("depends on who looks"),
        "{}",
        res.text()
    );
    let plain = board(
        &app,
        &t.admin,
        "OXI",
        json!({ "name": "Plain", "kind": "kanban" }),
    )
    .await;
    let cols = hard_columns(&board_json(&app, &t.admin, &plain).await, "In Progress", 3);
    app.put(&format!("/api/v1/boards/{plain}/columns"))
        .token(&t.admin)
        .json(json!({ "columns": cols.clone() }))
        .send()
        .await
        .assert_status(200);
    let res = app
        .patch(&format!("/api/v1/boards/{plain}"))
        .token(&t.admin)
        .json(json!({ "filter_oql": "reporter = currentUser()" }))
        .send()
        .await;
    assert_invalid(&res, "filter_oql");
    assert!(res.text().contains("depends on who looks"));
    app.patch(&format!("/api/v1/boards/{plain}"))
        .token(&t.admin)
        .json(json!({ "filter_oql": "label = auth" }))
        .send()
        .await
        .assert_status(200);
    let res = create(json!({ "name": "Hard mine", "kind": "kanban", "filter_oql": "watcher = me()", "columns": cols })).await;
    assert_invalid(&res, "filter_oql");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn hard_wip_refuses_oql_on_related_data(pool: PgPool) {
    // The validator's repros: adding a comment, a watcher or a sprint puts an
    // issue on the board without changing the issue, so no WIP check sees it.
    // Such filters are refused on hard-limited boards when configured.
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    for oql in [
        "comment ~ zzhot",
        "watcher = oxi_viewer",
        "sprint = currentSprint()",
        "label = x AND (comments ~ hot OR sprint IN openSprints())",
    ] {
        // Soft limits are fine.
        let b = board(
            &app,
            &t.admin,
            "OXI",
            json!({ "name": "Related", "kind": "kanban", "filter_oql": oql }),
        )
        .await;
        let json = board_json(&app, &t.admin, &b).await;
        let mut soft = hard_columns(&json, "In Progress", 1);
        for c in soft.as_array_mut().expect("columns") {
            c["enforce"] = json!("soft");
        }
        app.put(&format!("/api/v1/boards/{b}/columns"))
            .token(&t.admin)
            .json(json!({ "columns": soft }))
            .send()
            .await
            .assert_status(200);
        // Switching a column to hard is a conflict naming the field.
        let hard = hard_columns(&json, "In Progress", 1);
        let res = app
            .put(&format!("/api/v1/boards/{b}/columns"))
            .token(&t.admin)
            .json(json!({ "columns": hard.clone() }))
            .send()
            .await;
        res.assert_status(409);
        assert!(
            res.text().contains("outside the issue"),
            "{oql}: {}",
            res.text()
        );
        // Setting the filter on a hard-limited board, or creating one, is invalid.
        let plain = board(
            &app,
            &t.admin,
            "OXI",
            json!({ "name": "Plain", "kind": "kanban" }),
        )
        .await;
        let hard = hard_columns(&board_json(&app, &t.admin, &plain).await, "In Progress", 1);
        app.put(&format!("/api/v1/boards/{plain}/columns"))
            .token(&t.admin)
            .json(json!({ "columns": hard.clone() }))
            .send()
            .await
            .assert_status(200);
        let res = app
            .patch(&format!("/api/v1/boards/{plain}"))
            .token(&t.admin)
            .json(json!({ "filter_oql": oql }))
            .send()
            .await;
        assert_invalid(&res, "filter_oql");
        assert!(
            res.text().contains("outside the issue"),
            "{oql}: {}",
            res.text()
        );
        let res = app
            .post("/api/v1/projects/OXI/boards")
            .token(&t.admin)
            .json(json!({ "name": "Hard related", "kind": "kanban", "filter_oql": oql, "columns": hard }))
            .send()
            .await;
        assert_invalid(&res, "filter_oql");
    }
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn oql_board_views_do_not_stall_the_pool(pool: PgPool) {
    // A small pool that gives up quickly: a view holding a connection while
    // waiting for the evaluator's would exhaust it and time out others.
    let small = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .acquire_timeout(std::time::Duration::from_secs(3))
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .expect("pool");
    let app = TestApp::new(small);
    let t = fixture(&app).await;
    let b = board(
        &app,
        &t.admin,
        "OXI",
        json!({ "name": "Q", "kind": "kanban", "filter_oql": "text ~ login OR label = ui" }),
    )
    .await;
    let users: Vec<TestUser> = vec![t.admin.clone(), t.member.clone(), t.viewer.clone()];
    let url = format!("/api/v1/boards/{b}/view");
    let views = (0..24).map(|n| {
        let app = &app;
        let u = users[n % users.len()].clone();
        let url = url.clone();
        async move { app.get(&url).token(&u).send().await.status.as_u16() }
    });
    let me = async {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let started = std::time::Instant::now();
        let res = app.get("/api/v1/me").token(&t.outsider).send().await;
        (res.status.as_u16(), started.elapsed())
    };
    let (codes, (me_code, me_time)) = tokio::join!(futures_util::future::join_all(views), me);
    assert!(codes.iter().all(|c| *c == 200 || *c == 429), "{codes:?}");
    assert!(codes.contains(&200));
    assert_eq!(me_code, 200);
    assert!(me_time < std::time::Duration::from_secs(1), "{me_time:?}");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn oql_board_scopes_are_capped_in_rank_order(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "AAA").await;
    seed(&app, 10_001).await;
    let b = board(
        &app,
        &t.admin,
        "AAA",
        json!({ "name": "All", "kind": "kanban", "filter_oql": "text ~ when" }),
    )
    .await;
    let v = app
        .get(&format!("/api/v1/boards/{b}/view"))
        .token(&t.member)
        .send()
        .await;
    v.assert_status(200);
    assert_eq!(v.json["truncated"], true);
    // (A kanban board also hides long-done cards, so it shows fewer.)
    assert!(
        v.json["total"].as_i64().unwrap_or(0) <= 10_000,
        "{}",
        v.json["total"]
    );
    let narrow = board(
        &app,
        &t.admin,
        "AAA",
        json!({ "name": "Few", "kind": "kanban", "filter_oql": "key = AAA-1" }),
    )
    .await;
    let v = app
        .get(&format!("/api/v1/boards/{narrow}/view"))
        .token(&t.member)
        .send()
        .await;
    assert_eq!(v.json["truncated"], false);
    assert_eq!(v.json["total"], 1);
    // A search over more than 10,000 matches says "at least" rather than counting on.
    let res = app
        .get("/api/v1/search/issues?oql=project%20%3D%20AAA&limit=5")
        .token(&t.member)
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(
        res.json["total"],
        json!({ "count": 10_000, "exact": false })
    );
}

/// The generic plan (`EXPLAIN (GENERIC_PLAN)`) of `text` on `conn` (Postgres 16+).
async fn generic_plan(conn: &mut sqlx::PgConnection, text: &str) -> String {
    use sqlx::Row as _;
    // Simple protocol (no bind step); $1 (the caller) may be unused, so
    // give it a type.
    let rows = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "EXPLAIN (GENERIC_PLAN) SELECT * FROM ({text}) x WHERE $1::uuid IS NOT NULL"
    )))
    .fetch_all(&mut *conn)
    .await
    .expect("explain");
    rows.iter()
        .map(|r| r.get::<String, _>(0))
        .collect::<Vec<_>>()
        .join("\n")
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn restricted_callers_never_reuse_an_administrators_cached_plan(pool: PgPool) {
    // One connection, so the administrator's searches warm exactly the
    // statement cache the member's searches then use.
    let one = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .expect("pool");
    let app = TestApp::new(one);
    let t = team(&app, "AAA").await;
    create_project(&app, &t.outsider, "EEE").await; // hidden from the member
    seed(&app, 3_000).await;
    let root = app.admin("root").await;
    for (oql, fragment) in [
        ("label = ui", "i.labels @>"),
        ("text ~ \"invoice stale\"", "i.description ILIKE"),
    ] {
        for _ in 0..8 {
            search(&app, &root, oql).await.assert_status(200);
        }
        search(&app, &t.member, oql).await.assert_status(200);
        let mut conn = app.db().acquire().await.expect("conn");
        let cached: Vec<(String,)> = sqlx::query_as(
            "SELECT statement FROM pg_prepared_statements WHERE statement LIKE '%ANY($%' ORDER BY prepare_time",
        )
        .fetch_all(&mut *conn)
        .await
        .expect("cached");
        let scoped: Vec<&String> = cached
            .iter()
            .map(|r| &r.0)
            .filter(|s| {
                s.contains(fragment) && s.starts_with(oxidocket::search::guard::SCOPED_MARKER)
            })
            .collect();
        let shared: Vec<&String> = cached
            .iter()
            .map(|r| &r.0)
            .filter(|s| {
                s.contains(fragment) && !s.starts_with(oxidocket::search::guard::SCOPED_MARKER)
            })
            .collect();
        assert!(
            !scoped.is_empty() && !shared.is_empty(),
            "{oql}: {cached:?}"
        );
        // The administrator's plan uses the bitmap index scans; the member's
        // statement is a different prepared statement, always planned with
        // the restricted settings, so it has none.
        let admin_plan = generic_plan(&mut conn, shared.last().expect("admin")).await;
        if oql.starts_with("label") {
            assert!(admin_plan.contains("Bitmap"), "{oql}: {admin_plan}");
        }
        let mut tx = sqlx::Connection::begin(&mut *conn).await.expect("tx");
        sqlx::query(
            "SELECT set_config('enable_bitmapscan', 'off', true),
                    set_config('plan_cache_mode', 'force_generic_plan', true)",
        )
        .execute(&mut *tx)
        .await
        .expect("settings");
        let member_plan = generic_plan(&mut tx, scoped.last().expect("member")).await;
        assert!(!member_plan.contains("Bitmap"), "{oql}: {member_plan}");
        tx.rollback().await.expect("rollback");
    }
}

async fn set_due_today(app: &TestApp, t: &work_support::Team) {
    let today = chrono::Utc::now().date_naive().to_string();
    app.patch("/api/v1/issues/OXI-5")
        .token(&t.member)
        .json(json!({ "due_date": today }))
        .send()
        .await
        .assert_status(200);
}

// --------------------------------------------------------- indexes at scale

async fn seed(app: &TestApp, count: i32) {
    for statement in include_str!("fixtures/search_seed.sql").split("-- split") {
        let statement = statement.trim();
        if statement.starts_with("VACUUM") {
            // Also merges the GIN pending lists, as autovacuum would.
            sqlx::raw_sql(sqlx::AssertSqlSafe(statement.to_owned()))
                .execute(app.db())
                .await
                .expect("vacuum");
        } else {
            sqlx::query(sqlx::AssertSqlSafe(statement.to_owned()))
                .bind(count)
                .execute(app.db())
                .await
                .expect("seed");
        }
    }
}

async fn plan(
    app: &TestApp,
    sql: &str,
    params: &[oxidocket::search::oql::compile::Param],
) -> String {
    let rows: Vec<(String,)> = bind_all(
        sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN {sql}"))),
        params,
    )
    .try_map(|r| sqlx::FromRow::from_row(&r))
    .fetch_all(app.db())
    .await
    .expect("explain");
    rows.into_iter().map(|r| r.0).collect::<Vec<_>>().join("\n")
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn text_search_uses_the_trigram_indexes_at_scale(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "AAA").await;
    for key in ["BBB", "CCC", "DDD"] {
        create_project(&app, &t.admin, key).await;
        add_member(&app, key, &t.admin, &t.member, "member").await;
    }
    create_project(&app, &t.outsider, "EEE").await;
    seed(&app, 12_000).await;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM issues")
        .fetch_one(app.db())
        .await
        .expect("count");
    assert_eq!(count, 12_000);
    let member = t.member.id;
    let visible: Vec<uuid::Uuid> =
        sqlx::query_scalar("SELECT id FROM projects WHERE project_role_of($1, id) IS NOT NULL")
            .bind(member)
            .fetch_all(app.db())
            .await
            .expect("visible");
    assert_eq!(visible.len(), 4);

    // Quick search.
    let mut sql = Sql::new(member);
    let text =
        issue_statement(&mut sql, visible.clone(), false, "invoice stale", 10).expect("statement");
    let p = plan(&app, &text, &sql.params).await;
    assert!(p.contains("issues_summary_trgm_idx"), "{p}");

    // OQL text search.
    let ctx = Ctx::new(member, &app.state.config.secret_key);
    let (compiled, mut sql) =
        check("text ~ \"invoice stale\" ORDER BY updated DESC", &ctx).expect("oql");
    let visible_sql = sql.visible(visible.clone());
    let text =
        oxidocket::search::issues::statement(&compiled, &visible_sql, false, None, &mut sql, 50);
    let p = plan(&app, &text, &sql.params).await;
    assert!(p.contains("issues_summary_trgm_idx"), "{p}");

    // That is how it runs for someone who sees every project. The member
    // cannot see EEE: their transaction keeps the table-wide trigram
    // indexes (whose cost depends on hidden issues' text) out of the plan,
    // and every content condition is only evaluated on rows of visible
    // projects (the CASE guard), so hidden text is never even compared.
    for oql in [
        "text ~ \"invoice stale\"",
        "label = ui",
        "summary ~ log ORDER BY summary DESC",
        "comment ~ \"security review\"",
        "label ~ sec OR text ~ invoice",
    ] {
        let (compiled, mut sql) = check(oql, &ctx).expect("oql");
        let visible_sql = sql.visible(visible.clone());
        let text =
            oxidocket::search::issues::statement(&compiled, &visible_sql, true, None, &mut sql, 50);
        let mut tx = app.db().begin().await.expect("tx");
        let scoped = oxidocket::search::guard::scope(&mut tx, member)
            .await
            .expect("scope");
        assert_eq!(scoped.projects.len(), 4);
        assert!(scoped.restricted);
        let rows: Vec<(String,)> = bind_all(
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "EXPLAIN {}",
                scoped.sql(&text)
            ))),
            &sql.params,
        )
        .try_map(|r| sqlx::FromRow::from_row(&r))
        .fetch_all(&mut *tx)
        .await
        .expect("explain");
        tx.rollback().await.expect("rollback");
        let p = rows.into_iter().map(|r| r.0).collect::<Vec<_>>().join("\n");
        assert!(!p.contains("trgm") && !p.contains("Bitmap"), "{oql}: {p}");
        // Every content test (ILIKE, @>) sits inside the CASE that checks
        // the project first.
        // (`label ~` unnests the row's own labels in a correlated subplan
        // that the CASE invokes, so its `v ~~*` filter has no project.)
        for line in p
            .lines()
            .filter(|l| l.contains("~~*") || l.contains("@>"))
            .filter(|l| !l.contains("(v ~~*"))
        {
            // The planner prints `project_id` with or without the `i.` alias.
            let case = line
                .find("CASE WHEN (project_id = ANY")
                .or_else(|| line.find("CASE WHEN (i.project_id = ANY"))
                .or_else(|| line.find("CASE WHEN (ci.project_id = ANY"))
                .unwrap_or(usize::MAX);
            let content = [line.find("~~*"), line.find("@>")]
                .into_iter()
                .flatten()
                .min()
                .unwrap_or(0);
            assert!(case < content, "{oql}: content before visibility: {line}");
        }
        assert!(p.contains("CASE WHEN"), "{oql}: {p}");
    }

    // And the results are right: only the member's projects, every word matching.
    let res = search(&app, &t.member, "text ~ \"invoice stale\"").await;
    res.assert_status(200);
    let items = res.json["items"].as_array().expect("items");
    assert_ne!(items.len(), 0);
    assert!(
        items
            .iter()
            .all(|i| !i["key"].as_str().unwrap_or("").starts_with("EEE"))
    );
    let quick = app
        .get("/api/v1/search?q=invoice%20stale")
        .token(&t.member)
        .send()
        .await;
    assert_ne!(quick.json["issues"].as_array().expect("hits").len(), 0);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn filter_description_may_be_null(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = fixture(&app).await;
    let f = create_filter(
        &app,
        &t.member,
        json!({ "name": "Mine", "oql": "assignee = me()", "description": null }),
    )
    .await;
    assert_eq!(f["description"], "");
    let res = app
        .patch(&format!("/api/v1/filters/{}", f["id"].as_str().unwrap()))
        .token(&t.member)
        .json(json!({ "description": null }))
        .send()
        .await;
    res.assert_status(200);
    assert_eq!(res.json["description"], "");
}
