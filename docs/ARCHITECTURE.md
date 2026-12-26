# OxiDocket Architecture

OxiDocket is an API-first project manager (issues, workflows, boards, sprints,
pages, search), written in Rust (axum + sqlx), with PostgreSQL as its only required
dependency. It is packaged as one stateless container that scales horizontally
on Kubernetes. The web UI (Svelte 5, plain JavaScript) uses only the public
API.

```
            ┌───────────── Kubernetes ─────────────┐
 browser ─► │ Ingress ─► Service ─► oxidocket pods │──► PostgreSQL
 API/CLI ─► │            (N replicas, stateless)   │    (data, sessions, jobs,
            │  each pod: HTTP API + static UI      │     LISTEN/NOTIFY events)
            │            + job workers + SSE fan-out│
            └──────────────────────────────────────┘    Redis (optional, later)
```

## Principles

1. **Everything is API.** Every capability is a documented `/api/v1` endpoint.
   Routes are registered with `utoipa_axum::routes!`, so they *cannot* be
   missing from the OpenAPI document (`/api/v1/openapi.json`). The test
   `openapi_operations_are_complete_and_unique` requires an operation id, tag,
   summary (doc comment) and responses on every operation. The UI uses only
   `ui/src/lib/api.js`.
2. **Stateless pods.** Sessions, jobs, locks and events all live in Postgres.
   Any pod can serve any request. On SIGTERM a pod finishes its in-flight
   requests, then exits.
3. **Security first.** Argon2id passwords. Tokens are stored as SHA-256 only.
   The two differ on purpose. People choose passwords, so guessing them must be
   slow and each needs a salt. Nobody chooses a token: it is random, or derived
   from a secret key, so it cannot be guessed however fast the hash is, and an
   unsalted digest can be found with one indexed lookup. Never use SHA-256 alone
   for a secret that a person chose.
   CSRF protection: the session cookie is `SameSite=Lax` and unsafe methods
   must send `X-Requested-With: oxidocket`. Strict CSP with no third-party
   scripts. Private projects return 404 to outsiders. Every privileged change
   is written to `audit_log` in the same transaction. Dynamic SQL needs
   `sqlx::AssertSqlSafe` and bound parameters only, never user input in SQL text.
   Markdown (issue descriptions, comments, pages) is stored and returned raw: every
   client must render it through a sanitizer, never as trusted HTML.
   Images from other sites reveal a reader's IP address and reading time to
   that site, so the web UI shows them as links unless the user opts in
   (Settings, Appearance). An instance-wide policy (block, or proxy through
   the server) is a planned admin setting.
4. **Users own their data.** Projects or the whole instance export to a
   versioned, documented archive and import back losslessly. The round-trip
   (export, import, export) must produce identical output.
5. **Dependency age gate.** Every crate, npm package and pinned container image
   must be at least 7 days old (`ruby scripts/age_gate.rb`). Install npm packages with
   `npm run install:aged -- <pkg>` in `ui/`. For Cargo, add with `cargo add`
   and then run `ruby scripts/age_gate.rb --fix`.

## Layout

```
crates/oxidocket/
  migrations/            numbered SQL migrations (see ranges below)
  src/
    main.rs              `oxidocket serve | migrate | openapi`
    app.rs               router assembly, middleware, health, static UI, job registry
    config.rs            OXIDOCKET_* env configuration
    error.rs             ApiError -> RFC 9457 problem+json
    bodies.rs            what request bodies may cost: size, values, places for large ones
    answers.rs           what long answers may cost: rooms, shares
    connections.rs       how answers are sent, and limits for who does not read them
    state.rs             AppState { db, config, events, jobs }
    audit.rs             audit::record(tx, Entry { .. })
    auth/                AuthUser/AdminUser extractors, sessions, tokens, passwords, authz
    email/               outgoing email: email::send, SendGrid and SES clients, SigV4
    invitations.rs       invitations by email: token, send job (admin side: api/admin, accepting: api/auth)
    token_warnings.rs    email before API tokens expire (their maximum lifetime: auth/token_policy.rs)
    coord/               events (LISTEN/NOTIFY fan-out), jobs (SKIP LOCKED queue), locks
    api/                 one module per feature; api/mod.rs merges their routers
    pages/               pages: access, tree, versions, moves, trash and addresses
    spaces/              personal spaces: names, sharing, and what administrators can do
    text_links.rs        links between issues and pages, found in their texts
    search/              OQL, quick search, the words of pages, and who may find what
    notifications/       who is told of what, and the inbox
    mcp/                 the MCP server at /mcp (docs/mcp.md): tools call the REST handlers in-process
  tests/common/mod.rs    TestApp harness (real router + fresh DB per test)
ui/                      Svelte 5 + Vite SPA (JavaScript), built to ui/dist
deploy/                  Containerfile, Kubernetes manifests / Helm chart
scripts/                 check.rb (quality gate), age_gate.rb, spdx.rb, hash_api_key.rb
docs/                    this file, API and admin guides
```

## Conventions (read before writing code)

**API shape**
- Base path `/api/v1`. JSON in and out. Field names use `snake_case`.
- IDs are UUIDv7. Issues also have human keys (`OXI-42`). Endpoints accept
  either form where natural.
- Status codes: list/get 200, create 201 (returns the resource), update 200
  (returns the resource), delete 204.
- Errors: return `ApiError`. Validation errors use
  `ApiError::Validation(field -> messages)` with status 422, which the UI maps
  to inline field errors.
- Bodies: take JSON with `JsonBody<T>`, which checks its shape and reads it straight into
  `T`. Never read a body into a `Value` first: small values take about 100 times the memory of
  their text. The limit is `app::MAX_BODY_BYTES`; a route with longer texts gets a
  `DefaultBodyLimit::max` of its own. `bodies::limit` counts what the server holds of large
  bodies. A route that streams its body instead of holding it (archives) says so with two
  layers, `DefaultBodyLimit::disable()` and `axum::middleware::from_fn(bodies::streamed)`, and
  enforces a limit itself. A body over 64 KiB is only read for someone who is signed on, so take
  the caller (`AuthUser`, `AdminUser`) before the body; the route for SAML responses is the
  exception (`bodies::from_anyone`).
- Lists: `PageParams` (`?limit&cursor`) and `Page<T>` (`{items, next_cursor}`)
  from `api::pagination`. Use keyset pagination, never OFFSET. A list with long texts (over about
  1,000 characters each) also has a limit in bytes: read it through `first_rows!`, which ends it early,
  and do not read texts that the answer does not have. Clients go on until `next_cursor` is null,
  however short a page is.
- Large answers share memory (`answers`). A handler that reads long texts takes a room first
  (`state.answers.list` or `.text`), while it holds no database connection, and returns
  `room.answer(&value)`. A list without a room gets a lower limit in bytes instead of a refusal.
  A tool that reads long texts (`Tool::reads_texts`) takes one room for all of its calls. An
  answer that is sent while it is read, in large parts, takes `.stream` and ends with `room.keep`.
- `connections` counts every request with a caller, and sends every answer: a handler has nothing
  to do for that. A change has its slot before the handler runs, so `503` means that nothing
  was changed. A change that waits for the lock of a project for long, or that takes long (many issues,
  their order), takes `search::guard::acquire_project` before its transaction, through
  `connections::Slot::after`, so that it has no slot while it waits.
  See [What a request can keep in memory](#what-a-request-can-keep-in-memory).
- Partial updates use `PATCH` with every field optional. Use
  `Option<Option<T>>` (with `#[serde(default, deserialize_with = "crate::api::serde_util::double_option")]`)
  only where clearing a value to null is meaningful.
- Each handler has a `///` doc comment (it becomes the OpenAPI summary), a
  `tag`, and a camelCase `operation_id` such as `listProjects` or `createIssue`.

**Auth in handlers**
- `user: AuthUser` requires authentication. `Option<AuthUser>` allows
  anonymous callers. `admin: AdminUser` requires an administrator, or the
  operator's master admin API key (`auth::master_key`), which has no user id:
  audit with `admin.actor().entry(..)` and store `admin.actor().user_id()` (an
  `Option`). Only where the work must belong to a user, take
  `admin: AdminAccount` instead, which refuses that key with 403 (and list the
  operation in `tests/master_key.rs`). Handlers that take either add
  `extensions(("x-oxidocket-admin" = json!(true)))` to their `#[utoipa::path]`
  so clients can tell (`tests/admin_marker.rs` fails if a handler lacks the
  marker).
- API keys and MCP: a key may also carry `mcp_grants` (what an agent may do on
  `/mcp`, see `docs/mcp.md`), independent of its REST scopes, but for
  `spaces.include`, which counts for both. Never add
  business logic to `crate::mcp`: a tool names a route from the table in
  `auth::grants` and the REST handler decides. A key with grants and no scopes
  is stored with the scope `mcp` and is refused on every REST route.
- Personal spaces and tokens: `auth::Reach` says how far a caller gets into personal spaces:
  `InPerson` (a session, with an administrator's hour), `Token` (a key with
  `spaces.include`, without the hour) or `None`. It is set once, where the credential becomes
  a user. Pass `user.viewer()` (id and reach) to what reads, never the id alone, and
  bind the reach where SQL asks for a role. What an administrator reads has no role to ask
  for: use `admin.knows_spaces()`, and say in the answer if something may be missing
  (`personal_spaces_included`). `tests/token_reach.rs` calls every operation, and fails for a new
  one that changes something until it is declared there.
- Do not give a grant a route that shows issues and pages together (backlinks, references,
  quick search), or one that deletes for good. Results of tools go through
  `mcp::tool_result`, which marks them as content and shows hidden characters.
- Project access: `work::access`. `access::project` is for the project itself
  (settings, members, exports), `access::ticket_project` and `access::issue`
  for its tickets, and `pages::access` for its pages. Use `Viewer` for reads, `Member` for edits, and `Admin` for
  project settings.
- Areas: a project has tickets, pages or both (`tickets_enabled`,
  `pages_enabled`). An area that is off is hidden and kept. Someone who can see
  the project gets 404 `tickets_disabled` or `pages_disabled`; everyone else
  gets the ordinary 404. Lists, searches and notifications leave its content
  out. Exports include it. `tests/project_areas.rs` calls every operation with
  a ticket tag, so a new one is covered without being listed. `tests/pages.rs`
  fails if an operation tagged `pages` is missing from its table of roles.
- Switched accounts: tabs of one browser share the session cookie, so a tab
  can be showing a user the cookie no longer belongs to. The UI sends
  `X-Oxidocket-User: <shown user id>` on unsafe requests; with a session
  credential, a different value is refused with 409 `identity_changed`. The
  server changes nothing, and the UI offers to reload as the new user. Requests
  without the header and API tokens are unaffected.

**Database**
- Use runtime-checked queries (`sqlx::query_as::<_, T>("...")` with
  `#[derive(sqlx::FromRow)]`). Do not use the compile-time `query!` macros;
  builds must not need a live database.
- Multi-statement changes go in one transaction. Audit entries and
  `events.publish` go in the same transaction.
- **Lock order.** A transaction that locks several of these takes them in this
  order: the settings row; people (the active administrators by id, if it needs
  them, and then the person it changes); that person's sessions; `api_tokens`
  rows (by id). A new row that refers to a token locks it too, so insert several
  in the order of the token ids.
- Lock people with `FOR NO KEY UPDATE`, never `FOR UPDATE`. `FOR UPDATE` also
  waits for everyone who only refers to a person, such as an audit entry or an
  import, which can take minutes. With `FOR NO KEY UPDATE` a reference to a
  person never waits, so it has no place in the order. `tests/lock_order.rs`
  checks both rules.
- Inside projects the order is: the project rows by id (`work::lock_project`),
  then their content, then the counters kept by triggers (`page_text_usage`),
  then `space_names`, then `pi_values`. Every write to a page holds its
  project's lock, and a move to another project holds both.
  `pages::access::begin` takes them and checks access again under them.
- Each team owns a migration number range and creates files named
  `NNNN_description.sql` inside it. Never edit a migration after it is merged.

| Range     | Owner                                                   |
|-----------|---------------------------------------------------------|
| 0001–0099 | foundation (users, sessions, tokens, projects, members, audit, jobs) |
| 0100–0199 | identity: local auth, users, groups, API tokens, preferences |
| 0200–0299 | SSO: LDAP, OIDC, SAML providers                         |
| 0300–0499 | work tracking: issue types, workflows, issues, comments, links, history |
| 0500–0599 | agile: boards, sprints, backlog ranking                 |
| 0600–0699 | search and saved filters                                |
| 0700–0799 | import/export                                           |
| 0800–0899 | administration: settings, notifications, webhooks       |
| 0900–0999 | attachments, custom fields, misc                        |
| 1000–1099 | pages and spaces                                        |

**Terms.** *Sealed*: encrypted by the application with the instance key and
bound to its row. *Tokenized*: text in which each email address is replaced by
a reference to a sealed value.

**Personal data** is anything that identifies a person: username, display
name, avatar URL, email address, SSO identity, and a session's client IP
address and user agent.
- Seal it in the application before writing it (`users::sealed`, bound to its
  row). Where it must be looked up, use a blind index (`users::name`,
  `users::email`).
- Never add a plaintext column for it. Never use `lower()` or `ILIKE` on it in
  SQL. Never log it.
- Read a person as a `UserRef` through `users::user_ref`. Select the `*_ct`
  columns with `user_ref_columns!`. The key comes from
  `state.config.secret_key`.
- To match or sort by name, use the per-pod directory (`state.people()`,
  `users::directory`).
- A write that changes names calls `directory::announce_users` in its
  transaction and `state.directory.changed_users` after commit. Pods then
  update only those entries instead of rescanning.
- In audit entries, jobs and history, record people by id, or seal the value
  (`audit::seal_fields`, `sealed_json`).
- Every text/jsonb/bytea column is classified in `src/pii.rs`. A test fails
  for an unclassified one.

**Free text** (summaries, descriptions, comments, history values, pages and
their versions, project descriptions, sprint goals, saved filters, board
scopes, token names) goes through `crate::pi`.
- Write: use `pi::tokenise` (or `tokenise_in_place`, `tokenise_json`, and
  `tokenise_new_batch` for imports).
- Read: collect every text of a response in a `pi::Batch` and resolve them all
  with one query.
- Diagnostics and audit copies that must carry no address: use `pi::redact`.
- Never store or return the stored form of a tokenized text (it holds
  references, not the original). Never `ILIKE` it for an address.
- A new free-text column needs three things:
  1. Classify it `Tokenised` (or `Redacted`/`Rejected`) in `src/pii.rs`.
  2. Add the `pi_owned_delete` trigger to its owner table (migration 0902).
  3. Give its search an owner in `pi::search`.

**Realtime**
- Server: publish an `Event { topic, kind, data }` with
  `state.events.publish(&mut *tx, &event)`. Topics are `project:<id>`,
  `issue:<id>`, `page:<id>` and `user:<id>`. Keep `data` small (ids and changed fields);
  the UI fetches again what it needs. Issue, comment and page events carry
  `actor_id` (who made the change). Never put the title of a page in one.
- Someone who gets access to something follows no topic of it yet, so also tell them on
  `user:<id>`, as `work::members` (`member.*`) and `spaces::Writer` (`space.updated`) do.
- To announce one change on several topics, publish copies made with
  `event.on_topic(other)`. Events with the same `id` must differ only in
  `topic`, because clients drop duplicates by `id`.
- The SSE endpoint must check that the subscriber can see each topic.
  Delivery on a pod is routed by topic (`Events::subscribe_topics`). Each
  subscriber has its own bounded buffer, so a burst on other topics never
  makes it fall behind.
- UI: follow topics through the shared hub in `ui/src/state/live.svelte.js`.
  It opens one stream per tab, reconnects with backoff, and sends `resync`
  after gaps. Keep issues in the shared store (`ui/src/state/issues.svelte.js`)
  so edits show on every screen. Use `lib/issueList.js` for filtered, live
  issue lists.

**Project access in SQL**: the SQL function `project_role_of(user_id, project_id, reach)`
(migration 1006) returns `admin`, `member`, `viewer` or NULL. It covers personal
spaces, where administrators have no role of their own: never replace it by a
check of `is_admin`. It runs for every project in lists and searches, so the rule
for spaces is in `space_role_of` (the same migration), which also takes the reach of the
caller (`auth::Reach`; `'none'` for what has nothing to do with spaces). `auth::authz` and
every query that filters by visibility use it, so the rule lives in one place.
A query that shows ticket content of several projects uses `ticket_role_of`
instead (migration 1000): the same role, but NULL while the tickets are off.
`page_role_of` is the same for pages; add `deleted_at IS NULL`, or the trash shows.

**Ranks**: orderable things (issues, boards, pages) use `work::rank`:
fixed-width base-36 strings that sort with plain string comparison. Describe
your table with `rank::Ranked` (or implement `rank::RankStore`) and call
`rank::place`: it puts an item next
to an anchor and, when the gap is full, respaces only a small window around it.
Publish the returned changes (other than the moved item) as a `*.reranked`
event listing `{id, rank}` so clients patch them in place.

**Notifications**: issue and comment writes call `notifications::issue_changed`
and related functions in their transaction. That call only enqueues a
`notifications.fanout` job. The job decides who to notify: mentioned people,
the new assignee and watchers. It never notifies the actor, and it notifies
only people who can see the project. It pushes `notification.created` on
`user:<id>`. Events by the same actor on one issue are merged into one unread
entry. A page only tells people who are newly mentioned in it; an import or a
restored version tells nobody. Many unread mentions in pages by one author
become one entry, and none is dropped (the module docs have the rules).
`@mentions` stay plain Markdown text. The server and UI parsers share
the test vectors in `crates/oxidocket/tests/fixtures/mentions.json`.

**Pages** (`crate::pages`; the module docs have the details, and [pages.md](pages.md)
what people see)
- A page is found by its short id. The slugs in its address are for people and
  change with the title, so never store an address: store the id and build the
  address with `pages::paths`. The server and the UI share the test vectors in
  `crates/oxidocket/tests/fixtures/page_paths.json`.
- `pages::store::save_text` writes every title and body. Put what is derived
  from the text of a page there.
- Moving a page to another project takes the project admin role in the old one
  and member in the new one. Pages below it that are in the trash stay behind.
- A save deletes the versions of its page that are both beyond the newest 1,000
  and older than 30 days, so quick saves cannot push out a page's
  history. It deletes at most 100 at a time.
- The texts of a project's pages, versions and trash included, may take 2 GiB
  (`page_text_usage`, kept by triggers).
- Everyone who writes in a project waits for its lock. Do not send one query
  per page while holding it: a tree can have 10,000.
- Deleted pages stay in the tree with `deleted_at` set until the
  `pages.purge` job deletes them after 30 days. Every query that lists pages
  must leave them out.
- Titles and slugs of pages stay out of logs, events and audit entries. Use the
  short id.

**Links in texts** (`crate::text_links`; the module docs have the details)
- Every save of a page, a description or a comment calls `text_links::sync` (an
  import, `add`) with the text as stored, never as typed: a key inside an email
  address must not be kept. A new way to write one of these texts must too.
- A link is stored by what the text says (a short id, or a key and a number), so
  it survives renames and moves and may point at something that does not exist
  yet. At most 500 are kept per text.
- Lists of links leave out what the reader cannot open and never say so: no
  counts, no gaps. `GET /references` looks up many keys and short ids at once;
  a hidden target answers like a missing one.
- To show a page outside its own screen, use `pages::cards::of`.

**Finding pages** (`crate::search::pages`)
- Quick search (`kinds=pages`) covers the title and text of every page the
  caller can see. It finds the beginnings of words, not parts of them, and any
  part of a sentence in Chinese, Japanese and other scripts without spaces.
- The words are in `page_words`, written by `pages::store::save_text` and
  nowhere else; they hold nothing of an email address. There is no index on
  them: its lists would hold hidden pages.
- Ids and titles are found by a statement of their own. If the one for the texts
  takes too long, the answer has those hits and `pages_incomplete`. Never limit
  a search in another way without saying so in the answer.
- `guard::page_scope` is `guard::scope` for pages. It counts personal spaces,
  also those that a token does not reach: then its caller is restricted.

**Personal spaces** (`crate::spaces`; the module docs have the details)
- A space is a row in `projects` with `kind = 'personal'` and an `owner_id`. It
  has pages and members; to everything else it is not a project.
  `work::access::project` does not find it, `project_or_space` does. A query that
  lists or counts projects needs `kind = 'team'`.
- Its `projects.key` is internal. No response, event, log or export may show it:
  use the id, and the name from `space_names`. The page endpoints of a project also take
  `~name` and `~me` for a space.
- `space_names` is one namespace for usernames and names of spaces, ignoring
  case. Triggers on `users` keep it for every way an account is written; a
  conflict is a unique violation of `space_names_taken`. To look for a free
  username, ask `spaces::names::unavailable`, not `users`.
- The names of spaces are personal data (most are usernames): sealed, masked in
  logs, and never in an event or an audit entry.
- Who a space is shared with is for its owner only. No response or event may tell
  the others who follow it.
- A hidden space, or a page in one, must cost the same number of queries as one that
  does not exist. Find and check it in one query (`work::access::find_space`,
  `pages::access::page`). `tests/spaces.rs` counts the statements.
- When a space or its owner changes, `Writer::tell_all` sends `space.updated` with its id to
  the owner and to everyone it is shared with, each on their own topic. Never send it more
  widely: that would tell of a space that was private. Who only reads a space because
  everyone can hears of it while it is open (`project:<id>`), and `/u` asks on each visit.
- The notices `space_opened` and `space_reassigned` belong to the person who owned the
  space at the time. Nothing may delete, hide or filter them, also not a cleanup job.
  Deleting a space would (`notifications.project_id`): whoever adds that must keep them.
- `audit::record` stores the owner at the time. `pages::Writer::audit` records nothing
  about pages in a space: that is not for administrators.
- What ends access to a space without an event on its topic must end open
  streams too (`api::events`: an administrator's hour, the instance setting).

**Background work**: register a handler in `app::job_registry()` and enqueue it
with `coord::jobs::enqueue(&mut *tx, "kind", payload, Some(user.id))`. Clients
poll `GET /api/v1/jobs/{id}` for `progress` and `result`. Handlers must be
idempotent because they are retried with backoff.

**Testing (TDD)**: write the failing test first. API tests use
`tests/common::TestApp` through the full router with `#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]`,
so every test gets its own throwaway database. Cover permissions
(outsider, viewer, member, admin), validation errors and the success case.

**Test database**: sqlx names per-test databases after the test path, so
parallel checkouts sharing one Postgres collide. Use a private, per-checkout
container: `ruby scripts/test_db.rb up && eval "$(ruby scripts/test_db.rb env)"`
(`down` removes it).

**License headers**: every source file starts with a comment carrying
`SPDX-License-Identifier: MPL-2.0` (after a shebang or doctype; Helm templates
use a trimmed template comment). Migrations are exempt, since they are never
edited once merged. `ruby scripts/spdx.rb --fix` adds missing headers.

**Quality gate**: `ruby scripts/check.rb` checks license headers, runs fmt,
clippy `-D warnings` (pedantic), Rust tests, UI tests and build, and the
dependency age gate. It must pass before every commit.


## What a request can keep in memory

A pod has 512 MiB. These are the ways in which a request makes the server keep memory while
it runs or waits, or after its handler is done. Whoever adds another one adds a row, and a limit.
Over a limit the answer is `503`, or `429` where it says so, and nothing was changed.

1. A place is taken only while the server really holds memory or a database connection for it,
   never while it waits for the client or for someone else.
2. What people who are not signed on can take is never shared with those who are.
3. Each limit names who could use it up, and what the others can still do.
4. A limit that protects less than about 20 MiB is left out: fewer rules are better.

| What is kept | Limit per person | Limit per pod | Where |
|---|---|---|---|
| Request with a caller, when all of it is here, until its answer is sent | 64 | 1,024, and 8 of each person that do not count | `connections::Limits::unfinished`, `always` |
| Request that is still arriving: up to 64 KiB of its body, about 180 KiB with what reads it (from someone unknown 105 KiB) | 64 | by the number of people, and of connections of those who are unknown | `Limits::arriving`, `bodies::arrive` |
| Request body beyond 64 KiB, and what is parsed from it | 16 MiB | 64 MiB | `bodies::limit` |
| Request body of someone unknown | 64 KiB for each request; SAML 256 KiB | SAML: 16 MiB of their own. Others: only by the number of connections | `bodies` |
| Password that is hashed (19 MiB each) | 1 in the queue. For someone unknown: 2 of an address, and 1 of them for the same account | 3 for people who are not signed on, and 1 for those who are. The others wait for up to 10 seconds, without a slot for changes | `auth::password::By`, `connections::Slot` |
| Change that is here and runs, with its database connection and the answer it builds | a quarter of those per pod (4) | three quarters of the database connections (15) | `Limits::changes` |
| Read that waits for a database connection | as unfinished requests | as unfinished requests | |
| Long answer while it is built (texts, JSON) and until its last byte is sent | 12 MiB | 48 MiB | `answers::Rooms` |
| List that got no room | 4 of at most 384 KiB | 32 | `Rooms::list` |
| Long answer of a change until its last byte is sent | 10 MiB, and it counts as one of their changes | 128 MiB; over that it also keeps its slot of all changes, and is cut off after 2 seconds if others need that | `Limits::changed`, `connections::HURRY` |
| Long answer to someone unknown (UI files, the API description, which all share) | one part of 64 KiB for each connection | by the number of connections | `connections::in_parts` |
| Compressing such an answer (gzip, about 300 KiB) | | 128; the others are sent uncompressed | `Limits::encoders` |
| Short answer (up to 64 KiB) that is not read | as unfinished requests | as unfinished requests | `connections` |
| Compressing an answer (gzip, about 300 KiB) | in the room; as unfinished requests for short ones | the same | `answers::ENCODER` |
| Answer in the connection | one part of 64 KiB, counted above | the same | `connections::in_parts` |
| Answer in the system | 64 KiB (Linux: 128 KiB) for each connection | by the number of connections | `connections::listen` |
| Client that takes nothing | disconnected after 60 seconds | the same | `Limits::stalled` |
| Client that reads slowly | disconnected after 60 seconds if others need its place | the same | `connections` |
| Wait for the lock of a project (many issues, their order, moved cards) | 2, without a database connection or a slot for changes, then `429` | one for each project, and a quarter of the database connections | `search::guard::acquire_project`, `connections::Slot` |
| Search | 2, then `429` | half of the database connections | `search::guard::acquire` |
| Stream of events: up to 256 events that wait | 32 | 4,096 | `Limits::events`, `coord::events` |
| Audit export, download of an archive: one batch or part at a time | in a room (3 MiB each) | the same | `Rooms::stream` |
| Archive that is sent to the server, with a database connection | 2 | a fifth of the database connections, at most 4 | `Limits::uploads` |
| Jira file, converted in memory | | 1 (`OXIDOCKET_JIRA_MAX_BYTES`) | `JIRA_CONVERSIONS` |
| Job that a request started | none: jobs wait in the database | `OXIDOCKET_WORKERS`; exports and imports `OXIDOCKET_PORTABILITY_JOBS` | `coord::jobs` |

Who could use up a limit that all share, and what the others can still do then:

| Limit | Who | The others |
|---|---|---|
| Unfinished requests | 19 people with 56 each that they do not read | have 8 at a time each |
| Bodies over 64 KiB | 4 people, for up to 20 seconds each time | save everything up to 64 KiB |
| Slots for changes | 4 people whose changes really run | wait for up to 5 seconds, and read as always |
| Answers to changes that nobody reads | 13 people | have their changes made, and get long answers to them if they read these within 2 seconds |
| Rooms for long answers | 4 people who do not read, until they are cut off after 60 seconds | get shorter lists, and texts up to 64 KiB; save as always |
| Lists without a room | 8 people | get lists up to 64 KiB |
| Hashes for people who are not signed on | very many addresses at once: each has 2 in the queue, right or wrong | wait to sign on, for up to 10 seconds, then `503`; whoever is signed on notices nothing |
| Hashes for people who are signed on | very many people who change passwords at once: each has 1 in the queue | wait to change a password, for up to 10 seconds, then `503`; everything else goes on, and people sign on as always |
| SAML responses over 64 KiB | anyone | sign on with a smaller response, or in another way |
| Compressed answers without sign-on | anyone | get the same files uncompressed |
| Searches | 5 people whose searches really run | wait for up to 1.5 seconds, then `429` |
| Streams of events | 128 people with 32 each | have no live updates, and everything else |
| Uploads of archives | 2 administrators | cannot import an archive until one is done |
| Conversion of a Jira file | 1 administrator, also while the file arrives, as it is held in memory | cannot import another Jira file meanwhile |

The server does not limit the number of connections, nor that of requests of people who are not
signed on: anyone could use such a limit to lock out the others. A connection without a request
costs a few KiB; one that sends up to about 400 KiB of headers keeps those. The Ingress limits both.

## Personal data in free text (data protection impact)

People paste email addresses into issue descriptions, comments and other free
text. The product rule is that personal data is encrypted by the application
at rest, so free text is **tokenized**: `crate::pi` finds the addresses when
text is saved and stores each in `pi_values`, sealed, with a reference in its
place. On read, each reference is replaced by its address.

- **What is detected.**
  - *Detected:* email addresses in prose, Markdown links and `mailto:` links,
    inline code, fenced code and quoted headers (`From: Ada <ada@x.org>`),
    with Unicode local parts and internationalized domains. A service address
    such as `git@github.com:org/repo.git` **is** tokenized, because it cannot
    be told apart from a person's, and a shared mailbox is personal data too.
  - *Not detected:* `user@host` (no dot), `pkg@1.0.2` and `pkg@1.0.0-beta`
    (the last label must be letters), `@scope/pkg`, obfuscated forms
    (`ada at example dot com`), full-width `@`, and addresses split by
    formatting.
  - *Other kinds* (phone numbers, IBANs, national ids, IP addresses) need only
    one more entry in `pi::detect::DETECTORS`. The schema stores a `kind` and
    needs no change.
  - *Scanning:* detection scans linearly (no backtracking engine) and is
    bounded per candidate.
  - *Trimming rules:* detection trims an address instead of skipping it. An
    over-long local part keeps its last 64 characters. Leading dots and dashes
    are dropped. A domain keeps the labels that are well formed. Letters and
    digits of any script count, combining marks included (Devanagari, Thai,
    accents written as separate characters). Symbols, emoji and punctuation
    end an address (`📧ada@example.com` is `ada@example.com`).
  - *Invisible characters* (zero-width space and joiners, the soft hyphen,
    bidi marks, variation selectors) do not hide an address. It is found as if
    they were not there and stored with them, and its blind index ignores
    them.
  - *Limit per text:* one text may hold at most 500 addresses, and every
    occurrence counts. Above that, the field gets a 422 (each reference is 102
    bytes).
  - *Words attached to an address:* sometimes an address is captured together
    with a word attached to it. OxiDocket stores the whole text and also
    records the address inside it as an alias (`pi_value_aliases`, a side
    table with a btree index). `find` and search match the alias (`find`
    marks those places `match: alias`). `erase` deletes aliases only with
    `include_aliases: true`, because the alias may be another person's
    address. A default erase reports how many it left in `aliases_kept`.

    | Form | Example | Result |
    |---|---|---|
    | Word of five letters or more after a dot, or capitalized after a lower-case label | `ada@example.com.Thanks`, `.thanks`, `.THANKS` | alias |
    | Word in another script after the domain | `ada@example.comです` | alias |
    | Latin local part after a word in a script written without spaces (Han, Hiragana, Katakana, Hangul, Thai, Lao, Khmer, Myanmar); at least two characters of tail, so `中x@` is not `x@` | `連絡先はada@example.com`, `请ada@example.com` | alias |
    | Latin, Greek or Cyrillic name before the local part | `Σam@`, `Яna@`, `ünal@` | no alias |
    | Real address with a long top-level domain | `ada@mail.example.technology` | also reads as `ada@mail.example`: an alias, so only an `include_aliases` erase removes it |
    | Word of up to four letters after a dot (reads as a top-level domain) | `.then`, `.ok` | kept as the longer text |
    | Lower-case word attached without a dot (reads as part of the domain) | `ada@example.comthanks` | kept as the longer text |
    | Accented Latin letter before the address (reads as a name) | `éada@example.com` | kept as the longer text |
    | Word in a script written with spaces, before the local part | `спросиada@example.com`, Devanagari, Arabic | kept as the longer text |

    "Kept as the longer text" means it is found and erased only as the whole
    longer text.
  - *Accepted false positives:* `logo@2x.png`, `pkg@1.0.0-rc.next`, and the
    `p@host` of `https://u:p@host`. They survive a round trip and cost
    nothing.
- **Purpose and minimization.** The addresses are kept only so that the text a
  person wrote reads as they wrote it, and so that an exact address can be
  searched (blind index) and erased. Nothing else reads them: no list of
  addresses exists, the log and diagnostics carry `[email]` instead
  (`pi::redact`), and audit copies of a title are redacted, not tokenized.
- **How it is stored.** `pi_values(id, kind, owner_table, owner_id,
  owner_column, value_ct, value_bidx, project_id)`. `value_ct` is the original
  spelling sealed with the instance key; its associated data names the value's
  id, its kind and its owner, so a ciphertext moved to another row, or a row
  pointed at another owner, does not open. `value_bidx` is an HMAC of the
  normalized address (the same normalization as `users::email`) under its own
  context. A reference is a private-use delimiter pair around the 32 hex digits
  of the id written as private-use characters: no letters or digits, so it
  never collides with Markdown and text search never matches inside one. Every
  private-use opener in incoming text is doubled, so **a client cannot forge a
  reference**. Also, on read a reference is replaced only for the
  owner it was written for, so a reference copied to another row or column
  reads `[removed]`.
- **Ownership and retention.** Each row and column owns its values. Editing
  reuses the rows of addresses it keeps and deletes those it drops, under an
  advisory lock per owner column, so concurrent edits leave no orphans. An
  edit locks the owner row (comment, saved filter, project, issue, board,
  sprint; for a page, its project) before it touches the values, the order a delete uses, so an edit
  racing a delete never deadlocks.
  Deleting an owner (an issue, comment, project, sprint, board, filter, token,
  or anything that cascades to them) deletes its values; so does revoking a
  token (a revoked token is never shown again): a statement-level
  trigger per owner table (migration 0902). History rows own their own values,
  so history keeps what was written until the issue is deleted.
- **Erasure (right to be forgotten).** `POST /api/v1/admin/pi/find` lists where
  an address is written (the first 500 owners, project and issue key or the
  short id of the page, and the
  total; never the text, and the lookup itself is audited; a token that does not
  include personal spaces is told so, and nothing of what is in them);
  `POST /api/v1/admin/pi/erase` deletes every stored value of that address by
  blind index. This is crypto-shredding: the encrypted value is deleted, so
  the references that remain read `[removed]`. Both also cover the
  invitations sent to the address (found by `invitations.email_bidx`, in any
  state): `find` counts them and `erase` deletes them, reported as
  `invitations`. Erase returns the counts, is idempotent, and audits the counts
  and the kind, never the address. Personal spaces are always erased too; what was counted in
  them is apart in the entry (`audit::IN_SPACES`), and a token that does not include
  spaces gets neither that nor numbers with them in it.
  For aliases (`match: exact` versus `match: alias`, and `include_aliases`), see
  "Words attached to an address" under "What is detected". Board views
  include the count of a project's values in their `ETag`, so cached views do
  not outlive an erasure.
- **Read surfaces.** REST (issues, comments, activity, links, notifications,
  boards and cards, sprints, projects, filters, tokens, search, suggestions,
  recent issues), MCP tools (they call the REST handlers), exports (archives
  carry the text as written and import tokenizes it again, so
  export, import, export is byte for byte the same) and the web UI all show the
  original text to anyone who may read the text. There is no raw-form option and
  no masking.
- **Search.** `text ~`, `summary ~`, `description ~`, `comment ~`, quick search
  and the issue list `q` find an address typed whole (any case) through the
  blind index; the rest of the text is searched as before (the trigram indexes
  see references, not addresses). Quick search finds pages the same way. A fragment of an address (`ada@exa`,
  `example.com`) finds nothing. Saved filters and boards keep an address
  literal in their query: the reference is replaced by the address before the
  OQL parser sees it. Each row is looked up through the owner index of
  `pi_values`. So the cost of a search does not depend on how many values of
  the address exist, even in projects the caller cannot see. (An earlier
  design joined the hits to the rows. Its cost did depend on that number, and
  it timed out for restricted callers.)
- **Names and sort keys.** A saved filter's name is unique per owner through
  a keyed index of the lower-cased name (`name_bidx`, migration 0603), so a
  name holding an address behaves like any other; lists order by `name_sort`
  (the name with addresses redacted). `ORDER BY summary` sorts the summary with
  references replaced by `[email]`. Page cursors therefore never hold a
  reference or an address.
- **Known gaps.**
  - Usernames in `@mentions` are plain text, not tokenized.
  - Obfuscated addresses and other kinds of personal data are not detected.
  - Some words attached to an address cannot be told apart from a domain (see
    "What is detected").
  - An erasure does not rewrite `name_bidx` (a keyed hash of a saved filter's
    whole name, which may include an address). It is deleted with the filter,
    and it identifies nothing without the key and the exact name.
  - Key rotation is not implemented: the key is never changed.
  - There is no per-user audit view yet.

## UI

- Svelte 5 (runes) with plain JavaScript and JSDoc types, built with Vite.
  There is no CSS framework: the design tokens are CSS custom properties.
- **Dark theme by default.** Light theme is
  selectable, saved in the user's preferences, and follows
  `prefers-color-scheme` only when set to "system". Accent color is green.
- The UI must be keyboard-first: a command palette (`Ctrl/⌘-K`),
  single-key shortcuts and focus-visible styling. It should feel fast through
  optimistic updates and live updates over SSE, and meet WCAG AA contrast in
  both themes.
- Pages live in `ui/src/pages/` (screens) and `ui/src/lib/pages/` (tested
  logic: addresses, tree, conflicts, version diffs, heading links). A screen
  works on a `Home` (`pages/home.svelte.js`) and never asks what kind of place
  the pages belong to. Trash, history and editing are `?view=` in the address,
  so no title can collide with them. `state/pageTrees.svelte.js` holds the
  shared tree of each project, `state/openPage.svelte.js` the page on screen.
- Personal spaces use the same page screens. `ui/src/spaces/` has only what is theirs
  (creating, settings, the notice of an administrator's hour), `state/spaces.svelte.js`
  the list and each space. Never say that something is shared with nobody, or why a
  name is not available, unless the server said so.
- State that outlives a screen must not show to the next person who signs on in the tab:
  empty it with `onForget` (`lib/forget.js`). `lib/forget.test.js` finds what does not.
- A request belongs to the person who sent it. Once they have signed out, its promise
  never settles, so nothing after the `await` runs for the next person, not even a
  `finally` (`sender` in `lib/api.js`). So no caller has to check, but whatever outlives a
  screen and notes that a request is on its way must also forget that note. Send every
  request through `lib/api.js`, uploads too, and mark what is the same for everyone
  `anyone: true`.
- Judge what expires with `serverNow()` (`lib/clock.js`), never with `Date.now()`.
- The router returns to the reading position on Back, on every screen
  (`lib/scrollMemory.js`). A screen that loads its text calls `contentReady()`
  once it is there, and does not scroll while `returningToPlace()`.
- Nobody loses text, on pages and on issues alike. Drafts are kept per tab
  (`lib/drafts.js`). `guardUnsaved` asks before leaving, `signOut` before
  signing out; a session that ends by itself does not ask. When an editor has
  to close (access, trash, move, switched off), `KeptDraft.svelte` shows what
  was written, to read and copy. What is typed during a save stays unsaved in
  the open editor. A new place for long text follows the same rules: the editor
  and its draft stay until the server has answered, an answer that comes late
  touches only its own text, and Cancel asks (`askDiscard`). What is new (a
  comment, a page) is sent through `state/outbox.svelte.js`: someone may leave
  and be back before the answer, which then goes to the screen that shows the
  draft now, and nothing is sent twice. Test it for a slow and a refused save,
  leaving, another item in the same editor, lost access, a deleted item and
  signing out (`issues/detail/leaving.svelte.test.js`), with
  `focusoutOnRemoval`: a browser takes the focus from an editor while it closes.
- An answer and its live event come in any order, and a list asked for before a
  change can arrive after it. Add to lists with `lib/lists.js`, which takes
  each thing once, and ask again when a request was under way. Every kind of
  save is tested with `inAnyOrder` (`components/__fixtures__/orders.js`).
- State shared between screens is made with `makeShared` (`lib/shared.svelte.js`):
  a `$derived` never wakes for state that was made inside it.
- Boards live in `ui/src/boards/` (screens) and `ui/src/lib/board/`
  (framework-free, tested logic: the board model, the live store, keyboard
  drag, backlog, column editor). Drag and drop (pointer and keyboard) is
  shared through `boards/dragSurface.svelte.js`. Charts are hand-drawn SVG
  (`boards/charts/`, `lib/charts/`) using the `--viz-1..8` series tokens,
  which are validated for color-vision deficiency in both themes; every
  chart has a table view. The issue side panel is `issues/IssuePanel.svelte`.
- **Text is Markdown.** `issues/Markdown.svelte` shows it and
  `editor/RichEditor.svelte` edits it, both with `styles/markdown.css`. The
  editor's value is always Markdown, and text nobody touched is kept byte for
  byte. The screen shows what will be saved: what Markdown cannot say is
  changed as it comes in (`editor/expressible.js`), and the only differences
  allowed are the list in `editor/accepted.js`. A new command, node or way to
  paste goes into `editor/randomEdits.js`, whose test checks this. Its engine (Milkdown, `editor/rich.js`) is loaded when an editor is
  used; import it only dynamically. A source mode is always there, and texts
  too heavy for the engine (`lib/denseText.js`) open in it. Everything that
  reads a text while someone types or saves takes time in proportion to its
  length: test new code of this kind with `expectLinear` (`lib/testing.js`).
  A screen that keeps drafts takes them from `ondraft`, which has the last
  key also when the screen is left.
- **Addresses in Markdown** are judged by `lib/markdown.js` by where the
  browser would go, after its own cleanup of the address. Use that one check
  for links and images; do not match addresses with patterns.
- **Layout blocks** (figures, columns, files, sorted tables) are Markdown
  blocks with one strict grammar in `lib/layoutBlocks.js`; anything not valid
  stays text. The server finds the attachments, pages and issues a text
  refers to with `work::markdown_refs`. Both share the test vectors in
  `crates/oxidocket/tests/fixtures/markdown_blocks.json`, and
  `markdown_generated.json` compares them over generated documents.
- Import and export screens live in `ui/src/portability/` (logic in
  `ui/src/lib/portability/`, tested): `ExportPanel` follows an export job to
  its download (project settings, admin console); the admin console's
  Import & export section hosts the import wizard (upload with progress,
  dry-run review, apply). Uploads use `api.upload`, which reports progress
  and shares the write guard, headers and errors of every other request.
- **Saving: one confirmation pattern.** Every successful save, create,
  delete or state change the user asked for confirms with a toast from
  `saved(what, { verb, detail, undo })` in `ui/src/state/toasts.svelte.js`
  ("Profile saved", "Mia deactivated"). When the change can be reverted, pass
  `undo`: the Undo button appears **in that toast only**, never inline as
  well. Failures use `toast.error` (or `failToast`) and leave the form as it
  was. No silent saves. The one exception is a change that shows itself
  at once across the whole screen (switching the theme).
- Development: run `oxidocket serve`, then `npm run dev` in `ui/` (Vite
  proxies `/api`). Production: the server serves `ui/dist` from
  `OXIDOCKET_UI_DIR`.

## Running locally

Follow [Development](../README.md#development) in the README. To serve the
built UI from the API server instead of the Vite dev server, run
`npm --prefix ui run build` and also set `OXIDOCKET_UI_DIR=ui/dist`.
