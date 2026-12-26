# OxiDocket Architecture

OxiDocket is an API-first project manager (issues, workflows, boards, sprints,
search), written in Rust (axum + sqlx), with PostgreSQL as its only required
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
   Markdown (issue descriptions, comments) is stored and returned raw: every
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
    state.rs             AppState { db, config, events, jobs }
    audit.rs             audit::record(tx, Entry { .. })
    auth/                AuthUser/AdminUser extractors, sessions, tokens, passwords, authz
    email/               outgoing email: email::send, SendGrid and SES clients, SigV4
    invitations.rs       invitations by email: token, send job (admin side: api/admin, accepting: api/auth)
    token_warnings.rs    email before API tokens expire (their maximum lifetime: auth/token_policy.rs)
    attachments/         files in a project: upload, references, access, previews, cleanup (see Attachments)
    converter/           office documents to PDF through Gotenberg: the only place that talks to it
    chunks.rs            sealed 1 MiB chunks of large content (archives, attachments)
    coord/               events (LISTEN/NOTIFY fan-out), jobs (SKIP LOCKED queue), locks
    api/                 one module per feature; api/mod.rs merges their routers
    pages/               pages: access, tree, versions, moves, trash and addresses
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
- Lists: `PageParams` (`?limit&cursor`) and `Page<T>` (`{items, next_cursor}`)
  from `api::pagination`. Use keyset pagination, never OFFSET.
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
  `/mcp`, see `docs/mcp.md`), independent of its REST scopes. Never add
  business logic to `crate::mcp`: a tool names a route from the table in
  `auth::grants` and the REST handler decides. A key with grants and no scopes
  is stored with the scope `mcp` and is refused on every REST route.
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
  in the order of the token ids. Attachments come last: after
  the project row, the row whose text refers to the files and its `pi` values
  come the `attachments` rows by id, their `attachment_refs`, the
  `attachment_contents` by id, their `attachment_previews`, and the
  `attachment_usage` rows by project.
  A move of pages to another project locks the files before the pages: it holds
  both projects, and who writes to a page waits for its project first.
- **Counters of a project** (`attachment_usage`) are locked last. A transaction
  that has one never waits for the project, so `project_id` is no foreign key
  there: migration 0903 says why. Copy that shape for other counters.
- **References to attachments.** Whatever adds or removes `attachment_refs` rows
  first locks the files they point to, by id, `FOR KEY SHARE`. A transaction that
  does so for several texts locks all of their files at once, before the first:
  `attachments::lock_files` (a page save that prunes, a bulk edit) and the
  `attachments_lock` trigger on `issues` (an issue with its comments).
  `sync_refs` does, and so does the `attachment_refs_owned_delete` trigger, for
  single deletes and cascades alike. That is enough for a permanent deletion of
  pages: one statement deletes their versions, which use all of their files. A
  deletion of a file locks it `FOR UPDATE`, so once it has the
  file nobody else holds a reference to it, and it never waits for one. It takes
  one file at a time; a project's deletion takes all of its files by id
  (`attachments_lock` trigger), and a move those of the moved pages. Whoever
  waited for a file checks that it is still in its project. A deletion that writes an audit entry locks the
  project `FOR KEY SHARE` before the file. `tests/attachment_locks.rs` checks
  this. Nothing in the application deletes a project yet. Whatever does so first
  needs the edits and deletions of issues and comments to lock the project
  before the issue, which not all of them do today.
- Lock people with `FOR NO KEY UPDATE`, never `FOR UPDATE`. `FOR UPDATE` also
  waits for everyone who only refers to a person, such as an audit entry or an
  import, which can take minutes. With `FOR NO KEY UPDATE` a reference to a
  person never waits, so it has no place in the order. `tests/lock_order.rs`
  checks both rules.
- Inside projects the order is: the project rows by id (`work::lock_project`),
  then their content, then the counters kept by triggers (`page_text_usage`),
  then `pi_values`. Every write to a page holds its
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
their versions, project
descriptions, sprint goals, saved filters, board scopes, token names) goes
through `crate::pi`.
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

**Attachments** (`crate::attachments`) are files in a project. Issue
descriptions, comments, pages and their versions refer to them by path
(`/api/v1/attachments/<id>/content`) or in a `::file[Name]{ref=<id>}` line. The
raw text decides, in code too: a reference that is missed loses the file.
- Whatever writes such a text calls `attachments::sync_refs` in the same
  transaction, with the text as written. The recorded references decide who can
  read a file, and keep it from the cleanup.
- Whoever can read something that refers to a file can read the file. The
  `live_ref!` macro is the one place that says so: whoever reads a page reads
  the files of its old versions, only members those of pages in the trash, and
  nobody those of an area that is off.
- While nothing refers to a file, only its uploader can read it. A file that is
  used only where someone cannot look is a 404 for them, also for its uploader,
  but it is not unused: no list shows it and no job deletes it.
- A new reference counts only if the file is in the same project and something
  the writer can read refers to it already, or if the writer uploaded it and
  puts its id into the text with this very change. Pass `sync_refs` what the
  text said `before`, and for a restored version that version too: an id in
  there may be someone else's attempt to publish the file. The same goes for an
  id that an earlier version of the page mentions. So knowing an id gives
  no access and keeps nothing, whoever saves the text next. Two cases look like
  the uploader's own link: they create a new text from one with such an id, or
  save an issue or comment from before someone removed it. A file that
  was in use once (`was_used`) is exempt: its uploader's save brings it back.
- Queries on `attachments` and `attachment_refs` find their rows by an index. An
  `OR` over two owner tables, or over a file and an owner, reads all rows: use
  two lookups. `nothing_reads_the_files_of_other_texts` counts them.
- What a page names without referring to it is noted in `attachment_mentions`.
  When the page moves to the project of such a file, it becomes a reference if
  the person who moves it can read the file through another one.
- A new kind of owner needs a variant of `attachments::Owner`, a branch in
  `live_ref!`, the `attachment_refs_owned_delete` trigger on its table
  (migrations 0903 and 1004) and calls to `sync_refs`.
- The bytes belong to an `attachment_contents` row, which goes with the last
  file that has it. Copying a file shares the content.
- A page that moves to another project takes along the files that only it and
  what moves with it use. The others are copied, and its texts and versions name
  the copies (`attachments::moves`). That raises the version of a page whose
  text changed: the current version gets the new number, so its history skips
  one. A move that would search more than 32 MiB of text for ids is refused
  (409 `move_too_large`).
- A trigger that uses its transition table for thousands of rows copies the ids
  to an array first (`attachment_refs_delete_owned`). PostgreSQL does not know
  the size of the table, and may compare every row with every other.
- Uploads and downloads hold one chunk in memory, and neither a transaction nor
  a connection while the client sends or receives. An upload reserves its space
  in the project first, so the quota holds for parallel uploads.
- The type comes from the first bytes, never from the name or a header. The
  server unpacks a file only to make its preview (see Previews). Only PNG, JPEG, GIF, WebP and AVIF
  are sent `inline`, and everything has `nosniff` and a `sandbox` policy.
- File names are personal data: sealed, and never logged or audited. Finding
  and erasing an address does not cover them (see "Known gaps").
- An upload is refused if the uploader's files in the project that no text ever
  used would then take more than 10 times the largest file. A file that was used
  once never counts again (`was_used`), so nobody can block another person by
  editing a text. People can list their own unused files, and project
  administrators everyone's, without names. Administrators can delete them, but
  not read them.

**Previews** (`attachments::previews`) are always PDF. A PDF is its own preview;
office documents are converted if there is a converter
([operations.md](operations.md#office-previews)).
- `crate::converter` is the seam. Nothing else knows Gotenberg. It takes bytes
  and gives a PDF or one of six failures. It sends the document under a fixed
  name, and no name, address or credential. What comes back is untrusted: its
  size is counted while it arrives, and it must begin like a PDF. The
  viewer treats it like any other untrusted PDF.
- **Allow what is known; never look for what is bad.** LibreOffice chooses its
  importer by the content, so `converter::Document::new` makes a new package from
  a docx, pptx, odt or odp. It follows the relations from the root through a
  table of known parts (`ooxml.rs`), or takes a fixed list of members (`odf.rs`),
  under names and types of its own. XML is parsed and written again (`xml.rs`),
  so that LibreOffice cannot read it in another way than we did. Only elements
  in a list may name another part, and only one of the right kind. To support
  something new, add it to these tables, and a test to `tests/documents.rs`.
- All other formats cannot be treated so. They are sent as they are, and only if
  `unsafe_previews_enabled` is on. The detected type decides that
  (`converter::safety`), before anything is read.
- This runs in the server itself. So no part or picture is ever held in
  memory: it goes from the unpacker through the parser into the packer.
  `zip::Budget` counts what is read, what is written and what has to be kept
  (`keep`), and the time. Whatever collects something for each element,
  relation or member must ask it. `tests/converter_memory.rs` measures the peak.
  The work runs on a blocking thread.
- A name is looked up once by its namespace. After that only our own prefix is
  used, also for writing, so a document cannot say one thing to us and another
  to LibreOffice. `Rules::address` checks each attribute that names something
  again, as it is written.
- The rows of `attachment_previews` are the queue, by content: a file and its
  copies are converted once. `claim` gives out as many as the converter can do,
  for all pods, and takes the person whose last conversion is longest ago first.
  A claim has a token and a lease, so a late worker cannot overwrite anything.
- A document that cannot be converted is a state of its row, not a failed job.
- The state is asked for with GET, which starts nothing, and conversions with
  POST. Times are compared by the database, never with the clock of a pod.
- Previews are derived data: not audited, not in the quota, not in exports.

**Realtime**
- Server: publish an `Event { topic, kind, data }` with
  `state.events.publish(&mut *tx, &event)`. Topics are `project:<id>`,
  `issue:<id>`, `page:<id>`, `attachment:<id>` (the state of its preview) and
  `user:<id>`. Keep `data` small (ids and changed fields);
  the UI fetches again what it needs. Issue, comment and page events carry
  `actor_id` (who made the change). Never put the title of a page in one.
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

**Project access in SQL**: the SQL function `project_role_of(user_id, project_id)`
(migration 0301) returns `admin`, `member`, `viewer` or NULL. `auth::authz` and
every query that filters by visibility use it, so the rule lives in one place.
A query that shows ticket content of several projects uses `ticket_role_of`
instead (migration 1000): the same role, but NULL while the tickets are off.
`page_role_of` is the same for pages, for such a query to use; none does yet.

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
entry. `@mentions` stay plain Markdown text. The server and UI parsers share
the test vectors in `crates/oxidocket/tests/fixtures/mentions.json`.

**Pages** (`crate::pages`; the module docs have the details)
- A page is found by its short id. The slugs in its address are for people and
  change with the title, so never store an address: store the id and build the
  address with `pages::paths`. The server and the UI share the test vectors in
  `crates/oxidocket/tests/fixtures/page_paths.json`.
- `pages::store::save_text` writes every title and body. Put what is derived
  from the text of a page there.
- Moving a page to another project takes the project admin role in the old one
  and member in the new one. Pages below it that are in the trash stay behind.
  Its files go along or are copied (see Attachments).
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
  total; never the text, and the lookup itself is audited);
  `POST /api/v1/admin/pi/erase` deletes every stored value of that address by
  blind index. This is crypto-shredding: the encrypted value is deleted, so
  the references that remain read `[removed]`. Both also cover the
  invitations sent to the address (found by `invitations.email_bidx`, in any
  state): `find` counts them and `erase` deletes them, reported as
  `invitations`. Erase returns the counts, is idempotent, and audits the counts
  and the kind, never the address. For aliases (`match: exact` versus `match: alias`, and `include_aliases`), see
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
  see references, not addresses). A fragment of an address (`ada@exa`,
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
  - Names and contents of attachments are sealed, but not searched: `find` and
    `erase` do not cover them, and report the number of attachments as
    `attachments_not_searched`. An administrator deletes the file instead (see
    [operations.md](operations.md#free-text-and-erasure)).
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
- **Files in a text** live in `ui/src/files/`. `lib/markdown.js` writes a
  plain link for each file; `fileViews.svelte.js` adds the size and the
  preview to it, in the reading view and in the editor. Whatever fails, that
  link stays, with a short message. Only `preview.js` knows the preview
  endpoints. A document someone reads stays open when the text around it is
  drawn again.
- **PDFs are drawn by PDF.js** (`files/pdfDocument.js`), which is loaded when a
  preview comes near the view; import it only dynamically. A document is
  untrusted, also one that our converter made:
  - The CSP stays as it is: no WebAssembly, no eval, a worker from our own
    address. PDF.js has JavaScript versions of its decoders. `ui/vite-pdfjs.js`
    copies them, its fonts, its character maps and all their licenses next to
    our own files.
  - Scripts, forms and XFA are off. Do not use PDF.js's own viewer, which
    brings them back. Links go through `safeHref`, only to `http(s)` and
    `mailto`, and only when the reader clicks them.
  - Each document has two workers of its own: one reads it, one draws it
    (`pdfReader.worker.js`, `pdfPainter.worker.js`). A page can take minutes to
    draw, however small the file is, so nothing is ever drawn in the page
    itself. A browser that cannot draw in a worker shows the card.
  - A page may take 30 seconds. Then it is shown as far as it is drawn, with a
    note. The limit counts real time and is also checked for each message from
    the workers, because a document can keep timers from running
    (`patience.js`). A worker that does not answer after that is ended.
  - The worker waits for the browser to finish drawing before it goes on
    (`pace.js`). Without that, WebKit can freeze the page for 15 seconds.
  - At most two pages are drawn at once in all documents, and one on a phone.
    Only one of them may be costly (`drawQueue.js`): two slow each other and
    the whole tab down much more than twice. The other one gives up its place
    when it turns out to be costly, and is drawn again later, so a plain page
    does not wait until all costly ones are done.
    At most four documents are open, two on a phone; those out of view make
    room (`openDocuments.js`). At most 8 pages of a document exist at a time
    and at most 1000 are shown.
  - Each page has budgets of its own, counted where the costs arise, and a
    document draws one page at a time, so no page pays for another. A page
    that goes over ends there, with a note and the download link.
    - Reading (`readerBudget.js`): 1,000,000 orders to draw, 32 MB of points
      in paths, 64 megapixels of images. Many images on a page are made
      smaller, and large ones are unpacked one after the other. PDF.js cannot
      do that, and leaves out one that is too large without a word:
      `ui/vite-pdfjs.js` changes two places in it, and the build fails when
      one of them is gone.
    - Drawing (`pace.js`): each order has a price, the microseconds that it
      takes WebKit. One order may cost 250 ms, since nothing can interrupt it,
      and all dashed lines of a page 5 seconds. What does not fit is left out.
      A page without the permit may cost 100 ms. The worker waits for the
      browser at the latest when 250 ms are owed, and sooner on a slow computer.
      After a wait of more than 40 ms, it rests for an eighth of that time: to show a
      frame, the tab needs many short turns, and between orders that follow
      each other closely it gets only one. Only dashes finer than a pixel of
      the screen are drawn as something else: a solid line, lighter by what the
      gaps leave free. The prices were measured in WebKit on a Mac, on a canvas
      of 1130 by 1460 pixels, with one input large and the others small:

      | Input | Price in `pace.js` | Example | Priced | Measured |
      | --- | --- | --- | --- | --- |
      | corners of a stroke | 0.25 µs each | 100,000 | 31 ms | 31 ms |
      | lines across the page | 4.5 µs each | 25,000 | 134 ms | 130 ms |
      | the same, curved | 2.6 times | 13,000 | 159 ms | 163 ms |
      | the same, wide | once more per 300 pixels | 100 points | 203 ms | 183 ms |
      | corners of an area | 0.08 µs each | 100,000 boxes | 101 ms | 42 ms |
      | edges of an area or a clip | 0.0425 µs times their number squared | 1,240 | 65 ms | 66 ms |
      | the same, curved | 1.7 times as many | 650 curves | 52 ms | 55 ms |
      | a clip with more corners than a box | 0.0008 µs per pixel of the page | 20 curves | 1.4 ms | 1.1 ms |
      | dashes on lines | 0.75 µs each, once more per 100 pixels of width | 280,000 | 212 ms | 205 ms |
      | dashes on curves | 8 times | 27,000 | 161 ms | 166 ms |
      | lengths in the pattern | half as many dashes for each period; none above 1,000 | 1,000 | 212 ms | 125 ms |
      | tiles of a pattern | 0.07 µs each | 410,000 | 29 ms | 34 ms |
      | pixels of an image | 0.0008 µs each | 16 megapixels | 13 ms | 15 ms |

      On a larger canvas, lines and edges that cross it cost more, in
      proportion to its diagonal: 2.2 to 2.8 times as much was measured on 16.8
      megapixels, and 3.2 times is charged. Each clip is charged 50 µs more
      than was measured for one, because 100,000 of them inside each other in
      two documents stopped the frames for 1.4 seconds.

      Letters, single lines and boxes, gradients, groups and blending took
      less than 0.1 ms each, a group with transparency 1 ms, and a soft mask
      0.3 ms, so they have no price. A plain document beside one, two or three
      documents with 20 to 100 of the most expensive orders: no frame took
      longer than 0.9 seconds, also zoomed in, and its first page was there
      after 3.2 seconds at most. Not measured: other computers, Safari itself.
      To measure again, add up how long `getImageData` takes in `catchUp`.
    - Any number in a PDF can be zero, negative, enormous or infinite, and a
      browser may count up to it. So each is brought into a range in which the
      picture stays the same (where a dashed line begins, the length of a
      dash), or is left out with the note (letters 10,000 times larger than
      their font), and what cannot be compared with a limit is over it. When
      you let another number through to the canvas, try 0, 1e38 and infinity in
      WebKit first.
    - Text (`pdfDocument.js`): 200,000 characters in 20,000 pieces, laid out in
      portions. What is beyond cannot be selected or found by the search.
  - Not everything can be counted cheaply. What a gradient, a pattern or a
    blend costs depends on the browser and its graphics processor. For these
    there is only the time limit, and waiting for the browser after some
    orders. A page of large meshes shows only a note after 30 seconds. One
    such order that takes seconds can still stop the page for that long.
    Unpacking one very large image takes several hundred megabytes.
  - Memory, measured in WebKit on a Mac: a page with 40 images of 16 megapixels
    takes 2 to 3 GB for a moment, and the worst file we know (40 images of 100
    megapixels, 500 KB in all) 4 GB. After 30 seconds it is 0.1 and 1.4 GB. We
    did not try that on a computer with 8 GB. WebKit does not say how much
    memory there is. Chromium does, but a smaller limit would leave out large
    scans that work today, so there is none.
  - The budgets read messages of PDF.js that are no public interface.
    `readerBudget.test.js` runs the real PDF.js and fails when they change.
    Each limit has a test that fails without it.
  - A converted preview can lack things that the file shows, such as charts.
    The server knows (`incomplete`), and the viewer says so above the pages.
  - The file is loaded in parts (`Range`), through `lib/api.js`.
  - A new version of PDF.js needs a look at its changes, and the PDFs with JPEG
    2000, PostScript functions and fonts that are not embedded in a real
    browser: the unit tests cannot draw.
- **Tables in the reading view** can be sorted and filtered by every reader
  (`ui/src/tables/`). The controls are built after sanitizing, by our code
  only, and loaded for texts that have a table. Rows that are filtered out
  leave the document, so copying and printing give what is shown. A reader's
  choice is never written to the text: it stays through live changes and
  belongs to the browser's history entry, so Back and a reload keep it and a
  new visit starts in the author's order. The entry holds only a random name;
  the words are kept for the person like a draft (`keepForPerson` in
  `lib/drafts.js`) and go when they sign out. `lib/cellValues.js` reads
  numbers and dates, a whole column at a time and without the reader's
  language, and the author's order of words follows one fixed collation: it
  must be the same for everyone. Where a point can mean two things (`1.234`),
  it divides thousands in amounts of money and is a decimal mark in all else.
  One value that can only be read one way (`1.234,0`, or `1.234.567`) settles
  it for the whole column. Authors can correct in the table menu whether a
  column holds text, numbers or dates.
- **Rendering cleans first and checks last.** Characters that turn text around
  (bidi controls) are removed before Markdown is read, and again from the words
  and addresses once references such as `&#x202e;` are decoded. An address is
  judged as it will stand in the page, and the last step of `renderMarkdown`
  checks every `href` and `src` in the result. Nothing may change the HTML
  after that. `lib/addresses.test.js` holds this for random addresses, in the
  reading view and in the editor; a new place for an address goes into its
  generator. The host of a remote image stands in a `<bdi>`, apart from the
  name.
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
