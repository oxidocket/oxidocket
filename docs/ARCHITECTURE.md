# OxiDocket Architecture

OxiDocket is an API-first project manager (issues, workflows, boards, sprints,
search), written in Rust (axum + sqlx), with PostgreSQL as its only required
dependency. It is packaged as one stateless container that scales horizontally
on Kubernetes. The web UI (Svelte 5, plain JavaScript) is a client of the
public API and has no private back door.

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
   Any pod can serve any request; SIGTERM drains gracefully.
3. **Security first.** Argon2id passwords. Tokens are stored as SHA-256 only.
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
5. **Supply-chain hygiene.** Every crate and npm package must be at least 7
   days old (`ruby scripts/age_gate.rb`). Install npm packages with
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
    coord/               events (LISTEN/NOTIFY fan-out), jobs (SKIP LOCKED queue), locks
    api/                 one module per feature; api/mod.rs merges their routers
    mcp/                 the MCP server at /mcp (docs/mcp.md): tools call the REST handlers in-process
  tests/common/mod.rs    TestApp harness (real router + fresh DB per test)
ui/                      Svelte 5 + Vite SPA (JavaScript), built to ui/dist
deploy/                  Containerfile, Kubernetes manifests / Helm chart
scripts/                 check.rb (quality gate), age_gate.rb, spdx.rb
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
  anonymous callers. `admin: AdminUser` requires an administrator; such
  handlers add `extensions(("x-oxidocket-admin" = json!(true)))` to their
  `#[utoipa::path]` so clients can tell (`tests/admin_marker.rs` fails on drift).
- API keys and MCP: a key may also carry `mcp_grants` (what an agent may do on
  `/mcp`, see `docs/mcp.md`), independent of its REST scopes. Never add
  business logic to `crate::mcp`: a tool names a route from the table in
  `auth::grants` and the REST handler decides. A key with grants and no scopes
  is stored with the scope `mcp` and is refused on every REST route.
- Project access: `auth::authz::require_project_role(&db, &user, project_id, ProjectRole::Member)`.
  Use `Viewer` for reads, `Member` for issue edits, and `Admin` for project
  settings.
- Switched accounts: tabs of one browser share the session cookie, so a tab
  can be showing a user the cookie no longer belongs to. The UI sends
  `X-Oxidocket-User: <shown user id>` on unsafe requests; with a session
  credential, a different value is refused with 409 `identity_changed`
  (nothing is done) and the UI offers to reload as the new user. Requests
  without the header and API tokens are unaffected.

**Database**
- Use runtime-checked queries (`sqlx::query_as::<_, T>("...")` with
  `#[derive(sqlx::FromRow)]`). Do not use the compile-time `query!` macros;
  builds must not need a live database.
- Multi-statement changes go in one transaction. Audit entries and
  `events.publish` go in the same transaction.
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

**Personal data**: anything that identifies a person (username, display name,
avatar URL, email address, SSO identity, a session's address and user agent)
is sealed by the application before it is written (`users::sealed`, bound to
its row) and found through a blind index where it must be (`users::name`,
`users::email`). Never add a plaintext column for it, never `lower()` or
`ILIKE` such a value in SQL, and never log it. Read a person as a `UserRef`
through `users::user_ref` (select the `*_ct` columns with `user_ref_columns!`;
the key comes from `state.config.secret_key`); match or order by name through
the per-pod directory (`state.people()`, `users::directory`; a write that changes
names announces the users it touched with `directory::announce_users` in its
transaction and calls `state.directory.changed_users` after commit, so pods
update those entries instead of rescanning); record people in
audit entries, jobs and history by id, or seal the value (`audit::seal_fields`,
`sealed_json`). Every text/jsonb/bytea column is classified in `src/pii.rs`, and
a test fails for an unclassified one.

**Free text** (summaries, descriptions, comments, history values, project
descriptions, sprint goals, saved filters, board scopes, token names) goes
through `crate::pi`: write it with `pi::tokenise` (or `tokenise_in_place`,
`tokenise_json`, `tokenise_new_batch` for imports), read it by collecting every
text of a response in a `pi::Batch` and resolving it with one query, and use
`pi::redact` for diagnostics and audit copies that must carry no address. A new
free-text column must be classified `Tokenised` (or `Redacted`/`Rejected`) in
`src/pii.rs`, its owner table needs the `pi_owned_delete` trigger (migration
0902), and its search needs an owner in `pi::search`. Never store or return
the stored form of a tokenised text (it holds references, not the original),
and never `ILIKE` it for an address.

**Realtime**: publish an `Event { topic, kind, data }` with
`state.events.publish(&mut *tx, &event)`. Topics are `project:<id>`,
`issue:<id>` and `user:<id>`. Keep `data` small (ids and changed fields); the
UI refetches what it needs. Issue and comment events carry `actor_id` (who
made the change). To announce one change on several topics, publish
`event.on_topic(other)` copies: events sharing an `id` must be identical
apart from `topic` (clients dedupe on `id`). The SSE endpoint must check that the subscriber
can see each topic. Delivery on a pod is routed by topic
(`Events::subscribe_topics`): each subscriber has its own bounded buffer, so a
burst on other topics never makes it lag. In the UI, follow topics through the shared hub in
`ui/src/state/live.svelte.js` (one stream per tab, reconnects with backoff,
`resync` after gaps); keep issues in the shared store
(`ui/src/state/issues.svelte.js`) so edits show on every screen, and use
`lib/issueList.js` for filtered, live issue lists.

**Project access in SQL**: the SQL function `project_role_of(user_id, project_id)`
(migration 0301) returns `admin`, `member`, `viewer` or NULL. `auth::authz` and
every query that filters by visibility use it, so the rule lives in one place.

**Ranks**: orderable things (issues; boards later) use `work::rank`:
fixed-width base-36 strings that sort with plain string comparison. Implement
`rank::RankStore` for your table and call `rank::place`: it puts an item next
to an anchor and, when the gap is full, respaces only a small window around it.
Publish the returned changes (other than the moved item) as a `*.reranked`
event listing `{id, rank}` so clients patch them in place.

**Notifications**: issue and comment writes call `notifications::issue_changed`
(and friends) in their transaction, which only enqueues a `notifications.fanout`
job; the job decides who is told (mentions, the new assignee, watchers), never
the actor, only people who can see the project, and pushes
`notification.created` on `user:<id>`, folding every event by the same actor
on an issue into one unread entry. `@mentions` stay plain Markdown text; the
server and UI parsers share the vectors in
`crates/oxidocket/tests/fixtures/mentions.json`.

**Background work**: register a handler in `app::job_registry()` and enqueue it
with `coord::jobs::enqueue(&mut *tx, "kind", payload, Some(user.id))`. Clients
poll `GET /api/v1/jobs/{id}` for `progress` and `result`. Handlers must be
idempotent because they are retried with backoff.

**Testing (TDD)**: write the failing test first. API tests use
`tests/common::TestApp` through the full router with `#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]`,
so every test gets its own throwaway database. Cover permissions
(outsider, viewer, member, admin), validation errors and the happy path.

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


## Personal information in free text (data protection impact)

People paste email addresses into issue descriptions, comments and other free
text. The product rule is that personal information is encrypted by the
application at rest, so free text is **tokenised**: `crate::pi` finds the
addresses when text is saved and stores each in `pi_values`, sealed, with a
reference in its place; reads interpolate the references back.

- **What is detected.** Email addresses, in prose, Markdown links and `mailto:`
  links, inline code, fenced code, quoted headers (`From: Ada <ada@x.org>`),
  with Unicode local parts and internationalised domains. Not detected:
  `user@host` (no dot), `pkg@1.0.2` and `pkg@1.0.0-beta` (the last label must be
  letters), `@scope/pkg`, obfuscated forms (`ada at example dot com`), full-width
  `@`, and addresses split by formatting. A service address such as
  `git@github.com:org/repo.git` **is** tokenised (it cannot be told from a
  person's, and a shared mailbox is personal data too). Other kinds (phone numbers,
  IBANs, national ids, IP addresses) are one more entry in `pi::detect::DETECTORS`;
  the schema stores a `kind` and needs no change. Detection scans linearly
  (no backtracking engine) and is bounded per candidate. It clamps rather than
  skips: an over-long local part keeps its last 64 characters, leading dots or
  dashes are dropped, a domain keeps the labels that are well formed, and
  letters and digits of any script count, combining marks included (Devanagari,
  Thai, accents written as separate characters); symbols, emoji and
  punctuation end an address (`📧ada@example.com` is `ada@example.com`).
  Invisible characters (zero-width space and joiners, the soft hyphen, bidi
  marks, variation selectors) do not hide an address: it is found as if they
  were not there, stored with them, and its blind index ignores them. One text
  may hold at most 500 addresses, every occurrence counted (422 on its field
  above that: each reference is 102 bytes). An address captured together with
  a word glued to it is stored whole and also known by the address it really
  holds (`pi_value_aliases`, a side table with a btree index). `find` and
  search match that address (`find` marks those places `match: alias`); `erase`
  deletes them only with `include_aliases: true` (a default erase reports how
  many it left in `aliases_kept`), because the alias may be another person's
  address. The forms: a word glued after a dot (`ada@example.com.Thanks`,
  `.thanks`, `.THANKS`: five letters or more, or capitalised after a lower-case
  label); a word in another script glued behind the domain
  (`ada@example.comです`); and a Latin local part glued behind a word in a
  script written without spaces between words (Han, Hiragana, Katakana,
  Hangul, Thai, Lao, Khmer, Myanmar: `連絡先はada@example.com`,
  `请ada@example.com`; at least two characters of tail, so `中x@` is not `x@`,
  and never for Latin, Greek or Cyrillic names: `Σam@`, `Яna@`, `ünal@` have
  no alias). What remains, found and erased only as the longer text: a glued
  word of up to four letters after a dot (`.then`, `.ok`: it reads as a
  top-level domain); a lower-case word glued without a dot
  (`ada@example.comthanks`), read as part of the domain; an accented Latin
  letter glued before the address (`éada@example.com`: it reads as a name);
  a real address with a long top-level domain (`ada@mail.example.technology`)
  also reads as `ada@mail.example` (an alias, so only a deliberate
  `include_aliases` erase takes it); and a word in a script written with spaces
  glued before the local part (`спросиada@example.com`, Devanagari, Arabic).
  Kept false positives, which round trip and cost nothing: `logo@2x.png`,
  `pkg@1.0.0-rc.next`, the `p@host` of `https://u:p@host`.
- **Purpose and minimisation.** The addresses are kept only so that the text a
  person wrote reads as they wrote it, and so that an exact address can be
  searched (blind index) and erased. Nothing else reads them: no list of
  addresses exists, the log and diagnostics carry `[email]` instead
  (`pi::redact`), and audit copies of a title are redacted, not tokenised.
- **How it is stored.** `pi_values(id, kind, owner_table, owner_id,
  owner_column, value_ct, value_bidx, project_id)`. `value_ct` is the original
  spelling sealed with the instance key; its associated data names the value's
  id, its kind and its owner, so a ciphertext moved to another row, or a row
  pointed at another owner, does not open. `value_bidx` is an HMAC of the
  normalised address (the same normalisation as `users::email`) under its own
  context. A reference is a private-use delimiter pair around the 32 hex digits
  of the id written as private-use characters: no letters or digits, so it
  never collides with Markdown and text search never matches inside one. Every
  private-use opener in incoming text is doubled, so **a client cannot forge a
  reference**; interpolation additionally resolves a reference only for the
  owner it was written for, so a reference copied to another row or column
  reads `[removed]`.
- **Ownership and retention.** Each row and column owns its values. Editing
  reuses the rows of addresses it keeps and deletes those it drops, under an
  advisory lock per owner column, so concurrent edits leave no orphans. An
  edit locks the owner row (comment, saved filter, project, issue, board,
  sprint) before it touches the values, the order a delete uses, so an edit
  racing a delete never deadlocks.
  Deleting an owner (an issue, comment, project, sprint, board, filter, token,
  or anything that cascades to them) deletes its values; so does revoking a
  token (a revoked token is never shown again): a statement-level
  trigger per owner table (migration 0902). History rows own their own values,
  so history keeps what was written until the issue is deleted.
- **Erasure (right to be forgotten).** `POST /api/v1/admin/pi/find` lists where
  an address is written (the first 500 owners, project and issue key, and the
  total; never the text, and the lookup itself is audited);
  `POST /api/v1/admin/pi/erase` deletes every stored value of that address by
  blind index (crypto-shredding: the references stay and read `[removed]`),
  returns the count, is idempotent, and audits the counts and the kind, never
  the address. `find` says per place whether the text holds the address
  (`match: exact`) or only reads as it (`alias`: a word glued to it, which may
  be a different person's address); `erase` deletes the exact ones and, with
  `include_aliases: true`, the aliases too, and reports the aliases it left. Board views include the count of a project's values in their
  `ETag`, so cached views do not outlive an erasure.
- **Read surfaces.** REST (issues, comments, activity, links, notifications,
  boards and cards, sprints, projects, filters, tokens, search, suggestions,
  recent issues), MCP tools (they call the REST handlers), exports (archives
  carry the text as written and import tokenises it again, so
  export, import, export is byte for byte the same) and the web UI all show the
  original text to anyone who may read the text. There is no raw-form option and
  no masking.
- **Search.** `text ~`, `summary ~`, `description ~`, `comment ~`, quick search
  and the issue list `q` find an address typed whole (any case) through the
  blind index; the rest of the text is searched as before (the trigram indexes
  see references, not addresses). A fragment of an address (`ada@exa`,
  `example.com`) finds nothing. Saved filters and boards keep an address
  literal in their query: it is interpolated before the OQL parser sees it.
  Each row is looked up through the owner index of `pi_values`, so what a
  search costs does not depend on how many values of the address exist,
  including in projects the caller cannot see (a join of the hits to the rows
  did, and timed out under the generic plans a restricted caller runs).
- **Names and sort keys.** A saved filter's name is unique per owner through
  a keyed index of the lower-cased name (`name_bidx`, migration 0603), so a
  name holding an address behaves like any other; lists order by `name_sort`
  (the name with addresses redacted). `ORDER BY summary` sorts the summary with
  references replaced by `[email]`. Page cursors therefore never hold a
  reference or an address.
- **Known gaps.** Usernames in `@mentions` are plain text (not tokenised);
  obfuscated addresses and other kinds are not detected; the glued forms listed
  above that cannot be told apart from a domain; `name_bidx` (a keyed hash of a
  saved filter's whole name, which may include an address) is not rewritten by
  an erasure, it goes with the filter and identifies nothing without the key
  and the exact name; key rotation (the key is never changed) and a per-user
  audit view are separate items.

## UI

- Svelte 5 (runes) with plain JavaScript and JSDoc types, built with Vite.
  There is no CSS framework: the design tokens are CSS custom properties.
- **Dark theme by default** ("light attracts bugs"). Light theme is
  selectable, saved in the user's preferences, and follows
  `prefers-color-scheme` only when set to "system". Accent colour is green.
- The UI must be keyboard-first: a command palette (`Ctrl/⌘-K`),
  single-key shortcuts and focus-visible styling. It should feel fast through
  optimistic updates and live updates over SSE, and meet WCAG AA contrast in
  both themes.
- Boards live in `ui/src/boards/` (screens) and `ui/src/lib/board/`
  (framework-free, tested logic: the board model, the live store, keyboard
  drag, backlog, column editor). Drag and drop (pointer and keyboard) is
  shared through `boards/dragSurface.svelte.js`. Charts are hand-drawn SVG
  (`boards/charts/`, `lib/charts/`) using the `--viz-1..8` series tokens,
  which are validated for colour-vision deficiency in both themes; every
  chart has a table view. The issue side panel is `issues/IssuePanel.svelte`.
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

```sh
export OXIDOCKET_DATABASE_URL=postgres://oxidocket:oxidocket@localhost/oxidocket
export OXIDOCKET_SECRET_KEY="$(cat ~/.config/oxidocket/dev-secret-key)"   # required; see README "Keep the secret key"
export OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD='change-me-please'   # first run only
export OXIDOCKET_LOG_FORMAT=pretty OXIDOCKET_UI_DIR=ui/dist
cargo run -- serve
```
