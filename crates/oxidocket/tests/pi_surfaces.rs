// SPDX-License-Identifier: MPL-2.0

//! Email addresses written into free text, end to end: nothing in the raw
//! database holds them, every read surface still shows them, exact search
//! finds them, an administrator can find and erase them.
#![allow(clippy::unwrap_used, clippy::too_many_lines, clippy::assert_is_empty)]

mod common;
mod mcp_support;
mod pi_support;
mod portability_support;
mod scan_support;
mod work_support;

use common::{TestApp, TestUser, rows_read};
use oxidocket::{
    coord::{jobs, shutdown::Shutdown},
    pi,
};
use pi_support::{assert_nowhere, body_of};
use portability_support::run_jobs;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;
use work_support::{Team, create_issue, team};

/// One address per place, so a leak names the field that leaked.
pub struct Addresses {
    pub project: &'static str,
    pub summary: &'static str,
    pub description: &'static str,
    pub renamed: &'static str,
    pub comment: &'static str,
    pub edited_comment: &'static str,
    pub goal: &'static str,
    pub filter_name: &'static str,
    pub filter_description: &'static str,
    pub filter_oql: &'static str,
    pub board_oql: &'static str,
    pub token: &'static str,
    pub mcp: &'static str,
    pub mentioned: &'static str,
    pub job: &'static str,
    pub page_title: &'static str,
    pub page_body: &'static str,
    pub space_reason: &'static str,
}

pub const A: Addresses = Addresses {
    project: "Project.pi7q@zz-pi-test.example",
    summary: "Summary.pi7q@zz-pi-test.example",
    description: "Description.pi7q@zz-pi-test.example",
    renamed: "Renamed.pi7q@zz-pi-test.example",
    comment: "Comment.pi7q@zz-pi-test.example",
    edited_comment: "EditedComment.pi7q@zz-pi-test.example",
    goal: "Goal.pi7q@zz-pi-test.example",
    filter_name: "FilterName.pi7q@zz-pi-test.example",
    filter_description: "FilterDescription.pi7q@zz-pi-test.example",
    filter_oql: "FilterOql.pi7q@zz-pi-test.example",
    board_oql: "BoardOql.pi7q@zz-pi-test.example",
    token: "Token.pi7q@zz-pi-test.example",
    mcp: "Mcp.pi7q@zz-pi-test.example",
    mentioned: "Mentioned.pi7q@zz-pi-test.example",
    job: "Job.pi7q@zz-pi-test.example",
    page_title: "PageTitle.pi7q@zz-pi-test.example",
    page_body: "PageBody.pi7q@zz-pi-test.example",
    space_reason: "SpaceReason.pi7q@zz-pi-test.example",
};

impl Addresses {
    pub fn all(&self) -> Vec<&'static str> {
        vec![
            self.project,
            self.summary,
            self.description,
            self.renamed,
            self.comment,
            self.edited_comment,
            self.goal,
            self.filter_name,
            self.filter_description,
            self.filter_oql,
            self.board_oql,
            self.token,
            self.mcp,
            self.mentioned,
            self.job,
            self.page_title,
            self.page_body,
            self.space_reason,
        ]
    }
}

/// Everything the tests look at, created through the API.
pub struct Fx {
    pub app: TestApp,
    pub t: Team,
    pub root: TestUser,
    pub issue: String,
    pub issue_id: String,
    pub second: String,
    pub comment_id: String,
    pub board_id: String,
    pub scoped_board_id: String,
    pub kanban_id: String,
    pub sprint_id: String,
    pub filter_id: String,
    pub page_id: String,
}

pub async fn fixture(pool: PgPool) -> Fx {
    let app = TestApp::new(pool);
    let root = app.admin("root").await;
    let t = team(&app, "PIT").await;
    let (admin, member) = (&t.admin, &t.member);

    // The project's description (a project admin).
    app.patch("/api/v1/projects/PIT")
        .token(admin)
        .json(json!({ "description": format!("Ask {}", A.project) }))
        .send()
        .await
        .assert_status(200);

    // An issue, then edited (history keeps what it was and what it became).
    let issue = create_issue(
        &app,
        member,
        "PIT",
        json!({ "summary": format!("Mail {} today", A.summary), "description": format!("Please reply to {}.", A.description) }),
    )
    .await;
    let key = issue["key"].as_str().unwrap().to_owned();
    let issue_id = issue["id"].as_str().unwrap().to_owned();
    app.patch(&format!("/api/v1/issues/{key}"))
        .token(member)
        .json(json!({ "summary": format!("Mail {} instead", A.renamed) }))
        .send()
        .await
        .assert_status(200);

    // A comment, then edited.
    let comment = app
        .post(&format!("/api/v1/issues/{key}/comments"))
        .token(member)
        .json(json!({ "body": format!("Wrote to {}", A.comment) }))
        .send()
        .await;
    comment.assert_status(201);
    let comment_id = comment.json["id"].as_str().unwrap().to_owned();
    app.patch(&format!("/api/v1/issues/{key}/comments/{comment_id}"))
        .token(member)
        .json(json!({ "body": format!("Wrote to {} (typo)", A.edited_comment) }))
        .send()
        .await
        .assert_status(200);

    // A scrum board with a sprint goal, and a board scoped by OQL.
    let board = app
        .post("/api/v1/projects/PIT/boards")
        .token(admin)
        .json(json!({ "name": "Sprints", "kind": "scrum" }))
        .send()
        .await;
    board.assert_status(201);
    let board_id = board.json["id"].as_str().unwrap().to_owned();
    let sprint = app
        .post(&format!("/api/v1/boards/{board_id}/sprints"))
        .token(admin)
        .json(json!({ "goal": format!("Reach {}", A.goal) }))
        .send()
        .await;
    sprint.assert_status(201);
    let sprint_id = sprint.json["id"].as_str().unwrap().to_owned();
    let scoped = app
        .post("/api/v1/projects/PIT/boards")
        .token(admin)
        .json(json!({
            "name": "Scoped", "kind": "kanban",
            "filter_oql": format!("text ~ \"{}\"", A.board_oql)
        }))
        .send()
        .await;
    scoped.assert_status(201);
    let scoped_board_id = scoped.json["id"].as_str().unwrap().to_owned();
    let kanban = app
        .post("/api/v1/projects/PIT/boards")
        .token(admin)
        .json(json!({ "name": "Kanban", "kind": "kanban" }))
        .send()
        .await;
    kanban.assert_status(201);
    let kanban_id = kanban.json["id"].as_str().unwrap().to_owned();

    // A saved filter.
    let filter = app
        .post("/api/v1/filters")
        .token(member)
        .json(json!({
            "name": format!("For {}", A.filter_name),
            "description": format!("Owned by {}", A.filter_description),
            "oql": format!("text ~ \"{}\"", A.filter_oql)
        }))
        .send()
        .await;
    filter.assert_status(201);
    let filter_id = filter.json["id"].as_str().unwrap().to_owned();

    // A page (its slug is made of the title), and one below it.
    let page = app
        .post("/api/v1/projects/PIT/pages")
        .token(member)
        .json(json!({
            "title": format!("Ask {}", A.page_title),
            "body": format!("or {}", A.page_body)
        }))
        .send()
        .await;
    page.assert_status(201);
    let page_id = page.json["id"].as_str().unwrap().to_owned();
    app.post("/api/v1/projects/PIT/pages")
        .token(member)
        .json(json!({ "title": "Below", "parent_id": page_id }))
        .send()
        .await
        .assert_status(201);

    // An administrator opens someone's space, and says why.
    let space = app
        .post("/api/v1/me/space")
        .token(member)
        .json(json!({}))
        .send()
        .await;
    space.assert_status(201);
    let space = space.json["id"].as_str().unwrap().to_owned();
    app.post(&format!("/api/v1/admin/spaces/{space}/access"))
        .token(&app.in_person(&root).await)
        .json(json!({ "reason": format!("Asked by {}", A.space_reason) }))
        .send()
        .await
        .assert_status(201);

    // A token name (browser sessions only).
    let cookie = app.session(member).await;
    app.post("/api/v1/me/tokens")
        .session(&cookie)
        .json(json!({ "name": format!("ci of {}", A.token), "scopes": ["read"] }))
        .send()
        .await
        .assert_status(201);

    // An issue made by an MCP agent, and one that mentions the project admin.
    let agent = app.mcp_key(member, &["issues.create"]).await;
    let made = mcp_support::call(
        &app,
        &agent,
        "create_issue",
        json!({ "project": "PIT", "summary": format!("Agent asks {}", A.mcp) }),
    )
    .await;
    made.ok();
    let second = create_issue(
        &app,
        member,
        "PIT",
        json!({
            "summary": format!("Mention {}", A.mentioned),
            "description": format!("@{} please look", admin.username)
        }),
    )
    .await;
    let second = second["key"].as_str().unwrap().to_owned();
    app.post(&format!("/api/v1/issues/{key}/links"))
        .token(member)
        .json(json!({ "kind": "relates_to", "issue": second }))
        .send()
        .await
        .assert_status(201);
    run_jobs(&app).await;

    // A job that failed while handling an address.
    let id = jobs::enqueue(app.db(), "test.pi", json!({}), None)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE jobs SET status = 'running', attempts = 1, locked_by = 'w',
                locked_until = now() + interval '300 seconds' WHERE id = $1",
    )
    .bind(id)
    .execute(app.db())
    .await
    .unwrap();
    let job = jobs::get(app.db(), id).await.unwrap().unwrap();
    let failed: anyhow::Result<Value> = Err(anyhow::anyhow!("could not mail {}", A.job));
    jobs::record_outcome(app.db(), &job, "w", &failed, &Shutdown::default())
        .await
        .unwrap();

    Fx {
        app,
        t,
        root,
        issue: key,
        issue_id,
        second,
        comment_id,
        board_id,
        scoped_board_id,
        kanban_id,
        sprint_id,
        filter_id,
        page_id,
    }
}

// ------------------------------------------------------------------ raw scan

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn no_column_of_any_table_holds_an_address_written_into_free_text(pool: PgPool) {
    let fx = fixture(pool.clone()).await;
    for address in A.all() {
        assert_nowhere(&pool, address).await;
    }
    // The same, as a backup sees it.
    pi_support::assert_dump_clean(&pool, &A.all());
    // What was written is stored: sealed values and references, nothing else.
    let values: i64 = sqlx::query_scalar("SELECT count(*) FROM pi_values")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(values >= 14, "{values} sealed values");
    // The database still answers for the owner of each field.
    let owners: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT owner_table || '.' || owner_column FROM pi_values ORDER BY 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    // Every column classified as tokenised free text holds values here: the
    // fixture writes each of them through the real API.
    for (table, column, class) in oxidocket::pii::COLUMNS {
        if *class == oxidocket::pii::Class::Tokenised {
            let expected = format!("{table}.{column}");
            assert!(owners.contains(&expected), "{expected} in {owners:?}");
        }
    }
    drop(fx);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn job_errors_and_audit_copies_are_redacted_never_tokenised(pool: PgPool) {
    let fx = fixture(pool.clone()).await;
    let error: String = sqlx::query_scalar("SELECT last_error FROM jobs WHERE kind = 'test.pi'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(error, "could not mail [email]");
    // Deleting an issue copies its title into the log: without the address.
    fx.app
        .delete(&format!("/api/v1/issues/{}", fx.second))
        .token(&fx.t.admin)
        .send()
        .await
        .assert_status(204);
    let data: Value = sqlx::query_scalar(
        "SELECT data FROM audit_log WHERE action = 'issue.delete' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(data["summary"], "Mention [email]");
}

// ------------------------------------------------------------------ read side

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn every_surface_shows_the_original_text(pool: PgPool) {
    let fx = fixture(pool).await;
    let (app, t) = (&fx.app, &fx.t);
    let (member, admin) = (&t.member, &t.admin);
    let key = &fx.issue;

    // Issue: detail, list (with and without descriptions), parent.
    let issue = app
        .get(&format!("/api/v1/issues/{key}"))
        .token(member)
        .send()
        .await;
    issue.assert_status(200);
    assert_eq!(issue.json["summary"], format!("Mail {} instead", A.renamed));
    assert_eq!(
        issue.json["description"],
        format!("Please reply to {}.", A.description)
    );
    let list = body_of(
        app,
        member,
        "/api/v1/projects/PIT/issues?include=description",
    )
    .await;
    for a in [A.renamed, A.description, A.mcp, A.mentioned] {
        assert!(list.contains(a), "list shows {a}");
    }
    // Comments and the activity feed (comment bodies, history old and new).
    let comments = body_of(app, member, &format!("/api/v1/issues/{key}/comments")).await;
    assert!(comments.contains(A.edited_comment), "{comments}");
    let activity = body_of(app, member, &format!("/api/v1/issues/{key}/activity")).await;
    for a in [A.summary, A.renamed, A.edited_comment] {
        assert!(activity.contains(a), "activity shows {a}: {activity}");
    }
    // Links show the other issue's summary.
    let links = body_of(app, member, &format!("/api/v1/issues/{key}/links")).await;
    assert!(links.contains(A.mentioned), "{links}");
    // The project, its sprints and boards.
    let project = body_of(app, admin, "/api/v1/projects/PIT").await;
    assert!(project.contains(A.project));
    assert!(
        body_of(app, admin, "/api/v1/projects")
            .await
            .contains(A.project)
    );
    let sprint = body_of(app, admin, &format!("/api/v1/sprints/{}", fx.sprint_id)).await;
    assert!(sprint.contains(A.goal));
    assert!(
        body_of(
            app,
            admin,
            &format!("/api/v1/boards/{}/sprints", fx.board_id)
        )
        .await
        .contains(A.goal)
    );
    let board = body_of(
        app,
        admin,
        &format!("/api/v1/boards/{}", fx.scoped_board_id),
    )
    .await;
    assert!(
        board.contains(&format!("text ~ \\\"{}\\\"", A.board_oql)),
        "{board}"
    );
    let view = body_of(app, admin, &format!("/api/v1/boards/{}/view", fx.kanban_id)).await;
    assert!(view.contains(A.renamed), "board cards: {view}");
    let backlog = body_of(
        app,
        admin,
        &format!("/api/v1/boards/{}/backlog", fx.board_id),
    )
    .await;
    assert!(backlog.contains(A.renamed), "backlog: {backlog}");
    // Saved filters: the name, description and query as written.
    let filter = body_of(app, member, &format!("/api/v1/filters/{}", fx.filter_id)).await;
    for a in [A.filter_name, A.filter_description, A.filter_oql] {
        assert!(filter.contains(a), "filter shows {a}: {filter}");
    }
    assert!(
        body_of(app, member, "/api/v1/filters")
            .await
            .contains(A.filter_name)
    );
    // Pages: the page, its version, and its title in the tree and the trash.
    let page = format!("/api/v1/pages/{}", fx.page_id);
    for path in [page.clone(), format!("{page}/versions/1")] {
        let shown = body_of(app, member, &path).await;
        for a in [A.page_title, A.page_body] {
            assert!(shown.contains(a), "{path} shows {a}: {shown}");
        }
    }
    let versions = format!("{page}/versions");
    for path in ["/api/v1/projects/PIT/pages", versions.as_str()] {
        let shown = body_of(app, member, path).await;
        assert!(shown.contains(A.page_title), "{path}: {shown}");
    }
    app.delete(&page)
        .token(member)
        .send()
        .await
        .assert_status(204);
    let trash = body_of(app, member, "/api/v1/projects/PIT/pages/trash").await;
    assert!(trash.contains(A.page_title), "{trash}");
    // Tokens.
    let cookie = app.session(member).await;
    let tokens = app.get("/api/v1/me/tokens").session(&cookie).send().await;
    tokens.assert_status(200);
    assert!(tokens.text().contains(A.token));
    // Notifications (the issue's summary), search results, quick search,
    // suggestions and recent issues.
    let inbox = body_of(app, admin, "/api/v1/notifications").await;
    assert!(inbox.contains(A.mentioned), "{inbox}");
    let found = body_of(app, member, "/api/v1/search/issues?oql=project%20%3D%20PIT").await;
    assert!(found.contains(A.renamed), "{found}");
    let quick = body_of(app, member, "/api/v1/search?q=instead").await;
    assert!(quick.contains(A.renamed), "{quick}");
    let suggest = body_of(
        app,
        member,
        "/api/v1/search/suggest?oql=parent%20%3D%20&pos=9",
    )
    .await;
    assert!(
        suggest.contains(A.renamed),
        "issue suggestions show the summary: {suggest}"
    );
    app.post("/api/v1/search/recent")
        .token(member)
        .json(json!({ "issue": key }))
        .send()
        .await;
    assert!(
        body_of(app, member, "/api/v1/search/recent")
            .await
            .contains(A.renamed)
    );
    // The administrators' audit view resolves what an entry is about (a
    // filter, a token) to its name as it is now.
    let audit = body_of(app, &fx.root, "/api/v1/admin/audit?limit=200").await;
    for a in [A.filter_name, A.token] {
        assert!(audit.contains(a), "the audit view shows {a}: {audit}");
    }
    assert!(
        !audit.contains('\u{E000}'),
        "no reference in the audit view"
    );
    // MCP: reading and searching.
    let agent = app.mcp_key(member, &["issues.read", "issues.search"]).await;
    let got = mcp_support::call(app, &agent, "get_issue", json!({ "issue": key })).await;
    assert!(got.ok().to_string().contains(A.description), "{got:?}");
    let searched = mcp_support::call(
        app,
        &agent,
        "search_issues",
        json!({ "oql": "project = PIT" }),
    )
    .await;
    assert!(searched.ok().to_string().contains(A.mcp), "{searched:?}");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_export_carries_the_text_as_written(pool: PgPool) {
    let fx = fixture(pool).await;
    let bytes =
        portability_support::export(&fx.app, &fx.t.admin, "/api/v1/projects/PIT/export").await;
    let members = portability_support::unpack(&bytes);
    let all: String = members
        .iter()
        .map(|(_, data)| String::from_utf8_lossy(data).into_owned())
        .collect();
    let missing: Vec<&str> = [
        A.project,
        A.summary,
        A.description,
        A.renamed,
        A.comment,
        A.edited_comment,
        A.goal,
        A.mcp,
        A.mentioned,
        A.board_oql,
    ]
    .into_iter()
    .filter(|a| !all.contains(*a))
    .collect();
    let names: Vec<&String> = members.iter().map(|m| &m.0).collect();
    let issues = members
        .iter()
        .find(|m| m.0 == "issues.ndjson")
        .map(|m| String::from_utf8_lossy(&m.1).into_owned())
        .unwrap_or_default();
    assert!(
        missing.is_empty(),
        "the archive lacks {missing:?} ({names:?}) {issues}"
    );
    assert!(!all.contains('\u{E000}'), "no reference leaves the server");
}

/// What a restricted caller's search costs must not depend on how many values
/// of the address sit in projects the caller cannot see (nor on how popular the
/// address is): the same search by a member while many hidden values hold the
/// address stays well inside its time limit, run again and again (the plan is
/// generic for such a caller). A plan that nests a loop over the hits, such as
/// a set of hits joined to the candidate rows, takes seconds and answers 422.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_popular_address_costs_a_restricted_member_the_same_whoever_else_holds_it(pool: PgPool) {
    let fx = fixture(pool.clone()).await;
    let (app, m, root) = (&fx.app, &fx.t.member, &fx.root);
    app.post("/api/v1/projects")
        .token(root)
        .json(json!({ "key": "HID", "name": "Hidden", "visibility": "private" }))
        .send()
        .await
        .assert_status(201);
    let address = "popular.pi9r@zz-miss.example";
    let bidx = pi::detect::blind_index(&app.state.config.secret_key, "email", address)
        .unwrap()
        .to_vec();
    // Six thousand more issues in the member's project, a tenth of them with
    // the address; and a hundred and twenty thousand values of it in the hidden one.
    sqlx::query(
        "INSERT INTO issues (id, project_id, number, type_id, status_id, summary, description,
                             rank, created_at, updated_at)
         SELECT gen_random_uuid(), p.id, 1000 + n,
                (SELECT id FROM issue_types WHERE project_id = p.id LIMIT 1),
                (SELECT id FROM statuses WHERE project_id = p.id LIMIT 1),
                'Scale issue ' || n, 'plain', lpad((5000 + n)::text, 12, '0'),
                now() - make_interval(secs => n), now() - make_interval(secs => n)
           FROM projects p, generate_series(1, 6000) n WHERE p.key = 'PIT'",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO pi_values (id, kind, owner_table, owner_id, owner_column, value_ct, value_bidx, project_id)
         SELECT gen_random_uuid(), 'email', 'issues', i.id::text, 'description', '\\x00'::bytea, $1, i.project_id
           FROM issues i WHERE i.number > 1000 AND i.number % 10 = 0",
    )
    .bind(&bidx)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO pi_values (id, kind, owner_table, owner_id, owner_column, value_ct, value_bidx, project_id)
         SELECT gen_random_uuid(), 'email', 'issues', gen_random_uuid()::text, 'description', '\\x00'::bytea, $1,
                (SELECT id FROM projects WHERE key = 'HID')
           FROM generate_series(1, 120000)",
    )
    .bind(&bidx)
    .execute(&pool)
    .await
    .unwrap();
    for table in ["issues", "pi_values", "pi_value_aliases"] {
        sqlx::query(sqlx::AssertSqlSafe(format!("ANALYZE {table}")))
            .execute(&pool)
            .await
            .unwrap();
    }
    // The plan of the quick search's statement, as a restricted caller runs it
    // (generic, no bitmap scans): the candidate rows are looked up through the
    // owner index, not joined to a set of every hit (that nests a loop over
    // them: the hits times the rows).
    let project: Uuid = sqlx::query_scalar("SELECT id FROM projects WHERE key = 'PIT'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut sql = oxidocket::search::oql::compile::Sql::new(Uuid::nil())
        .with_key(&app.state.config.secret_key);
    let statement =
        oxidocket::search::quick::issue_statement(&mut sql, vec![project], true, address, 10)
            .unwrap();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query(
        "SELECT set_config('enable_bitmapscan', 'off', true),
            set_config('plan_cache_mode', 'force_generic_plan', true)",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    let plan: Vec<String> = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "EXPLAIN (GENERIC_PLAN) {statement}"
    )))
    .fetch_all(&mut *tx)
    .await
    .unwrap()
    .iter()
    .map(|row| sqlx::Row::get::<String, _>(row, 0))
    .collect();
    let plan = plan.join("\n");
    assert!(plan.contains("pi_values_owner_idx"), "{plan}");
    assert!(!plan.contains("Materialize"), "{plan}");
    drop(tx);
    let mut times = Vec::new();
    for round in 0..8 {
        let started = std::time::Instant::now();
        let res = app
            .get(&format!("/api/v1/search?q={}", urlencode(address)))
            .token(m)
            .send()
            .await;
        res.assert_status(200);
        assert!(
            !res.json["issues"].as_array().unwrap().is_empty(),
            "round {round}: {}",
            res.text()
        );
        times.push(started.elapsed());
    }
    // (A bad plan is slow each time, a busy computer only now and then. PostgreSQL can
    // change to another plan after five.)
    let best = times[5..].iter().min().unwrap();
    assert!(best.as_millis() < 1200, "{times:?}");
}

/// An export reads the values of a row only when a text of it holds a
/// reference, so every text column that can hold one must be one it checks:
/// each address below is the only one in its row (the other texts are plain).
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_export_carries_an_address_that_is_alone_in_its_column(pool: PgPool) {
    let fx = fixture(pool).await;
    let (app, m) = (&fx.app, &fx.t.member);
    let alone = [
        "Only.Summary.pi9r@zz-miss.example",
        "Only.Description.pi9r@zz-miss.example",
        "Only.Comment.pi9r@zz-miss.example",
        "Only.Old.pi9r@zz-miss.example",
        "Only.New.pi9r@zz-miss.example",
        "Only.FilterName.pi9r@zz-miss.example",
        "Only.FilterDescription.pi9r@zz-miss.example",
        "Only.FilterOql.pi9r@zz-miss.example",
    ];
    let make = |summary: String, description: String| async move {
        create_issue(
            app,
            m,
            "PIT",
            json!({ "summary": summary, "description": description }),
        )
        .await["key"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    make(format!("hello {}", alone[0]), "plain".to_owned()).await;
    make("plain".to_owned(), format!("hello {}", alone[1])).await;
    let key = make("plain too".to_owned(), "plain".to_owned()).await;
    app.post(&format!("/api/v1/issues/{key}/comments"))
        .token(m)
        .json(json!({ "body": format!("hello {}", alone[2]) }))
        .send()
        .await
        .assert_status(201);
    // History: a summary that held an address and no longer does (the old
    // value alone), and one that came to hold it (the new value alone).
    let old = make(format!("was {}", alone[3]), "plain".to_owned()).await;
    app.patch(&format!("/api/v1/issues/{old}"))
        .token(m)
        .json(json!({ "summary": "now plain" }))
        .send()
        .await
        .assert_status(200);
    let new = make("was plain".to_owned(), "plain".to_owned()).await;
    app.patch(&format!("/api/v1/issues/{new}"))
        .token(m)
        .json(json!({ "summary": format!("now {}", alone[4]) }))
        .send()
        .await
        .assert_status(200);
    for body in [
        json!({ "name": format!("by {}", alone[5]), "description": "plain", "oql": "priority = high", "visibility": "project", "project": "PIT" }),
        json!({ "name": "plain filter two", "description": format!("by {}", alone[6]), "oql": "priority = high", "visibility": "project", "project": "PIT" }),
        json!({ "name": "plain filter three", "description": "plain", "oql": format!("text ~ \"{}\"", alone[7]), "visibility": "project", "project": "PIT" }),
    ] {
        app.post("/api/v1/filters")
            .token(m)
            .json(body)
            .send()
            .await
            .assert_status(201);
    }
    let bytes =
        portability_support::export(&fx.app, &fx.t.admin, "/api/v1/projects/PIT/export").await;
    let all: String = portability_support::unpack(&bytes)
        .iter()
        .map(|(_, data)| String::from_utf8_lossy(data).into_owned())
        .collect();
    let missing: Vec<&&str> = alone.iter().filter(|a| !all.contains(**a)).collect();
    assert!(missing.is_empty(), "the archive lacks {missing:?}");
    assert!(!all.contains('\u{E000}'), "no reference leaves the server");
}

// ------------------------------------------------------------------- search

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_address_is_found_whole_in_summaries_descriptions_and_comments(pool: PgPool) {
    let fx = fixture(pool).await;
    let (app, m) = (&fx.app, &fx.t.member);
    let search = |oql: String| {
        let path = format!("/api/v1/search/issues?oql={}", urlencode(&oql));
        async move {
            let res = app.get(&path).token(m).send().await;
            res.assert_status(200);
            res.json["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["key"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        }
    };
    // Summary (current), description, and comment: any case.
    assert_eq!(
        search(format!("text ~ \"{}\"", A.renamed)).await,
        vec![fx.issue.clone()]
    );
    assert_eq!(
        search(format!("text ~ \"{}\"", A.description.to_lowercase())).await,
        vec![fx.issue.clone()]
    );
    assert_eq!(
        search(format!("comment ~ \"{}\"", A.edited_comment.to_uppercase())).await,
        vec![fx.issue.clone()]
    );
    assert_eq!(
        search(format!("summary ~ \"{}\"", A.renamed)).await,
        vec![fx.issue.clone()]
    );
    // The comment's address is not in the text columns, nor the reverse.
    assert!(
        search(format!("text ~ \"{}\"", A.edited_comment))
            .await
            .is_empty()
    );
    assert!(
        search(format!("comment ~ \"{}\"", A.description))
            .await
            .is_empty()
    );
    // The first spelling of an edited address is gone with the edit.
    assert!(search(format!("text ~ \"{}\"", A.summary)).await.is_empty());
    // The column is part of the search: an address in the description is not
    // in the summary, and the other way round.
    assert!(
        search(format!("summary ~ \"{}\"", A.description))
            .await
            .is_empty()
    );
    assert!(
        search(format!("description ~ \"{}\"", A.renamed))
            .await
            .is_empty()
    );
    assert_eq!(
        search(format!("description ~ \"{}\"", A.description)).await,
        vec![fx.issue.clone()]
    );
    // A fragment of an address matches nothing inside it; other words do.
    assert!(
        search("text ~ \"Renamed.pi7q\"".to_owned())
            .await
            .is_empty()
    );
    assert!(
        search("text ~ \"zz-pi-test.example\"".to_owned())
            .await
            .is_empty()
    );
    assert_eq!(
        search("text ~ \"reply\"".to_owned()).await,
        vec![fx.issue.clone()]
    );
    // An address and another word together.
    assert_eq!(
        search(format!("text ~ \"{} reply\"", A.description)).await,
        vec![fx.issue.clone()]
    );
    assert!(
        search(format!("text ~ \"{} nonsense\"", A.description))
            .await
            .is_empty()
    );
    // Quick search and the project's list filter `q`.
    let quick = body_of(
        app,
        m,
        &format!("/api/v1/search?q={}", urlencode(A.renamed)),
    )
    .await;
    assert!(quick.contains(&fx.issue), "{quick}");
    let quick = body_of(
        app,
        m,
        &format!("/api/v1/search?q={}", urlencode("Renamed.pi7q")),
    )
    .await;
    assert!(
        !quick.contains(&fx.issue),
        "a fragment finds nothing: {quick}"
    );
    let listed = body_of(
        app,
        m,
        &format!(
            "/api/v1/projects/PIT/issues?q={}",
            urlencode(&A.description.to_uppercase())
        ),
    )
    .await;
    assert!(listed.contains(&fx.issue), "{listed}");
    let listed = body_of(app, m, "/api/v1/projects/PIT/issues?q=Description.pi7q").await;
    assert!(!listed.contains(&fx.issue), "{listed}");
}

/// A caller who cannot see every project is searched for under the guard of
/// `search::guard`: no bitmap scans, generic plans. Every address search works
/// for such a caller (a plan that needs a bitmap scan, such as one OR inside
/// one index scan, would fall back to scanning every value).
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn address_searches_work_for_a_member_who_cannot_see_every_project(pool: PgPool) {
    let fx = fixture(pool.clone()).await;
    let (app, m, root) = (&fx.app, &fx.t.member, &fx.root);
    app.post("/api/v1/projects")
        .token(root)
        .json(json!({ "key": "HID", "name": "Hidden", "visibility": "private" }))
        .send()
        .await
        .assert_status(201);
    // An address glued to a word (found as an alias) is searched the same way.
    let glued = "Glued.pi9r@zz-miss.example";
    app.patch(&format!("/api/v1/issues/{}", fx.issue))
        .token(m)
        .json(json!({ "description": format!("write {glued}.Thanks") }))
        .send()
        .await
        .assert_status(200);
    for address in [A.renamed, glued] {
        let quick = body_of(app, m, &format!("/api/v1/search?q={}", urlencode(address))).await;
        assert!(quick.contains(&fx.issue), "quick search {address}: {quick}");
        let oql = body_of(
            app,
            m,
            &format!(
                "/api/v1/search/issues?oql={}",
                urlencode(&format!("text ~ \"{address}\""))
            ),
        )
        .await;
        assert!(oql.contains(&fx.issue), "text ~ {address}: {oql}");
        assert!(oql.contains("\"total\""), "{oql}");
        let listed = body_of(
            app,
            m,
            &format!("/api/v1/projects/PIT/issues?q={}", urlencode(address)),
        )
        .await;
        assert!(listed.contains(&fx.issue), "list q {address}: {listed}");
    }
    let absent = body_of(app, m, "/api/v1/search?q=absent.pi9r%40zz-miss.example").await;
    assert!(!absent.contains(&fx.issue), "{absent}");
}

/// The address predicate of a restricted search is served by btree indexes
/// alone: planned as the guard plans it (no bitmap scans, a generic plan, and
/// no sequential scan to fall back on), it reads `pi_values` and
/// `pi_value_aliases` through indexes (which index of `pi_values` depends on
/// the statistics).
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn the_address_predicate_needs_no_bitmap_scan(pool: PgPool) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query(
        "SELECT set_config('enable_bitmapscan', 'off', true),
                set_config('plan_cache_mode', 'force_generic_plan', true),
                set_config('enable_seqscan', 'off', true)",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    // (the lookup, what its plan must contain)
    let lookups = [
        (pi::search::Lookup::Rows, "pi_values_owner_idx"),
        (
            pi::search::Lookup::Set {
                visible: Some("$2::uuid[]"),
            },
            "project_id = ANY",
        ),
    ];
    for (lookup, expected) in lookups {
        for (table, id, columns) in [
            ("issues", "i.id", ["summary", "description"].as_slice()),
            ("comments", "c.id", ["body"].as_slice()),
        ] {
            let predicate = pi::search::mentions_sql(table, id, columns, "$1::bytea", lookup);
            let alias = &id[..id.find('.').unwrap()];
            let plan: Vec<String> = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
                "EXPLAIN (GENERIC_PLAN) SELECT 1 FROM {table} {alias} WHERE {predicate}"
            )))
            .fetch_all(&mut *tx)
            .await
            .unwrap()
            .iter()
            .map(|row| sqlx::Row::get::<String, _>(row, 0))
            .collect();
            let plan = plan.join("\n");
            for table in ["pi_values", "pi_value_aliases"] {
                assert!(
                    !plan.contains(&format!("Seq Scan on {table}")),
                    "{lookup:?}: {table} is scanned whole: {plan}"
                );
            }
            assert!(plan.contains(expected), "{lookup:?}: {plan}");
            assert!(plan.contains("pi_value_aliases_pkey"), "{lookup:?}: {plan}");
        }
    }
}

/// An address that only reads as another (`ada@news.acme.cloud` is read as
/// `ada@news.acme` followed by a glued word) may be a different person's:
/// `find` says which is which, `erase` leaves it unless asked.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn erasing_an_address_leaves_what_only_reads_as_it_unless_asked(pool: PgPool) {
    let fx = fixture(pool.clone()).await;
    let (app, m, root) = (&fx.app, &fx.t.member, &fx.root);
    let (ada, other) = ("ada.pi9r@zz-news.acme", "Ada.pi9r@zz-news.acme.cloud");
    let issue = |summary: &str, description: String| {
        let (summary, description) = (summary.to_owned(), description);
        async move {
            let res = app
                .post("/api/v1/projects/PIT/issues")
                .token(m)
                .json(json!({ "summary": summary, "description": description }))
                .send()
                .await;
            res.assert_status(201);
            res.json["key"].as_str().unwrap().to_owned()
        }
    };
    let hers = issue("hers", format!("mail {ada} please")).await;
    let theirs = issue("theirs", format!("mail {other} please")).await;
    let found = app
        .post("/api/v1/admin/pi/find")
        .token(root)
        .json(json!({ "email": ada }))
        .send()
        .await;
    assert_eq!(found.json["count"], 2, "{}", found.text());
    assert_eq!(
        (found.json["exact"].as_i64(), found.json["aliases"].as_i64()),
        (Some(1), Some(1))
    );
    let matches: Vec<&str> = found.json["owners"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["match"].as_str().unwrap())
        .collect();
    assert_eq!(matches, ["exact", "alias"], "exact ones first");
    assert_eq!(found.json["owners"][0]["issue_key"], hers.as_str());
    assert_eq!(found.json["owners"][1]["issue_key"], theirs.as_str());

    let erased = app
        .post("/api/v1/admin/pi/erase")
        .token(root)
        .json(json!({ "email": ada }))
        .send()
        .await;
    assert_eq!(erased.json["erased"], 1, "{}", erased.text());
    assert_eq!(
        (
            erased.json["exact"].as_u64(),
            erased.json["aliases"].as_u64()
        ),
        (Some(1), Some(0))
    );
    assert_eq!(erased.json["aliases_kept"], 1);
    let show = |key: String| async move {
        let res = app
            .get(&format!("/api/v1/issues/{key}"))
            .token(m)
            .send()
            .await;
        res.json["description"].as_str().unwrap().to_owned()
    };
    assert_eq!(show(hers.clone()).await, "mail [removed] please");
    assert_eq!(show(theirs.clone()).await, format!("mail {other} please"));
    // The audit entry has the counts of each, and no address.
    let audit: Value = sqlx::query_scalar("SELECT data FROM audit_log WHERE action = 'pi.erase'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        (
            audit["exact"].as_u64(),
            audit["aliases"].as_u64(),
            audit["aliases_kept"].as_i64()
        ),
        (Some(1), Some(0), Some(1))
    );
    assert!(!audit.to_string().contains("pi9r"), "{audit}");

    // Asked for: the other one goes too.
    let erased = app
        .post("/api/v1/admin/pi/erase")
        .token(root)
        .json(json!({ "email": ada, "include_aliases": true }))
        .send()
        .await;
    assert_eq!(
        (
            erased.json["exact"].as_u64(),
            erased.json["aliases"].as_u64()
        ),
        (Some(0), Some(1))
    );
    assert_eq!(show(theirs).await, "mail [removed] please");
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn saved_and_board_filters_with_an_address_literal_keep_working(pool: PgPool) {
    let fx = fixture(pool.clone()).await;
    let (app, m, admin) = (&fx.app, &fx.t.member, &fx.t.admin);
    // A saved filter whose query names an address that an issue mentions.
    let made = app
        .post("/api/v1/filters")
        .token(m)
        .json(json!({ "name": "Mine", "oql": format!("text ~ \"{}\"", A.renamed) }))
        .send()
        .await;
    made.assert_status(201);
    let id = made.json["id"].as_str().unwrap();
    assert_eq!(made.json["oql"], format!("text ~ \"{}\"", A.renamed));
    assert_eq!(made.json["validation"]["valid"], true);
    let run = app
        .get(&format!("/api/v1/filters/{id}/issues"))
        .token(m)
        .send()
        .await;
    run.assert_status(200);
    assert_eq!(run.json["items"][0]["key"], fx.issue);
    // Round trip: an update that changes the name only keeps the query.
    let patched = app
        .patch(&format!("/api/v1/filters/{id}"))
        .token(m)
        .json(json!({ "name": format!("Mine for {}", A.filter_name) }))
        .send()
        .await;
    patched.assert_status(200);
    assert_eq!(patched.json["oql"], format!("text ~ \"{}\"", A.renamed));
    assert_eq!(patched.json["name"], format!("Mine for {}", A.filter_name));
    // The filter list can be searched by an address in its name.
    let listed = body_of(
        app,
        m,
        &format!("/api/v1/filters?q={}", urlencode(A.filter_name)),
    )
    .await;
    assert!(listed.contains(A.filter_name), "{listed}");
    // A board scoped by an address literal shows the matching card.
    let scoped = app
        .post("/api/v1/projects/PIT/boards")
        .token(admin)
        .json(json!({ "name": "Only that", "kind": "kanban", "filter_oql": format!("text ~ \"{}\"", A.renamed) }))
        .send()
        .await;
    scoped.assert_status(201);
    assert_eq!(
        scoped.json["filter_oql"],
        format!("text ~ \"{}\"", A.renamed)
    );
    let view = body_of(
        app,
        admin,
        &format!(
            "/api/v1/boards/{}/view",
            scoped.json["id"].as_str().unwrap()
        ),
    )
    .await;
    assert!(view.contains(&fx.issue), "{view}");
    assert!(!view.contains(&fx.second), "{view}");
    assert_nowhere(&pool, A.renamed).await;
}

// ---------------------------------------------------------------- validation

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn labels_are_identifiers_not_addresses(pool: PgPool) {
    let fx = fixture(pool).await;
    let (app, m) = (&fx.app, &fx.t.member);
    let res = app
        .post("/api/v1/projects/PIT/issues")
        .token(m)
        .json(json!({ "summary": "x", "labels": ["ok", "ada@example.com"] }))
        .send()
        .await;
    res.assert_status(422);
    work_support::assert_invalid(&res, "labels");
    let patch = app
        .patch(&format!("/api/v1/issues/{}", fx.issue))
        .token(m)
        .json(json!({ "add_labels": ["bob@example.org"] }))
        .send()
        .await;
    patch.assert_status(422);
    work_support::assert_invalid(&patch, "add_labels");
    // Names that merely contain an @ are fine.
    app.patch(&format!("/api/v1/issues/{}", fx.issue))
        .token(m)
        .json(json!({ "add_labels": ["@scope", "v1@2"] }))
        .send()
        .await
        .assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_text_with_too_many_addresses_is_a_422_on_its_field(pool: PgPool) {
    let fx = fixture(pool).await;
    let many = (0..=pi::MAX_VALUES)
        .map(|n| format!("u{n}@many.example"))
        .collect::<Vec<_>>()
        .join(" ");
    let res = fx
        .app
        .post("/api/v1/projects/PIT/issues")
        .token(&fx.t.member)
        .json(json!({ "summary": "pasted", "description": many }))
        .send()
        .await;
    res.assert_status(422);
    work_support::assert_invalid(&res, "description");
}

// ------------------------------------------------------------------ ownership

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn deleting_an_owner_deletes_its_values(pool: PgPool) {
    let fx = fixture(pool.clone()).await;
    let count = |table: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM pi_values WHERE owner_table = $1")
                .bind(table)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let (app, admin, m) = (&fx.app, &fx.t.admin, &fx.t.member);
    // A comment.
    let before = count("comments").await;
    assert!(before > 0);
    app.delete(&format!(
        "/api/v1/issues/{}/comments/{}",
        fx.issue, fx.comment_id
    ))
    .token(m)
    .send()
    .await
    .assert_status(204);
    assert_eq!(count("comments").await, 0);
    // A saved filter, a sprint, a board.
    assert!(
        count("saved_filters").await > 0 && count("sprints").await > 0 && count("boards").await > 0
    );
    app.delete(&format!("/api/v1/filters/{}", fx.filter_id))
        .token(m)
        .send()
        .await
        .assert_status(204);
    assert_eq!(count("saved_filters").await, 0);
    app.delete(&format!("/api/v1/sprints/{}", fx.sprint_id))
        .token(admin)
        .send()
        .await
        .assert_status(204);
    assert_eq!(count("sprints").await, 0);
    app.delete(&format!("/api/v1/boards/{}", fx.scoped_board_id))
        .token(admin)
        .send()
        .await
        .assert_status(204);
    assert_eq!(count("boards").await, 0);
    // An issue takes its history (and remaining comments) with it.
    assert!(count("issue_history").await > 0 && count("issues").await > 0);
    app.delete(&format!("/api/v1/issues/{}", fx.issue))
        .token(m)
        .send()
        .await
        .assert_status(204);
    let left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pi_values WHERE owner_table IN ('issue_history', 'comments')
            AND owner_id IN (SELECT id::text FROM comments UNION SELECT id::text FROM issue_history)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
    let history_left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pi_values v WHERE v.owner_table = 'issue_history'
            AND NOT EXISTS (SELECT 1 FROM issue_history h WHERE h.id::text = v.owner_id)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(history_left, 0, "no value outlives its history row");
    let issues_left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pi_values v WHERE v.owner_table = 'issues'
            AND NOT EXISTS (SELECT 1 FROM issues i WHERE i.id::text = v.owner_id)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(issues_left, 0);
    // A token, a whole project (a cascade through issues and comments) and a space.
    sqlx::query("DELETE FROM api_tokens")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(count("api_tokens").await, 0);
    sqlx::query("DELETE FROM projects")
        .execute(&pool)
        .await
        .unwrap();
    let everything: i64 = sqlx::query_scalar("SELECT count(*) FROM pi_values")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(everything, 0, "nothing outlives its owners");
}

/// A deletion finds the values of its rows by an index, however many values
/// other rows have.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn deleting_an_owner_reads_only_its_values(pool: PgPool) {
    let app = TestApp::new(pool);
    let t = team(&app, "FEW").await;
    let new = json!({ "summary": "s", "description": "a@zz-pi-test.example" });
    let issue = create_issue(&app, &t.member, "FEW", new).await;
    sqlx::query(
        "INSERT INTO pi_values (id, kind, owner_table, owner_id, owner_column, value_ct, value_bidx)
         SELECT gen_random_uuid(), 'email', t, gen_random_uuid()::text, 'body', '', ''
           FROM generate_series(1, 10000), unnest('{issues,comments}'::text[]) t",
    )
    .execute(app.db())
    .await
    .unwrap();
    sqlx::query("ANALYZE").execute(app.db()).await.unwrap();
    let mut tx = app.db().begin().await.unwrap();
    let start = rows_read(&mut tx, &["pi_values"]).await;
    let gone = sqlx::query("DELETE FROM issues WHERE id = $1::uuid")
        .bind(issue["id"].as_str().unwrap())
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(gone.rows_affected(), 1);
    let read = rows_read(&mut tx, &["pi_values"]).await - start;
    assert!(read < 100, "{read}");
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM pi_values")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(left, 20_000);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn editing_through_the_api_reuses_values_and_concurrent_edits_leave_no_orphans(pool: PgPool) {
    let fx = fixture(pool.clone()).await;
    let (app, m) = (&fx.app, &fx.t.member);
    let issue_rows = || async {
        sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM pi_values WHERE owner_table = 'issues' AND owner_id = $1
               AND owner_column = 'description' ORDER BY id",
        )
        .bind(&fx.issue_id)
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let before = issue_rows().await;
    assert_eq!(before.len(), 1);
    // Editing the words around an address keeps the row.
    app.patch(&format!("/api/v1/issues/{}", fx.issue))
        .token(m)
        .json(json!({ "description": format!("Now please write to {} soon.", A.description) }))
        .send()
        .await
        .assert_status(200);
    assert_eq!(issue_rows().await, before);
    // Sending the same text again changes nothing, not even `updated_at`.
    let at = updated_at(app, m, &fx.issue).await;
    app.patch(&format!("/api/v1/issues/{}", fx.issue))
        .token(m)
        .json(json!({ "description": format!("Now please write to {} soon.", A.description), "summary": format!("Mail {} instead", A.renamed) }))
        .send()
        .await
        .assert_status(200);
    assert_eq!(updated_at(app, m, &fx.issue).await, at);
    // Twenty simultaneous edits, each with its own address.
    let edits = (0..20).map(|n| {
        let path = format!("/api/v1/issues/{}", fx.issue);
        async move {
            app.patch(&path)
                .token(m)
                .json(json!({ "description": format!("racer {n} wrote u{n}@race.example") }))
                .send()
                .await
                .status
                .as_u16()
        }
    });
    let statuses = futures_util::future::join_all(edits).await;
    assert!(statuses.iter().all(|s| *s == 200), "{statuses:?}");
    let shown = app
        .get(&format!("/api/v1/issues/{}", fx.issue))
        .token(m)
        .send()
        .await;
    let description = shown.json["description"].as_str().unwrap();
    assert!(description.starts_with("racer "), "{description}");
    assert!(
        description.contains("@race.example"),
        "the winner's address shows: {description}"
    );
    assert_eq!(
        issue_rows().await.len(),
        1,
        "one address in the last text, one row"
    );
    let history: Vec<Value> = sqlx::query_scalar(
        "SELECT new_value FROM issue_history WHERE issue_id = $1::uuid AND field = 'description'",
    )
    .bind(&fx.issue_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(history.len() >= 20);
    let orphans: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pi_values v WHERE v.owner_table = 'issue_history'
            AND NOT EXISTS (SELECT 1 FROM issue_history h WHERE h.id::text = v.owner_id)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(orphans, 0);
}

// ---------------------------------------------------------------- forgery API

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_reference_sent_by_a_client_never_shows_another_rows_address(pool: PgPool) {
    let fx = fixture(pool.clone()).await;
    let (app, m, admin) = (&fx.app, &fx.t.member, &fx.t.admin);
    // The stored text of the first issue's description (a reference).
    let stored: String = sqlx::query_scalar("SELECT description FROM issues WHERE id = $1::uuid")
        .bind(&fx.issue_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(stored.contains('\u{E000}'));
    let forged = app
        .post("/api/v1/projects/PIT/issues")
        .token(m)
        .json(json!({ "summary": "forged", "description": stored }))
        .send()
        .await;
    forged.assert_status(201);
    assert_eq!(forged.json["description"], stored, "kept as the text it is");
    assert!(!forged.text().contains(A.description));
    // Copying the stored text into another row with SQL shows the placeholder.
    let key = forged.json["key"].as_str().unwrap();
    sqlx::query("UPDATE issues SET description = $2 WHERE id = $1::uuid")
        .bind(forged.json["id"].as_str().unwrap())
        .bind(&stored)
        .execute(&pool)
        .await
        .unwrap();
    let shown = app
        .get(&format!("/api/v1/issues/{key}"))
        .token(admin)
        .send()
        .await;
    assert_eq!(
        shown.json["description"], "Please reply to [removed].",
        "the copied reference shows the placeholder"
    );
    // Another column of the same row too.
    sqlx::query("UPDATE issues SET summary = $2 WHERE id = $1::uuid")
        .bind(&fx.issue_id)
        .bind(&stored)
        .execute(&pool)
        .await
        .unwrap();
    let shown = app
        .get(&format!("/api/v1/issues/{}", fx.issue))
        .token(admin)
        .send()
        .await;
    assert_eq!(shown.json["summary"], "Please reply to [removed].");
    assert!(!shown.text().contains(A.summary));
}

// -------------------------------------------------------------------- erasure

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn only_an_administrator_can_find_or_erase_an_address(pool: PgPool) {
    let fx = fixture(pool).await;
    let app = &fx.app;
    for path in ["/api/v1/admin/pi/find", "/api/v1/admin/pi/erase"] {
        let body = json!({ "email": A.description });
        let anon = app.post(path).json(body.clone()).send().await;
        assert_eq!(anon.status.as_u16(), 401, "{path} anonymous");
        for (who, user) in [
            ("outsider", &fx.t.outsider),
            ("viewer", &fx.t.viewer),
            ("member", &fx.t.member),
            ("project admin", &fx.t.admin),
        ] {
            let res = app.post(path).token(user).json(body.clone()).send().await;
            assert_eq!(res.status.as_u16(), 403, "{path} {who}");
        }
        for text in [
            "see ada@example.com",
            "ada@example.com and bob@example.org",
            "ada@example",
        ] {
            app.post(path)
                .token(&fx.root)
                .json(json!({ "email": text }))
                .send()
                .await
                .assert_status(422);
        }
        app.post(path)
            .token(&fx.root)
            .json(json!({ "email": "not an address" }))
            .send()
            .await
            .assert_status(422);
        app.post(path)
            .token(&fx.root)
            .json(json!({ "email": A.description, "x": 1 }))
            .send()
            .await
            .assert_status(422);
        app.post(path)
            .token(&fx.root)
            .json(json!({}))
            .send()
            .await
            .assert_status(422);
    }
    // Nothing was erased by the refused calls.
    let shown = app
        .get(&format!("/api/v1/issues/{}", fx.issue))
        .token(&fx.t.member)
        .send()
        .await;
    assert!(shown.text().contains(A.description));
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn find_reports_where_an_address_is_written_and_erase_removes_it_everywhere(pool: PgPool) {
    let fx = fixture(pool.clone()).await;
    let (app, root, m) = (&fx.app, &fx.root, &fx.t.member);
    // Ada is mentioned in an issue summary (first spelling, also in history),
    // in a comment, and in a description: write all three.
    let shared = "Shared.pi7q@zz-pi-test.example";
    app.patch(&format!("/api/v1/issues/{}", fx.issue))
        .token(m)
        .json(json!({ "description": format!("cc {shared}") }))
        .send()
        .await
        .assert_status(200);
    app.post(&format!("/api/v1/issues/{}/comments", fx.issue))
        .token(m)
        .json(json!({ "body": format!("also {}", shared.to_uppercase()) }))
        .send()
        .await
        .assert_status(201);
    let found = app
        .post("/api/v1/admin/pi/find")
        .token(root)
        .json(json!({ "email": shared.to_lowercase() }))
        .send()
        .await;
    found.assert_status(200);
    assert_eq!(found.json["kind"], "email");
    let owners = found.json["owners"].as_array().unwrap();
    assert!(owners.len() >= 3, "{found:?}");
    let tables: Vec<&str> = owners
        .iter()
        .map(|o| o["owner_table"].as_str().unwrap())
        .collect();
    for t in ["issues", "comments", "issue_history"] {
        assert!(tables.contains(&t), "{t} in {tables:?}");
    }
    assert!(
        owners
            .iter()
            .all(|o| o["project_key"] == "PIT" && o["issue_key"] == fx.issue.as_str()),
        "{owners:?}"
    );
    assert!(
        !found.text().contains("pi7q"),
        "the value is not echoed: {}",
        found.text()
    );
    let count = found.json["count"].as_u64().unwrap();

    // Erase: the count, the placeholder on every surface, an audit entry
    // without the value, and nothing of the other addresses touched.
    let erased = app
        .post("/api/v1/admin/pi/erase")
        .token(root)
        .json(json!({ "email": format!("  {}  ", shared.to_lowercase()) }))
        .send()
        .await;
    erased.assert_status(200);
    assert_eq!(erased.json["erased"].as_u64().unwrap(), count);
    for path in [
        format!("/api/v1/issues/{}", fx.issue),
        format!("/api/v1/issues/{}/comments", fx.issue),
        format!("/api/v1/issues/{}/activity", fx.issue),
        "/api/v1/projects/PIT/issues?include=description".to_owned(),
    ] {
        let text = body_of(app, m, &path).await;
        assert!(
            !text.to_lowercase().contains("shared.pi7q"),
            "{path}: {text}"
        );
        assert!(text.contains(pi::REMOVED), "{path}: {text}");
    }
    let still = body_of(app, m, &format!("/api/v1/issues/{}", fx.issue)).await;
    assert!(still.contains(A.renamed), "other addresses stay: {still}");
    let audit: Value = sqlx::query_scalar("SELECT data FROM audit_log WHERE action = 'pi.erase'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(audit["kind"], "email");
    assert_eq!(audit["erased"].as_u64().unwrap(), count);
    assert!(
        !audit.to_string().to_lowercase().contains("shared"),
        "{audit}"
    );
    let row: (String, String, Option<String>) = sqlx::query_as(
        "SELECT action, target_type, target_id FROM audit_log WHERE action = 'pi.erase'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row.1, "pi");
    assert!(!row.2.unwrap_or_default().contains("shared"));
    // Idempotent; and nothing is found afterwards.
    let again = app
        .post("/api/v1/admin/pi/erase")
        .token(root)
        .json(json!({ "email": shared }))
        .send()
        .await;
    again.assert_status(200);
    assert_eq!(again.json["erased"], 0);
    let found = app
        .post("/api/v1/admin/pi/find")
        .token(root)
        .json(json!({ "email": shared }))
        .send()
        .await;
    assert_eq!(found.json["count"], 0);
    assert_nowhere(&pool, shared).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_erased_address_reads_removed_on_every_surface(pool: PgPool) {
    let fx = fixture(pool).await;
    let (app, root, m, admin) = (&fx.app, &fx.root, &fx.t.member, &fx.t.admin);
    for a in A.all() {
        if a == A.job {
            continue;
        }
        app.post("/api/v1/admin/pi/erase")
            .token(root)
            .json(json!({ "email": a }))
            .send()
            .await
            .assert_status(200);
    }
    let cookie = app.session(m).await;
    let mut surfaces: Vec<(String, String)> = Vec::new();
    for (as_admin, path) in [
        (false, format!("/api/v1/issues/{}", fx.issue)),
        (
            false,
            "/api/v1/projects/PIT/issues?include=description".to_owned(),
        ),
        (false, format!("/api/v1/issues/{}/comments", fx.issue)),
        (false, format!("/api/v1/issues/{}/activity", fx.issue)),
        (false, format!("/api/v1/issues/{}/links", fx.issue)),
        (true, "/api/v1/projects/PIT".to_owned()),
        (true, "/api/v1/projects".to_owned()),
        (true, format!("/api/v1/sprints/{}", fx.sprint_id)),
        (true, format!("/api/v1/boards/{}", fx.scoped_board_id)),
        (true, format!("/api/v1/boards/{}/view", fx.kanban_id)),
        (true, format!("/api/v1/boards/{}/backlog", fx.board_id)),
        (true, "/api/v1/notifications".to_owned()),
        (false, format!("/api/v1/filters/{}", fx.filter_id)),
        (false, format!("/api/v1/pages/{}", fx.page_id)),
        (false, format!("/api/v1/pages/{}/versions", fx.page_id)),
        (false, format!("/api/v1/pages/{}/versions/1", fx.page_id)),
        (false, "/api/v1/projects/PIT/pages".to_owned()),
        (
            false,
            "/api/v1/search/issues?oql=project%20%3D%20PIT".to_owned(),
        ),
        (false, "/api/v1/search?q=Agent".to_owned()),
    ] {
        let user = if as_admin { admin } else { m };
        surfaces.push((path.clone(), body_of(app, user, &path).await));
    }
    let tokens = app.get("/api/v1/me/tokens").session(&cookie).send().await;
    tokens.assert_status(200);
    surfaces.push(("tokens".to_owned(), tokens.text()));
    let bytes = portability_support::export(app, admin, "/api/v1/projects/PIT/export").await;
    for (name, data) in portability_support::unpack(&bytes) {
        surfaces.push((name, String::from_utf8_lossy(&data).into_owned()));
    }
    let agent = app.mcp_key(m, &["issues.read", "issues.search"]).await;
    let got = mcp_support::call(app, &agent, "get_issue", json!({ "issue": fx.issue })).await;
    surfaces.push(("mcp get_issue".to_owned(), got.ok().to_string()));
    for (name, text) in &surfaces {
        assert!(
            !text.contains("pi7q"),
            "{name} still shows an erased address: {text}"
        );
    }
    assert!(surfaces[0].1.contains(pi::REMOVED));
}

// --------------------------------------------------------------- round trips

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn export_import_export_is_byte_identical_and_the_import_tokenises(pool: PgPool) {
    use portability_support::{
        apply_import, assert_same, comparable, drop_instance, export, fresh_instance, upload,
    };
    let fx = fixture(pool.clone()).await;
    let first = export(&fx.app, &fx.root, "/api/v1/projects/PIT/export").await;
    let (b, db_b) = fresh_instance(&pool).await;
    let importer = b.admin("importer").await;
    let plan = upload(&b, &importer, "/api/v1/projects/import", first.clone()).await;
    plan.assert_status(201);
    apply_import(&b, &importer, plan.json["id"].as_str().unwrap(), json!({})).await;
    // The imported instance keeps no address in plaintext either, and its
    // texts read as they were written.
    for a in [
        A.project,
        A.summary,
        A.renamed,
        A.description,
        A.comment,
        A.edited_comment,
        A.goal,
        A.board_oql,
        A.mcp,
        A.mentioned,
    ] {
        assert_nowhere(b.db(), a).await;
    }
    let second = export(&b, &importer, "/api/v1/projects/PIT/export").await;
    assert_same(&comparable(&first), &comparable(&second));
    let shown = b
        .get(&format!("/api/v1/issues/{}", fx.issue))
        .token(&importer)
        .send()
        .await;
    shown.assert_status(200);
    assert!(shown.text().contains(A.renamed));
    let activity = body_of(
        &b,
        &importer,
        &format!("/api/v1/issues/{}/activity", fx.issue),
    )
    .await;
    assert!(
        activity.contains(A.summary),
        "history came across: {activity}"
    );
    drop_instance(&pool, b, &db_b).await;
}

async fn updated_at(app: &TestApp, user: &TestUser, key: &str) -> Value {
    let res = app
        .get(&format!("/api/v1/issues/{key}"))
        .token(user)
        .send()
        .await;
    res.json["updated_at"].clone()
}

fn urlencode(s: &str) -> String {
    form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// Realtime events carry ids and field names, never the text: nothing an
/// address could leak through (SSE, other pods).
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn realtime_events_never_carry_the_text(pool: PgPool) {
    let app = TestApp::new(pool);
    app.listen_for_events().await;
    let mut rx = app.state.events.subscribe();
    let t = team(&app, "EVT").await;
    let address = "Event.pi7q@zz-pi-test.example";
    let issue = create_issue(
        &app,
        &t.member,
        "EVT",
        json!({ "summary": format!("Mail {address}"), "description": format!("cc {address}") }),
    )
    .await;
    let key = issue["key"].as_str().unwrap();
    app.patch(&format!("/api/v1/issues/{key}"))
        .token(&t.member)
        .json(json!({ "summary": format!("Again {address}"), "labels": ["x"] }))
        .send()
        .await
        .assert_status(200);
    app.post(&format!("/api/v1/issues/{key}/comments"))
        .token(&t.member)
        .json(json!({ "body": format!("write to {address}") }))
        .send()
        .await
        .assert_status(201);
    portability_support::run_jobs(&app).await;
    let marker =
        oxidocket::coord::events::Event::new("user:marker", "test.marker", json!({ "n": 1 }));
    app.state.events.publish(app.db(), &marker).await.unwrap();
    let mut seen = Vec::new();
    loop {
        let event = tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv())
            .await
            .expect("events arrive")
            .expect("channel");
        if event.kind == marker.kind {
            break;
        }
        seen.push(event);
    }
    assert!(seen.len() >= 3, "{} events", seen.len());
    for event in &seen {
        let text = format!("{} {} {}", event.topic, event.kind, event.data);
        assert!(!text.to_lowercase().contains("pi7q"), "{text}");
        assert!(!text.contains('\u{E000}'), "{text}");
    }
}

/// Addresses that sit in odd company are still found: behind long runs of
/// punctuation, in scripts with combining marks, decomposed accents, and glued
/// to the next sentence (then also found, erased and searched as the address).
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn addresses_in_odd_company_are_never_stored_in_plaintext(pool: PgPool) {
    let fx = fixture(pool.clone()).await;
    let (app, m, root) = (&fx.app, &fx.t.member, &fx.root);
    let cores = [
        "leader.addr@zz-miss.example",
        "dash.addr@zz-miss.example",
        "trail.addr@zz-miss.example",
        "ติดต่อ@ตัวอย่าง.ไทย",
        "सम्पर्क@उदाहरण.भारत",
        "jose\u{301}.nfd@zz-miss.example",
    ];
    let text = format!(
        "Contact{}{} {}{} {}{} {} {} {}",
        ".".repeat(70),
        cores[0],
        "-".repeat(70),
        cores[1],
        cores[2],
        ".".repeat(300),
        cores[3],
        cores[4],
        cores[5]
    );
    app.post("/api/v1/projects/PIT/issues")
        .token(m)
        .json(json!({ "summary": "odd company", "description": text }))
        .send()
        .await
        .assert_status(201);
    for core in cores {
        assert_nowhere(&pool, core).await;
        let local = core.split('@').next().unwrap();
        let hits = pi_support::plaintext_hits(&pool, local).await;
        assert!(hits.is_empty(), "{local}: {hits:?}");
    }
    // Glued to the next word: stored whole, found as the address.
    let glued = "Mail glued.person@zz-miss.example.Thanks for the help";
    let issue = app
        .post("/api/v1/projects/PIT/issues")
        .token(m)
        .json(json!({ "summary": "glued", "description": glued }))
        .send()
        .await;
    issue.assert_status(201);
    assert_eq!(issue.json["description"], glued);
    assert_nowhere(&pool, "glued.person@zz-miss.example").await;
    let search = app
        .get(&format!(
            "/api/v1/search/issues?oql={}",
            urlencode("text ~ \"glued.person@zz-miss.example\"")
        ))
        .token(m)
        .send()
        .await;
    assert_eq!(search.json["items"][0]["key"], issue.json["key"]);
    let found = app
        .post("/api/v1/admin/pi/find")
        .token(root)
        .json(json!({ "email": "Glued.Person@zz-miss.example" }))
        .send()
        .await;
    assert_eq!(found.json["count"], 1, "{}", found.text());
    assert_eq!(found.json["owners"][0]["match"], "alias");
    // Left alone unless asked for: it may be another person's.
    let kept = app
        .post("/api/v1/admin/pi/erase")
        .token(root)
        .json(json!({ "email": "glued.person@zz-miss.example" }))
        .send()
        .await;
    assert_eq!(kept.json["erased"], 0, "{}", kept.text());
    assert_eq!(kept.json["aliases_kept"], 1);
    let erased = app
        .post("/api/v1/admin/pi/erase")
        .token(root)
        .json(json!({ "email": "glued.person@zz-miss.example", "include_aliases": true }))
        .send()
        .await;
    assert_eq!(erased.json["erased"], 1);
    assert_eq!(erased.json["aliases"], 1);
    let shown = app
        .get(&format!(
            "/api/v1/issues/{}",
            issue.json["key"].as_str().unwrap()
        ))
        .token(m)
        .send()
        .await;
    assert_eq!(shown.json["description"], "Mail [removed] for the help");
}

/// Forms an address is written in that are not the plain one: glued to a word
/// in the same script or in another, behind a symbol or emoji, with invisible
/// characters inside. Each is stored sealed, found, searched and erased by the
/// address it really holds.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn glued_and_disguised_forms_are_found_searched_and_erased_by_their_address(pool: PgPool) {
    let fx = fixture(pool.clone()).await;
    let (app, m, root) = (&fx.app, &fx.t.member, &fx.root);
    // (what was written, the address it holds, whether it is that address or
    // only reads as it)
    let cases = [
        (
            "Mail lower.pi8r@zz-miss.example.thanks soon",
            "lower.pi8r@zz-miss.example",
            "alias",
        ),
        (
            "Mail upper.pi8r@zz-miss.example.THANKS soon",
            "upper.pi8r@zz-miss.example",
            "alias",
        ),
        (
            "連絡先はjp.pi8r@zz-miss.exampleです。",
            "jp.pi8r@zz-miss.example",
            "alias",
        ),
        (
            "请联系cn.pi8r@zz-miss.example谢谢",
            "cn.pi8r@zz-miss.example",
            "alias",
        ),
        (
            "请ch.pi8r@zz-miss.example",
            "ch.pi8r@zz-miss.example",
            "alias",
        ),
        (
            "\u{1f4e7}emoji.pi8r@zz-miss.example",
            "emoji.pi8r@zz-miss.example",
            "exact",
        ),
        (
            "1\u{fe0f}\u{20e3}key.pi8r@zz-miss.example",
            "key.pi8r@zz-miss.example",
            "exact",
        ),
        (
            "Mail zw.pi8r\u{200b}@zz-miss.example",
            "zw.pi8r@zz-miss.example",
            "exact",
        ),
        (
            "Mail shy.pi8r@zz-miss.exam\u{ad}ple",
            "shy.pi8r@zz-miss.example",
            "exact",
        ),
        (
            "Mail ad\u{200d}a.pi8r@zz-miss.example",
            "ada.pi8r@zz-miss.example",
            "exact",
        ),
    ];
    for (n, (text, address, kind)) in cases.into_iter().enumerate() {
        let issue = app
            .post("/api/v1/projects/PIT/issues")
            .token(m)
            .json(json!({ "summary": format!("disguised {n}"), "description": text }))
            .send()
            .await;
        issue.assert_status(201);
        assert_eq!(issue.json["description"], text, "{text:?}");
        let key = issue.json["key"].as_str().unwrap();
        let local = address.split('@').next().unwrap();
        let hits = pi_support::plaintext_hits(&pool, local).await;
        assert!(hits.is_empty(), "{text:?}: {hits:?}");
        // Searched by the address.
        let search = app
            .get(&format!(
                "/api/v1/search/issues?oql={}",
                urlencode(&format!("text ~ \"{address}\""))
            ))
            .token(m)
            .send()
            .await;
        assert_eq!(search.json["items"][0]["key"], key, "{text:?}: search");
        // Found, then erased, by the address.
        let found = app
            .post("/api/v1/admin/pi/find")
            .token(root)
            .json(json!({ "email": address }))
            .send()
            .await;
        assert_eq!(found.json["count"], 1, "{text:?}: {}", found.text());
        assert_eq!(found.json["owners"][0]["match"], kind, "{text:?}");
        // An alias is left alone unless asked for.
        let erased = app
            .post("/api/v1/admin/pi/erase")
            .token(root)
            .json(json!({ "email": address }))
            .send()
            .await;
        if kind == "alias" {
            assert_eq!(erased.json["erased"], 0, "{text:?}: {}", erased.text());
            assert_eq!(erased.json["aliases_kept"], 1, "{text:?}");
        } else {
            assert_eq!(erased.json["erased"], 1, "{text:?}: {}", erased.text());
        }
        let erased = app
            .post("/api/v1/admin/pi/erase")
            .token(root)
            .json(json!({ "email": address, "include_aliases": true }))
            .send()
            .await;
        assert_eq!(
            erased.json["erased"],
            u64::from(kind == "alias"),
            "{text:?}: {}",
            erased.text()
        );
        let shown = app
            .get(&format!("/api/v1/issues/{key}"))
            .token(m)
            .send()
            .await;
        let description = shown.json["description"].as_str().unwrap();
        assert!(description.contains("[removed]"), "{text:?}: {description}");
        assert!(!description.contains(local), "{text:?}: {description}");
    }
}

/// An edit racing a delete of the same thing takes its locks in the same order
/// as the delete: the owner row first, then its values. Whatever order they
/// land in, both answer (never a deadlock, a 500).
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_edit_racing_a_delete_never_deadlocks(pool: PgPool) {
    let fx = fixture(pool.clone()).await;
    let (app, m, admin) = (&fx.app, &fx.t.member, &fx.t.admin);
    let ok = |s: u16| matches!(s, 200 | 204 | 404);
    for round in 0..15 {
        // A comment edited while it is deleted.
        let c = app
            .post(&format!("/api/v1/issues/{}/comments", fx.issue))
            .token(m)
            .json(json!({ "body": format!("round {round} to c{round}@race.example") }))
            .send()
            .await;
        c.assert_status(201);
        let path = format!(
            "/api/v1/issues/{}/comments/{}",
            fx.issue,
            c.json["id"].as_str().unwrap()
        );
        let (edit, delete) = futures_util::future::join(
            app.patch(&path)
                .token(m)
                .json(json!({ "body": format!("edited to e{round}@race.example") }))
                .send(),
            app.delete(&path).token(m).send(),
        )
        .await;
        assert!(ok(edit.status.as_u16()), "comment edit: {}", edit.text());
        assert!(
            ok(delete.status.as_u16()),
            "comment delete: {}",
            delete.text()
        );

        // A comment edited while its issue is deleted.
        let issue = create_issue(
            app,
            m,
            "PIT",
            json!({ "summary": format!("doomed {round}"), "description": format!("d{round}@race.example") }),
        )
        .await;
        let key = issue["key"].as_str().unwrap();
        let c = app
            .post(&format!("/api/v1/issues/{key}/comments"))
            .token(m)
            .json(json!({ "body": format!("old b{round}@race.example") }))
            .send()
            .await;
        c.assert_status(201);
        let comment = format!(
            "/api/v1/issues/{key}/comments/{}",
            c.json["id"].as_str().unwrap()
        );
        let (edit, delete) = futures_util::future::join(
            app.patch(&comment)
                .token(m)
                .json(json!({ "body": format!("new n{round}@race.example") }))
                .send(),
            app.delete(&format!("/api/v1/issues/{key}")).token(m).send(),
        )
        .await;
        assert!(
            ok(edit.status.as_u16()),
            "edit vs issue delete: {}",
            edit.text()
        );
        assert!(
            ok(delete.status.as_u16()),
            "issue delete: {}",
            delete.text()
        );

        // A saved filter edited while it is deleted.
        let f = app
            .post("/api/v1/filters")
            .token(m)
            .json(json!({ "name": format!("race {round} f{round}@race.example"), "oql": "priority = high" }))
            .send()
            .await;
        f.assert_status(201);
        let path = format!("/api/v1/filters/{}", f.json["id"].as_str().unwrap());
        let (edit, delete) = futures_util::future::join(
            app.patch(&path)
                .token(m)
                .json(json!({ "description": format!("by g{round}@race.example") }))
                .send(),
            app.delete(&path).token(m).send(),
        )
        .await;
        assert!(ok(edit.status.as_u16()), "filter edit: {}", edit.text());
        assert!(
            ok(delete.status.as_u16()),
            "filter delete: {}",
            delete.text()
        );

        // A project description edited while a board of it is deleted is not
        // a conflict, but two description edits at once must both answer.
        let (a, b) = futures_util::future::join(
            app.patch("/api/v1/projects/PIT")
                .token(admin)
                .json(json!({ "description": format!("a{round}@race.example") }))
                .send(),
            app.patch("/api/v1/projects/PIT")
                .token(admin)
                .json(json!({ "description": format!("b{round}@race.example") }))
                .send(),
        )
        .await;
        assert!(
            ok(a.status.as_u16()) && ok(b.status.as_u16()),
            "{} {}",
            a.text(),
            b.text()
        );
    }
    let orphans: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pi_values v WHERE v.owner_table = 'comments'
            AND NOT EXISTS (SELECT 1 FROM comments c WHERE c.id::text = v.owner_id)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(orphans, 0, "no value outlives its comment");
}

/// Plays a delete's first two steps around `edit` (a request that changes an
/// address written in the row `table`.`id`): hold the owner row, wait until
/// the edit is blocked behind it, then delete the owner's values and commit.
///
/// An edit that takes the owner row first waits holding nothing, so the
/// delete goes through and the edit then succeeds. An edit that touches the
/// owner's values before the owner row (the opposite order) holds them while
/// it waits, the delete waits for them in turn, and Postgres aborts one of
/// the two: this fails. Deterministic, unlike two requests started together.
async fn an_edit_takes_the_owner_row_before_its_values(
    pool: &PgPool,
    table: &str,
    id: &str,
    edit: impl std::future::Future<Output = common::TestResponse>,
) {
    let mut delete = pool.acquire().await.unwrap();
    sqlx::query("BEGIN").execute(&mut *delete).await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT 1 FROM {table} WHERE id::text = $1 FOR UPDATE"
    )))
    .bind(id)
    .fetch_one(&mut *delete)
    .await
    .unwrap();
    let delete_the_values = async {
        // The edit is blocked once a backend waits for a lock.
        let mut waited = 0;
        while sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM pg_stat_activity
              WHERE wait_event_type = 'Lock' AND datname = current_database()",
        )
        .fetch_one(pool)
        .await
        .unwrap()
            == 0
        {
            waited += 1;
            assert!(waited < 500, "the edit never waited for the owner row");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let values = sqlx::query("DELETE FROM pi_values WHERE owner_table = $1 AND owner_id = $2")
            .bind(table)
            .bind(id)
            .execute(&mut *delete)
            .await;
        let commit = sqlx::query("COMMIT").execute(&mut *delete).await;
        (values, commit)
    };
    let (edit, (values, commit)) = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        futures_util::future::join(edit, delete_the_values),
    )
    .await
    .expect("the edit and the delete deadlocked");
    assert!(
        values.is_ok() && commit.is_ok(),
        "the delete failed: {values:?} {commit:?}"
    );
    edit.assert_status(200);
}

/// Edits of one text take turns (an advisory lock per owner column), so none
/// leaves values nothing points at. Deterministic: another connection holds
/// the lock; the edit must wait for it, and finish once it is released.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn an_edit_waits_for_the_lock_of_its_text(pool: PgPool) {
    let fx = fixture(pool.clone()).await;
    let (app, m) = (&fx.app, &fx.t.member);
    let c = app
        .post(&format!("/api/v1/issues/{}/comments", fx.issue))
        .token(m)
        .json(json!({ "body": "old c1@lock.example" }))
        .send()
        .await;
    c.assert_status(201);
    let id = c.json["id"].as_str().unwrap();
    let mut holder = pool.acquire().await.unwrap();
    sqlx::query("BEGIN").execute(&mut *holder).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("pi:comments:{id}:body"))
        .execute(&mut *holder)
        .await
        .unwrap();
    let edit = app
        .patch(&format!("/api/v1/issues/{}/comments/{id}", fx.issue))
        .token(m)
        .json(json!({ "body": "new c2@lock.example" }))
        .send();
    let release = async {
        let mut waited = 0;
        while sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND NOT granted",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
            == 0
        {
            waited += 1;
            assert!(
                waited < 500,
                "the edit never waited for the lock of its text"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        sqlx::query("COMMIT").execute(&mut *holder).await.unwrap();
    };
    let (edit, ()) = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        futures_util::future::join(edit, release),
    )
    .await
    .expect("the edit never finished");
    edit.assert_status(200);
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_comment_edit_takes_its_row_before_its_values(pool: PgPool) {
    let fx = fixture(pool.clone()).await;
    let (app, m) = (&fx.app, &fx.t.member);
    let c = app
        .post(&format!("/api/v1/issues/{}/comments", fx.issue))
        .token(m)
        .json(json!({ "body": "old c1@lock.example" }))
        .send()
        .await;
    c.assert_status(201);
    let id = c.json["id"].as_str().unwrap();
    let edit = app
        .patch(&format!("/api/v1/issues/{}/comments/{id}", fx.issue))
        .token(m)
        .json(json!({ "body": "new c2@lock.example" }))
        .send();
    an_edit_takes_the_owner_row_before_its_values(&pool, "comments", id, edit).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_filter_edit_takes_its_row_before_its_values(pool: PgPool) {
    let fx = fixture(pool.clone()).await;
    let (app, m) = (&fx.app, &fx.t.member);
    let f = app
        .post("/api/v1/filters")
        .token(m)
        .json(json!({ "name": "lock", "description": "old f1@lock.example", "oql": "priority = high" }))
        .send()
        .await;
    f.assert_status(201);
    let id = f.json["id"].as_str().unwrap();
    let edit = app
        .patch(&format!("/api/v1/filters/{id}"))
        .token(m)
        .json(json!({ "description": "new f2@lock.example" }))
        .send();
    an_edit_takes_the_owner_row_before_its_values(&pool, "saved_filters", id, edit).await;
}

#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_project_edit_takes_its_row_before_its_values(pool: PgPool) {
    let fx = fixture(pool.clone()).await;
    let (app, admin) = (&fx.app, &fx.t.admin);
    app.patch("/api/v1/projects/PIT")
        .token(admin)
        .json(json!({ "description": "old p1@lock.example" }))
        .send()
        .await
        .assert_status(200);
    let id: Uuid = sqlx::query_scalar("SELECT id FROM projects WHERE key = 'PIT'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let edit = app
        .patch("/api/v1/projects/PIT")
        .token(admin)
        .json(json!({ "description": "new p2@lock.example" }))
        .send();
    an_edit_takes_the_owner_row_before_its_values(&pool, "projects", &id.to_string(), edit).await;
}

/// Names stay unique per owner, in any case, even when they hold an address
/// (the stored name holds references, which differ every time).
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn a_filter_name_with_an_address_is_unique_per_owner_like_any_other(pool: PgPool) {
    let fx = fixture(pool).await;
    let (app, m, a) = (&fx.app, &fx.t.member, &fx.t.admin);
    let make = |who: &TestUser, name: &str| {
        app.post("/api/v1/filters")
            .token(who)
            .json(json!({ "name": name, "oql": "priority = high" }))
            .send()
    };
    make(m, "Dup name dup.person@zz-miss.example")
        .await
        .assert_status(201);
    let again = make(m, "Dup name dup.person@zz-miss.example").await;
    again.assert_status(422);
    work_support::assert_invalid(&again, "name");
    make(m, "DUP NAME DUP.PERSON@ZZ-MISS.EXAMPLE")
        .await
        .assert_status(422);
    // Another address is another name; another owner may reuse the name.
    make(m, "Dup name other.person@zz-miss.example")
        .await
        .assert_status(201);
    make(a, "Dup name dup.person@zz-miss.example")
        .await
        .assert_status(201);
    // Renaming into a taken name is refused too.
    let other = make(m, "Third").await;
    other.assert_status(201);
    let renamed = app
        .patch(&format!(
            "/api/v1/filters/{}",
            other.json["id"].as_str().unwrap()
        ))
        .token(m)
        .json(json!({ "name": "dup name dup.person@zz-miss.example" }))
        .send()
        .await;
    renamed.assert_status(422);
}

/// A page cursor is a sort key: it never holds a reference (which would show
/// the ids of stored values) or an address.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn page_cursors_never_hold_references_or_addresses(pool: PgPool) {
    use base64::Engine as _;
    let fx = fixture(pool).await;
    let (app, m) = (&fx.app, &fx.t.member);
    for n in 0..3 {
        app.post("/api/v1/filters")
            .token(m)
            .json(
                json!({ "name": format!("Cursor c{n}@zz-miss.example"), "oql": "priority = high" }),
            )
            .send()
            .await
            .assert_status(201);
    }
    let decoded = |cursor: &str| -> String {
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(cursor.trim_end_matches('='))
            .or_else(|_| base64::engine::general_purpose::STANDARD.decode(cursor))
            .unwrap_or_else(|_| cursor.as_bytes().to_vec());
        format!("{cursor} {}", String::from_utf8_lossy(&bytes))
    };
    let filters = app.get("/api/v1/filters?limit=1").token(m).send().await;
    filters.assert_status(200);
    let cursor = filters.json["next_cursor"].as_str().unwrap().to_owned();
    let text = decoded(&cursor);
    assert!(
        !text.contains('\u{E000}') && !text.to_lowercase().contains("zz-miss"),
        "{text}"
    );
    // The next page works from it, in the order of the names.
    let next = app
        .get(&format!(
            "/api/v1/filters?limit=50&cursor={}",
            urlencode(&cursor)
        ))
        .token(m)
        .send()
        .await;
    next.assert_status(200);
    // Issues ordered by summary.
    let sorted = app
        .get(&format!(
            "/api/v1/search/issues?limit=1&oql={}",
            urlencode("project = PIT ORDER BY summary")
        ))
        .token(m)
        .send()
        .await;
    sorted.assert_status(200);
    let cursor = sorted.json["next_cursor"].as_str().unwrap().to_owned();
    let text = decoded(&cursor);
    assert!(
        !text.contains('\u{E000}') && !text.to_lowercase().contains("pi7q"),
        "{text}"
    );
}

/// A revoked token is never shown again, so its name (an address, here) goes
/// with it instead of staying until the user is deleted.
#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]
async fn revoking_a_token_deletes_its_name_value(pool: PgPool) {
    let fx = fixture(pool.clone()).await;
    let (app, m) = (&fx.app, &fx.t.member);
    let cookie = app.session(m).await;
    let count = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM pi_values WHERE owner_table = 'api_tokens'",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    assert_eq!(count().await, 1);
    let listed = app.get("/api/v1/me/tokens").session(&cookie).send().await;
    let id = listed.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"].as_str().is_some_and(|n| n.contains(A.token)))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    app.delete(&format!("/api/v1/me/tokens/{id}"))
        .session(&cookie)
        .send()
        .await
        .assert_status(204);
    assert_eq!(count().await, 0);
    for n in 0..2 {
        app.post("/api/v1/me/tokens")
            .session(&cookie)
            .json(json!({ "name": format!("again {n} t{n}@zz-miss.example"), "scopes": ["read"] }))
            .send()
            .await
            .assert_status(201);
    }
    assert_eq!(count().await, 2);
    app.delete("/api/v1/me/tokens")
        .session(&cookie)
        .send()
        .await
        .assert_status(204);
    assert_eq!(count().await, 0);
}
