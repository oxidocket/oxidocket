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
   scripts, in which only named policies turn strings into HTML ("Trusted Types"
   in the section on the UI). Private projects return 404 to outsiders. Every privileged change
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
    attachments/         files in a project: upload, references, access, previews, cleanup (see Attachments)
    converter/           office documents to PDF through Gotenberg: the only place that talks to it
    chunks.rs            sealed 1 MiB chunks of large content (archives, attachments)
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
scripts/                 check.rb (quality gate), age_gate.rb, spdx.rb, hash_api_key.rb,
                         clean_builds.rb (build folders of deleted worktrees)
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
  `T`. Give `T` `#[serde(deny_unknown_fields)]`, so that a misspelled field is a 422 and not
  ignored (`tests/unknown_fields.rs`). Never read a body into a `Value` first: small values take
  about 100 times the memory of their text. The limit is `app::MAX_BODY_BYTES`; a route with longer texts gets a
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
  their order), takes `search::guard::Turns::acquire_project` before its transaction, through
  `connections::Slot::after`, so that it has no slot while it waits.
  See [What a request can keep in memory](#what-a-request-can-keep-in-memory).
- Partial updates use `PATCH` with every field optional. Use
  `Option<Option<T>>` (with `#[serde(default, deserialize_with = "crate::api::serde_util::double_option")]`)
  only where clearing a value to null is meaningful.
- Each handler has a `///` doc comment (it becomes the OpenAPI summary), a
  `tag`, and a camelCase `operation_id` such as `listProjects` or `createIssue`.
- Each `ToSchema` type needs a schema name of its own: the document silently keeps only one of two
  types with the same name. Rename one with `#[schema(as = CheckStatus)]`.
  `schema_names_belong_to_one_type` in `tests/foundation.rs` checks this.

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
  for its issues, and `pages::access` for its pages. Use `Viewer` for reads, `Member` for edits, and `Admin` for
  project settings.
- Areas: a project has issues, pages or both (`tickets_enabled`,
  `pages_enabled`). An area that is off is hidden and kept. Someone who can see
  the project gets 404 `tickets_disabled` or `pages_disabled`; everyone else
  gets the ordinary 404. Lists, searches and notifications leave its content
  out. Exports include it. `tests/project_areas.rs` calls every operation with
  an issue tag, so a new one is covered without being listed. `tests/pages.rs`
  fails if an operation tagged `pages` is missing from its table of roles.
- People who are not signed on: `crate::public` and its routes under `/public` are all they
  can read ([what that is](public-access.md)). A visitor has no role, so never let one into a
  handler for people, and do not ask `project_role_of` about one. SQL decides with
  `tickets_are_public` or `pages_are_public` in the statement that reads. The answers have
  types of their own, without a person or the id of one; texts go through `pi::hide`, files
  through `attachments::public_ref!`. A handler there takes a `Visitor`, which has a place
  for it. `tests/public_access.rs` calls every operation without credentials.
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
- Read what the answer to a change needs in its transaction too, before the commit. If it
  needed a connection after that and got none, the client would get `503` for a change that
  was saved, and send it again. `tests/saved_then_busy.rs` checks this: add new changes there.
  Take what may need a connection of its own (`settings::current`) before the transaction.
- **Lock order.** A transaction that locks several of these takes them in this
  order:
  1. the settings row;
  2. people: the person it changes and, if it needs them, the active
     administrators, in one statement by id (`guards::lock_admins`);
  3. that person's sessions (by id);
  4. `api_tokens` rows (by id). A new row that refers to a token locks it too, so
     insert several in the order of the token ids;
  5. project rows (by id: `work::lock_project`);
  6. their content: boards and sprints, then issues, comments and pages;
  7. the files that the content refers to: `attachments` rows (by id), their
     `attachment_refs`, `attachment_contents` (by id), their `attachment_previews`
     (by content), and `attachment_usage` (by project);
  8. `space_names`;
  9. `notification_areas` (by person, project and area);
  10. `notifications` (by id).

  One exception: a move of pages to another project locks the files before the
  pages. It holds both projects, and whoever has a page and waits for a file
  holds its project too. `page_text_usage` has no place in the order, because only
  whoever holds the project changes it. Nor have `pi_values`: only whoever holds
  what a value belongs to writes it. There the exception is an erasure, which
  deletes values everywhere: beside the deletion of something with many of them it
  can end in a deadlock, and has to be tried again.
- Every write to a page holds its project's lock, and a move to another project
  holds both. `pages::access::begin` takes them and checks access again under them.
  `work::access::begin` does the same for members and for the deletion of a file.
- **The space counter of a project** (`attachment_usage`): a transaction that has
  one never waits for a project, an issue, a comment or a file, so `project_id` is
  no foreign key there: migration 0903 says why. Copy that shape for other counters.
- **References to attachments.** Whatever adds or removes `attachment_refs` rows
  first locks the files they point to, by id, `FOR KEY SHARE`. A transaction that
  does so for several texts locks all of their files at once, before the first:
  `attachments::lock_files` (a page save that prunes, a bulk edit) and
  `notifications::before_delete` (a deletion of pages with their versions, or of a
  issue with its comments). `sync_refs` does it for one text, and so does the
  `attachment_refs_owned_delete` trigger. Only an import does not need it
  (`attachments::import::refer`): it refers to files that it made itself, in the
  same transaction. A deletion of a file locks it
  `FOR UPDATE`, so once it has the file nobody else holds a reference to it, and it
  never waits for one. It takes one file at a time; a project's deletion takes all
  of its files by id (`attachments_lock` trigger), and a move those of the moved
  pages. Whoever waited for a file checks that it is still in its project. A
  person's deletion of a file holds the project's lock before the file.
  `tests/attachment_locks.rs` checks this.
- Lock people with `FOR NO KEY UPDATE`, never `FOR UPDATE`. `FOR UPDATE` also
  waits for everyone who only refers to a person, such as an audit entry or an
  import, which can take minutes. With `FOR NO KEY UPDATE` a reference to a
  person never waits, so it has no place in the order. `tests/lock_order.rs`
  checks both rules.
- **An import** of an instance locks the settings first and holds them until it
  ends, which can take minutes. Requests that need them give up soon
  (`settings::hold`). It writes them last, because that can lock everyone's
  `notification_areas`. It also holds what it wrote: new rows with their unique
  values (usernames, which are also `space_names`, email addresses, project keys,
  names of providers and filters, who owns which space), people's notification
  settings, and references to people. Whoever holds areas must not wait for any of
  these: a name is taken before, and the other unique values are checked before a
  trigger locks areas.
  The names of its spaces are not in order: it takes each together with the owner's
  place, space after space, and then goes on to rows that nobody else sees yet.
  Whoever creates, renames or gives away a space beside it waits for a name only half
  a second (`spaces::names::Wait`), so that cannot end in a deadlock. Another import
  can, and then the job of one of them tries again.
- **Whatever changes who can see something locks the project first**: its
  settings, members, sharing and owner. A trigger then marks the notifications
  that come into view, which locks rows of many people (migration 1005). The
  settings row and a person's row do the same for what is changed there, so
  change them after everything else that locks people, tokens or projects.
- A foreign key with `ON DELETE CASCADE` or `SET NULL` locks rows in any order.
  Before you delete a page, an issue or a comment, call
  `notifications::before_delete`: it locks them, then their files, and then their
  notifications, each by id. Nothing deletes people, projects or `space_access`
  yet; what does so one day needs the same. To delete a project, edits and
  deletions of issues and comments must also lock the project before the issue,
  which not all of them do today.
- Never lock a project `FOR UPDATE` either, and keep unique indexes on
  `projects` and `users` partial, unless the column never changes: otherwise
  a change of it waits for all references, and they for it.
- A reader's look at the inbox locks as well (`notification_areas_hold`), but
  never waits. A deadlock is not tried again in a request, only in a job: there
  is no one place that begins all transactions.
- A job that needs a lock which others can hold for long limits its wait
  (`db::wait_for_locks`) and returns `jobs::Busy`. It then goes back to the queue
  instead of keeping a worker, and that does not count as an attempt.
- **No joins for thousands of rows.** After an import, or after a large deletion,
  PostgreSQL thinks for a minute or longer that the tables are almost empty. For a
  join it then compares every row with every other, which took 22 million block
  reads instead of 300,000 to delete 3,000 pages. So a statement that deletes, moves,
  restores or prunes a list of things reads one table, by ids in an array, not
  `IN (SELECT ...)`. A trigger copies the ids of its transition table to an array
  first (`attachment_refs_delete_owned`), because PostgreSQL does not know its size
  either. An import is one transaction, which can keep a plan that it made for the
  first few rows, so it does not run a statement for each text either
  (`attachments::import::refer`).
- **PostgreSQL knows a long list when it plans.** With an index, any array is quick.
  Where PostgreSQL uses `= ANY(array)` or `<> ALL(array)` as a filter instead, it
  hashes the array only if that is a constant in the plan. If not, it looks through
  the list for each row: 32 seconds to delete 6,000 pages with 31 versions each,
  which shows neither in blocks nor in rows. A subquery
  (`= ANY(ARRAY(SELECT ...))`) is never a constant. A parameter is one only in a plan
  that is made for its value, and from the sixth time on PostgreSQL can keep one for
  any values. So read the ids first, bind them, and call `.persistent(false)` on the
  query; in PL/pgSQL, use `EXECUTE '... = ANY($1)' USING ids`. Take the lock that
  keeps the list true before you read it: between two statements it can change. If
  there is no such lock, as in the cleanup of files, the second statement has to
  check the condition again. To find a value for
  each id, use an object, not `array_position`: `$1 ->> id::text` with JSON.
  `tests/page_attachments.rs` and `tests/portability_plans.rs` measure both.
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
A query that shows issue content of several projects uses `ticket_role_of`
instead (migration 1000): the same role, but NULL while the issues are off.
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
only people who can see the project. Events by the same actor on one issue are
merged into one unread entry. A page only tells people who are newly mentioned
in it; an import or a restored version tells nobody. Beyond 20 unread mentions
in pages by one author, one entry per project stands for the others
(`notification_pages`).
- A delivery does not count. `notification.created` on `user:<id>` says that
  something is new, and the client asks for the badge, every 2 s at most.
- The inbox and the badge go through the areas (issues, pages) of the projects
  that someone has entries in, those with the newest entries first, and only as
  far as they need. `notification_area_open` (SQL) decides who can open an area,
  every time and nowhere else. For this, the `project_id` of an entry follows its
  page.
- `notification_areas` remembers in which areas a look found nothing to show, so
  that hidden projects cost their former reader nothing. **Whatever can let someone
  see more must mark these areas again, in the same transaction**, and hold the row
  of the person, the project or the settings until the end. Triggers do it
  for new entries, for pages that are moved or restored, and for all tables that
  the role functions read (migration 1005): if a role function comes to depend on something else, add it there and
  to the test `whatever_shows_entries_again_is_noticed_at_once`.
  Only what the person cannot see is left out, never what only their token cannot reach.
- Hidden entries stay as they are, also when their reader marks all read, and
  come back with the access.
- Everything has a time limit (reading 2 s, "mark all read" 3 s). What was found
  out until then is kept, so whoever tries again gets further.

`@mentions` and issue keys stay plain Markdown text. What the reading view shows
as a link is the measure. The UI finds them with `lib/mentions.js` and
`lib/references.js`, and the server with `portability::references`: notifications,
"mentioned in" and imports all use that one. An address counts like the thing it
leads to: `/p/<id>` and the long address of a page by the short id at its end,
`/issues/<KEY>-<n>` like the key. Its forms are in `pages::paths` and `ISSUE_PATH`, in the UI
in `lib/pages/paths.js` and `routes.js`. A full address (`https://host/…`) is
ours if it has the scheme, host and port of `OXIDOCKET_PUBLIC_URL`, and no user or
password; it is stored with its server and compared when "mentioned in" is read.
What is code is decided line by line in `portability::text`, and where a list or quote ends
in `portability::lists`, which is the rule of `marked` written in Rust. After an
update of `marked`, compare the two and run the tests over all short texts
(`markdown_lists.json`): nothing that is code may be taken for a reference. Both sides share the examples
`mentions.json` and `markdown_references.json` in `crates/oxidocket/tests/fixtures`,
and `markdown_references_generated.json` compares them over generated texts. What
still differs is listed in `portability/examples.rs`. Titles and summaries are no
Markdown: an import rewrites only the issue keys in them.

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

**Links in texts** (`crate::text_links`; the module docs have the details)
- Every save of a page, a description or a comment calls `text_links::sync` (an
  import, `add`) with the text as stored, never as typed: a key inside an email
  address must not be kept. A new way to write one of these texts must too.
- A link is stored by what the text says (a short id, a key and a number, or a
  full address of either as `https://host/p/<id>` or `https://host/issues/<key>`), so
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
  nowhere else; they hold nothing of an email address, and of Markdown only what
  a reader sees (`search::seen`), from which the excerpt is cut too (plain text: nobody reads it as Markdown again): file names and the
  words of links, no addresses and no marks. There is no index on
  them: its lists would hold hidden pages.
- Ids and titles are found by a statement of their own. If the one for the texts
  takes too long, the answer has those hits and `pages_incomplete`. Never limit
  a search in another way without saying so in the answer.
- `guard::page_scope` is `guard::scope` for pages. It counts personal spaces,
  also those that a token does not reach: then its caller is restricted.

**Personal spaces** (`crate::spaces`; the module docs have the details)
- The code calls personal projects "spaces"; every text that a person reads says "personal project".
- An instance export holds them sealed (`portability::sealed`), and an import gives them
  back to their owner only (`portability::plan_spaces`). Whatever is added to a space
  must be added to its sealed stream (`Entity::in_a_space`), and never to a plain file,
  a count or a message.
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
- The notices `space_opened`, `space_reassigned` and `space_imported` belong to the person
  who owned the space at the time. Nothing may delete, hide or filter them, also not a cleanup job.
  Deleting a space would (`notifications.project_id`): whoever adds that must keep them.
- `audit::record` stores the owner at the time. `pages::Writer::audit` records nothing
  about pages in a space, and nobody about its files: that is not for administrators.
- What ends access to a space without an event on its topic must end open
  streams too (`api::events`: an administrator's hour, the instance setting).

**Background work**: register a handler in `app::job_registry()` and enqueue it
with `coord::jobs::enqueue(&mut *tx, "kind", payload, Some(user.id))`. Workers
take turns by person and kind, and one person's jobs of a kind get at most half
of a pod's workers. So always say who caused a job. If administrators must not
see who it was, use `enqueue_unnamed`. Finding out
whose turn it is takes a few microseconds for each person who waits. With thousands, a
pod uses the list for ten times as long as it took, so someone new can wait that
much longer. Clients
poll `GET /api/v1/jobs/{id}` for `progress` and `result`. Handlers must be
idempotent because they are retried with backoff.

**Testing (TDD)**: write the failing test first. API tests use
`tests/common::TestApp` through the full router with `#[sqlx::test(migrator = "oxidocket::db::MIGRATOR")]`,
so every test gets its own throwaway database. Cover permissions
(outsider, viewer, member, admin), validation errors and the success case.
All tests of a file run in one process, beside each other: a limit of a pod belongs
in `AppState`, not in a `static`, or one test uses up the turns of another. (Only the
memory for hashes and for Jira files is of the process.) Wait for what happens, not
for a number of seconds: on a busy computer everything takes longer.

**Test database**: sqlx names per-test databases after the test path, so
parallel checkouts sharing one Postgres collide. Use a private, per-checkout
container: `ruby scripts/test_db.rb up && eval "$(ruby scripts/test_db.rb env)"`
(`down` removes it).

**Build folders**: with `build.build-dir = "…/{workspace-path-hash}"` in
`~/.cargo/config.toml`, each worktree gets a build folder that stays when the
worktree is deleted. `ruby scripts/clean_builds.rb` lists those left over;
`--delete` deletes them.

**License headers**: every source file starts with a comment carrying
`SPDX-License-Identifier: MPL-2.0` (after a shebang or doctype; Helm templates
use a trimmed template comment). Migrations are exempt, since they are never
edited once merged. `ruby scripts/spdx.rb --fix` adds missing headers.

**Quality gate**: `ruby scripts/check.rb` checks license headers, runs fmt,
clippy `-D warnings` (pedantic), Rust tests, UI tests and build, and the
dependency age gate. It must pass before every commit. CI runs it in parts side by
side: two jobs with half of the server tests each, and one with everything else.
New files in `tests/` are divided by themselves. For more parts, change the list in
`.github/workflows/ci.yml`; `scripts/check_test.rb` checks that none is missing.


## What a request can keep in memory

A pod has 768 MiB. These are the ways in which a request makes the server keep memory while
it runs or waits, or after its handler is done. Whoever adds another one adds a row, and a limit.
Over a limit the answer is `503`, or `429` where it says so, and nothing was changed.

1. A place is taken only while the server really holds memory or a database connection for it,
   never while it waits for the client or for someone else.
2. What people who are not signed on can take is never shared with those who are.
3. Each limit names who could use it up, and what the others can still do.
4. A limit that protects less than about 20 MiB is left out: fewer rules are better.

| What is kept | Limit per person | Limit per pod | Where |
|---|---|---|---|
| Request with a caller, when all of it is here, until its answer is sent | 64 | 256, and 8 of each person that do not count | `connections::Limits::unfinished`, `always` |
| Request that is still arriving: up to 64 KiB of its body, about 130 KiB with what reads it | 64 | 64, and 8 of each person that do not count; from those who are unknown by the number of connections | `Limits::arriving`, `bodies::arrive` |
| Request body beyond 64 KiB, and what is parsed from it | 16 MiB | 48 MiB | `bodies::limit` |
| Request body of someone unknown | 64 KiB for each request; SAML 256 KiB | SAML: 16 MiB of their own. Others: only by the number of connections | `bodies` |
| Password that is hashed (19 MiB each) | 1 in the queue. For someone unknown: 2 of an address, and 1 of them for the same account | 3 for people who are not signed on, and 1 for those who are. The others wait for up to 10 seconds, without a slot for changes | `auth::password::By`, `connections::Slot` |
| Change that is here and runs, with its database connection and the answer it builds | a quarter of those per pod (4) | three quarters of the database connections (15) | `Limits::changes` |
| Read that waits for a database connection | as unfinished requests | as unfinished requests | |
| Long answer while it is built (texts, JSON) and until its last byte is sent | 12 MiB | 36 MiB | `answers::Rooms` |
| Read by someone who is not signed on (`/public`), with its database connection | half of those per pod, for one address | a quarter of the database connections, then `429` after 2 seconds | `public::Visitors` |
| Long answers and files for them, as below for those who are signed on | 6 MiB, and as below | 12 MiB of answers, and 12 MiB of files | `Visitors::rooms` |
| List that got no room | 4 of at most 384 KiB | 32 | `Rooms::list` |
| Long answer of a change until its last byte is sent | 10 MiB, and it counts as one of their changes | 24 MiB; over that it also keeps its slot of all changes, and is cut off after 2 seconds if others need that | `Limits::changed`, `connections::HURRY` |
| Long answer to someone unknown (UI files, the API description, which all share) | one part of 64 KiB for each connection | by the number of connections | `connections::in_parts` |
| Compressing such an answer (gzip, about 300 KiB) | | 16; the others are sent uncompressed | `Limits::encoders` |
| Short answer (up to 64 KiB) that is not read | as unfinished requests | as unfinished requests | `connections` |
| Compressing an answer (gzip, about 300 KiB) | in the room; a short answer is compressed before it is sent, and keeps nothing of that | the same | `answers::ENCODER`, `connections::Keep` |
| Answer in the connection | one part of 64 KiB, counted above | the same | `connections::in_parts` |
| Answer in the system | 64 KiB (Linux: 128 KiB) for each connection | by the number of connections | `connections::listen` |
| Client that takes nothing | disconnected after 60 seconds | the same | `Limits::stalled` |
| Client that reads slowly | disconnected after 60 seconds if others need its place | the same | `connections` |
| Wait for the lock of a project (many issues, their order, moved cards) | 2, without a database connection or a slot for changes, then `429` | one for each project, and a quarter of the database connections | `search::guard::Turns::acquire_project`, `connections::Slot` |
| Search | 2, then `429` | half of the database connections | `search::guard::Turns::acquire` |
| Stream of events: up to 256 events that wait | 32 | 4,096 | `Limits::events`, `coord::events` |
| Audit export, download of an archive: one batch or part at a time | in a room (3 MiB each) | the same | `Rooms::stream` |
| Archive that is sent to the server: one chunk of 1 MiB, with a database connection | 1 | a fifth of the database connections, at most 2 | `Limits::uploads` |
| File that is sent to the server: one chunk of 1 MiB, twice while it is stored | 4, then `429` | 20, then `429` | `Limits::files` |
| File, or the PDF of a preview, that is sent to a client: pieces of 64 KiB to 1 MiB, larger the faster the client takes them | no more than is left for the others: half for one person, a third each for two, and so on; the next piece waits for its turn | 12 MiB | `pieces` |
| Chunk of such a file while it is read and opened (1 MiB, twice) | 2 | 4 (8 MiB) | `pieces::READS` |
| Request for the content of a file, also while it waits for that | 136 | 1,024, and 8 of each person that do not count | `Limits::downloads`, `always` |
| Jira file, converted in memory | | 1 (`OXIDOCKET_JIRA_MAX_BYTES`) | `JIRA_CONVERSIONS` |
| Job that a request started | none: jobs wait in the database | `OXIDOCKET_WORKERS`; exports and imports `OXIDOCKET_PORTABILITY_JOBS` | `coord::jobs` |
| Office document that is converted: the file (25 MiB), its new copy and the PDF (32 MiB) | | 2 jobs, and `OXIDOCKET_CONVERTER_PARALLEL` (1) for all pods | `attachments::previews::run_job` |

Who could use up a limit that all share, and what the others can still do then:

| Limit | Who | The others |
|---|---|---|
| Unfinished requests | 5 people with 56 each that they do not read | have 8 at a time each |
| Requests that arrive | 2 people with 56 each that they never finish | send 8 at a time each |
| Bodies over 64 KiB | 3 people, for up to 20 seconds each time | save everything up to 64 KiB |
| Slots for changes | 4 people whose changes really run | wait for up to 5 seconds, and read as always |
| Answers to changes that nobody reads | 3 people | have their changes made, and get long answers to them if they read these within 2 seconds |
| Rooms for long answers | 3 people who do not read, until they are cut off after 60 seconds | get shorter lists, and texts up to 64 KiB; save as always |
| Lists without a room | 8 people | get lists up to 64 KiB |
| Hashes for people who are not signed on | very many addresses at once: each has 2 in the queue, right or wrong | wait to sign on, for up to 10 seconds, then `503`; whoever is signed on notices nothing |
| Hashes for people who are signed on | very many people who change passwords at once: each has 1 in the queue | wait to change a password, for up to 10 seconds, then `503`; everything else goes on, and people sign on as always |
| SAML responses over 64 KiB | anyone | sign on with a smaller response, or in another way |
| Compressed answers without sign-on | anyone | get the same files uncompressed |
| Searches | 5 people whose searches really run | wait for up to 1.5 seconds, then `429` |
| Streams of events | 128 people with 32 each | have no live updates, and everything else |
| Uploads of archives | 2 administrators | cannot import an archive until one is done |
| Uploads of files | 5 people with 4 slow ones each | get `429`, and the UI tries again; everything else goes on |
| Files that are read | a few hundred people who do not read what they asked for. With fewer, something is left for the next one (measured below) | wait for each piece until connections that take more than 5 seconds for theirs are cut off: up to half a minute with 300 such people, in a simulation. Everything else goes on |
| Requests for files | 8 people with 136 each | open 8 at a time each |
| Conversion of a Jira file | 1 administrator, also while the file arrives, as it is held in memory | cannot import another Jira file meanwhile |

The server does not limit the number of connections, nor that of requests of people who are not
signed on: anyone could use such a limit to lock out the others. A connection without a request
costs a few KiB; one that sends up to about 400 KiB of headers keeps those. The Ingress limits both.

Measured with all of this at once (20 people who fill every share and do not read, 400 strangers who
do not read the UI files, 60 addresses that sign on, and exports; 1,300 connections), in the shipped
image on Linux: 577 MiB at most, 638 when the changes are sent first, and 255 to 298 afterwards, which
the next attack uses again. About 155 MiB of that are the buffers of the sockets, which count for a
container. With 512 MiB the server was killed after 2 seconds. On macOS, someone who took no part had
every change saved and every page opened within 3 seconds, and people signed on within 4 (files are
sent in another way since then, within the same 20 MiB). Not in it: a Jira file, which takes several times its size, a document that is
converted (up to about 85 MiB), and more connections of strangers (about 130 KiB for each that does not
read a large file). Lower a share, or measure again, when you add a row.

Files, measured for someone else while people read theirs not at all, at 2 KB or at 20 KB in a
second, again and again (macOS; without them 5 MB take 0.06 seconds in the release build and 0.8 in
the debug build):

| Who | Picture of 20 KB | File of 5 MB | Debug build |
|---|---|---|---|
| 4 people with 28 connections | 0.02 s | 0.5 s | 0.2 s and 9 s |
| 20 people with 100 connections | 0.02 s | 0.5 s | 1.5 s and 14 s; 112 s if they read at 20 KB in a second |

What takes the time is that a chunk of 1 MiB is opened for each piece of 64 KiB.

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

- Svelte 5 (runes) with plain JavaScript and JSDoc types, built with Vite. It rewrites new
  syntax for older browsers, but not new functions: `lib/browsers.test.js` finds those.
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
  the list and each space. They are listed with the projects, without their internal key.
  Never say that something is shared with nobody, or why a name is not available, unless
  the server said so.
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
  once it is there. A screen with places of its own (`#part-3`, `#comment-…`) goes
  there with `onArrival` or `showParts` (`state/arrival.svelte.js`), never by reading
  `location.hash`: a link leads there each time, but Back and new content do not.
- Nobody loses text, on pages and on issues alike. Drafts are kept per tab
  (`lib/drafts.js`). `guardUnsaved` asks before leaving, `signOut` before
  signing out; a session that ends by itself does not ask, and keeps the drafts
  in the tab for the same person (`parkDrafts`). When an editor has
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
- **A comment without an answer** may have arrived. It has a time limit, the screen says
  that nobody knows, and the same text is only sent again after a look at the issue's
  activity (`sendOnce` in `issues/detail/Timeline.svelte`), also after a reload. Once the
  list has the comment, it is posted, whatever becomes of the answer.
- An answer and its live event come in any order, and a list asked for before a
  change can arrive after it. Add to lists with `lib/lists.js`, which takes
  each thing once, and ask again when a request was under way. Every kind of
  save is tested with `inAnyOrder` (`components/__fixtures__/orders.js`).
- State shared between screens is made with `makeShared` (`lib/shared.svelte.js`):
  a `$derived` never wakes for state that was made inside it.
- **What a text refers to** (`lib/references.js`, the same rules as on the server) is
  shown as it is now, in the reading view (`links/showReferences.svelte.js`) and in the
  editor (`editor/references.svelte.js`). `state/references.svelte.js` looks it up in
  batches. The Markdown stays plain links and keys. What the server leaves out stays as
  written: never hint that there is something hidden, also not in "Mentioned in"
  (`links/MentionedIn.svelte`). What arrives late keeps the reader’s place (`lib/keepPlace.js`),
  and what someone loses access to goes from the screen (`state/access.svelte.js`).
- **A file that is not there** says “Not available” in place of its card, image or link, in
  the reading view and in the editor, with nothing to press. Hidden and deleted look the
  same. Unlike with links this is said: a reader would run into it anyway. What the server
  says of files (`attachments` of an answer) goes through `noteFiles` in
  `state/references.svelte.js`. A file that it says nothing about counts as there, until it
  does not load or open. Open one with `links/openFile.js`, which asks first. The one way
  around that is “Open in new tab” in the browser’s own menu: the address of a file that is not
  there shows the server’s JSON answer.
- **Others never change an author’s sentence.** The words of a link stand; the title and
  place that a page has now are in its tooltip. Only a bare address that stands alone in
  its paragraph or list item shows the title, and an issue key keeps its place before title
  and status. In headings and table cells a key or an address has nothing beside it, as they
  are linked and sorted by it. Quotes and copies
  (`links/copying.js`) are what was written, and pasting (`editor/pastedHtml.js`) takes out
  what chips show and what is added to files (`ADDED_TO_FILES`), so nothing of it is ever
  saved.
- A click on a link in an editor puts the caret there (`lib/router.js`). ⌘/Ctrl+click and
  “Open in a new tab” in the link panel follow it, and the tooltip says so.
- Text that goes to other readers names them first: `openCreateIssue({ from })` lets the
  person choose the project, and no single Enter sends it.
- Titles of issues and pages have no hidden characters, and something to see: `cleanTitle`
  (`lib/text.js`) and `FieldErrors::title` (`work/mod.rs`) are one rule, with shared vectors.
- **Picking while writing** (people, pages, issues) is one mechanism for both editor
  modes: `editor/suggest.svelte.js`, with a source for each kind in `editor/suggestions.js`.
  Titles go into Markdown through `lib/asMarkdown.js`. The list opens for typing and for
  deleting in the word, never because the caret moved, for a paste or for undo: it takes
  the arrow keys and Enter. It stands under the caret (`editor/underCaret.js`), and is no
  higher than what can be seen there next to its line.
- **Undo in a text field.** Change what a field holds with `typeInto` or `typeChanges`
  (`lib/typeInto.js`), as if typed. A value set from outside breaks the browser's undo:
  ⌘Z then brings back other text than what was there. Text that was sent, thrown away or
  written by someone else must not come back by undo at all: give it a new field with
  `succeed`, which keeps the caret and the focus (the editor's `begin`, `goOn` and `startFrom`).
  `typeInto` returns false where it had to set the value, as for more than 500 lines at
  once, which would stop the browser for seconds: that needs a new field too.
- **The caret stays clear of the bars.** A screen with bars below the top bar calls `cover`
  (`lib/reveal.js`) with their height as it is, and the browser keeps the caret, search hits
  and headings below them (`scroll-padding-top` in `styles/base.css`). What stands in such a
  bar has the class `stays`, so that its focus does not scroll the page. What scrolls by
  itself, as the editor's engine does, asks `reveal`, which also minds a keyboard on the screen.
  In a dialog or panel it scrolls that, between its header and footer, and never the page behind.
- A search as you type goes through `Lookup` (`search/lookup.svelte.js`): one request at a
  time, and the newest query waits. A canceled request keeps its search slot on the
  server, and each person has two. The palette asks for pages apart from issues, so
  that they never delay them.
- An issue opened from a page stands beside it (`?issue=`, `issues/jump.js`).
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
  paste goes into `editor/randomEdits.js`, whose test checks this and lists the
  few differences that are known. Its engine (Milkdown, `editor/rich.js`) is loaded when an editor is
  used; import it only dynamically. A source mode is always there, and texts
  too heavy for the engine (`lib/denseText.js`) open in it. Everything that
  reads a text while someone types or saves takes time in proportion to its
  length: test new code of this kind with `expectLinear` (`lib/testing.js`).
  A screen that keeps drafts takes them from `ondraft`, which has the last
  key also when the screen is left.
- **Files in the editor** (`ui/src/uploads/`). A file gets an id of its own in
  this tab at once, and the text inside the editor names it by that, in an
  ordinary image or `::file` line. So moving, undo and typing need nothing
  special. That text never leaves the editor: `RichEditor.publish` is the only
  way out. It puts in the ids of the server and takes out files that are not
  there yet, so `value`, `ondraft` and the clipboard never hold an id that only
  this tab knows. A screen with its own save button calls `await editor.ready()`
  first, and shows `<HeldSave held={editor.held()} />` by that button. It waits
  for the files, says so, and is false if the person goes on writing. A file
  that is running, failed or canceled is not saved: `missing()` names those of an
  editor, `askDiscard` and `guardUnsaved` say them, and a copy carries their
  names (`editor/copying.js`). After a page moved to another project, `moveFiles` takes the new ids;
  undo cannot bring the old ones back. Uploads belong to the person who is
  signed on (`onForget`). Controls for a block are in `editor/BlockBar.svelte`,
  their commands in `editor/blockCommands.js`.
- **Photos** lose the place where they were taken before their upload starts
  (`uploads/place.js`): GPS data in Exif, and coordinates, streets, cities and
  countries in XMP and IPTC, and the tags and records of camera makers that
  ExifTool lists as places (`uploads/placeNotes.js`: Panasonic, Leica, Nikon,
  Samsung, Kodak, FLIR, GoPro). It is overwritten where it stands in the file, by the
  structure of JPEG, PNG, WebP, GIF, HEIC, AVIF, JPEG XL and TIFF. The picture is
  not drawn anew, so pixels, transparency, orientation, colors and author stay.
  The editor says so and offers to keep the place. It says only that the place
  details it *found* were removed, with a list of what is checked behind it
  (`uploads/UploadList.svelte`): change that list with the code. If a photo cannot be read, or
  still seems to hold a place, nothing is sent before the person decides. A smaller
  copy of a large photo is an offer of its own. All of this happens in the browser:
  the server stores what it gets.
  - Content Credentials (C2PA) are signed, so they are removed as a whole or not
    at all. They go if they may name a place, or if a place was removed elsewhere
    in the photo, because their signature no longer fits then. The editor says so.
    In a TIFF they cannot be cut out, so the editor asks.
  - Photos come from strangers. The check runs in a worker (`uploads/checkPlace.js`),
    one photo at a time and for 20 seconds at most; after that the editor asks.
    Its code reads each part of a file once: write no pattern there that can start
    anywhere and run on without a limit.
  - A DNG that carries the whole file of the camera, packed, is asked about.
  - Not checked, and the list says so: other notes in a camera's own format, a
    place that someone wrote in a title, keyword or comment, and what the picture
    itself shows. Most phone photos have such notes, and a question for each of
    them would teach people to click it away. Not checked and only noted here: the
    home city and time zone that a camera is set to, and credentials that are kept
    on a server, to which the photo only has a link. Videos are not checked, and the editor says
    that. The film behind a motion photo is searched for the usual forms of a place,
    but none is removed there: the editor asks.
- **Addresses in Markdown** are judged by `lib/markdown.js` by where the
  browser would go, after its own cleanup of the address. Use that one check
  for links and images; do not match addresses with patterns.
- **Layout blocks** (figures, columns, files, sorted tables) are Markdown
  blocks with one strict grammar in `lib/layoutBlocks.js`; anything not valid
  stays text. The server reads them with `portability::layout`, and finds the
  attachments, pages and issues a text refers to with `work::markdown_refs`
  (over `portability::references`). Both share the test vectors in
  `crates/oxidocket/tests/fixtures/markdown_blocks.json`, and
  `markdown_generated.json` compares them over generated documents.
- **Files in a text** live in `ui/src/files/`. `lib/markdown.js` writes a
  plain link for each file; `fileViews.svelte.js` adds the size and the
  preview to it, in the reading view and in the editor. Whatever fails, that
  link stays, with a short message. Only `preview.js` knows the preview
  endpoints. After `revoked` it asks once, and never subscribes to that file
  again; while a preview is still being made it asks every few seconds. A
  document someone reads stays open when the text around it is drawn again.
  In the editor, a file has its preview once its upload has arrived. The
  viewer has no paragraphs, lists or tables: they would get the margins of the
  text.
  Keys and wheels scroll it smoothly, and WebKit ends such a movement when
  anyone sets the place. So `PdfView.svelte` scrolls only when someone asks for
  a place, or when what is in view would move; the size of a page that would
  move it waits until nobody scrolls.
- **PDFs are drawn by PDF.js** (`files/pdfDocument.js`), which is loaded when a
  preview comes near the view; import it only dynamically. A document is
  untrusted, also one that our converter made:
  - The CSP stays as it is: no WebAssembly, no eval, and only workers of ours
    (`lib/workers.js`). PDF.js has JavaScript versions of its decoders. `ui/vite-pdfjs.js`
    copies them, its fonts, its character maps and all their licenses next to
    our own files.
  - Scripts, forms and XFA are off. Do not use PDF.js's own viewer, which
    brings them back. Links go through `safeHref`, only to `http(s)` and
    `mailto`, and only when the reader clicks them.
  - Each document has two workers of its own: one reads it, one draws it
    (`pdfReader.worker.js`, `pdfPainter.worker.js`). A page can take minutes to
    draw, however small the file is, so nothing is ever drawn in the page
    itself. A browser that cannot draw in a worker shows the card.
  - A page may work for 30 seconds, not counting the turns of others, and for
    two minutes in all. Then it is shown as far as it is drawn, with a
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
  - Costly pages take turns of half a second, and the document that has worked
    least is next, with the page nearest to the reader. So a page waits for each
    other document about as long as it works itself, however many pages that
    has. A document that comes later starts level with the least of the others.
    One whose turn is over keeps what it has drawn: `pace.js` holds the message
    that PDF.js sends itself between two portions. PDF.js ends a portion only
    after eleven orders, so `ui/vite-pdfjs.js` has it look at the clock after
    each. A single order of the document can hold thousands, such as the tile
    of a pattern, and nobody else gets a turn meanwhile: what it still wants to
    draw after 3 seconds is left out (PDF.js may go on building its paths). A held page keeps its canvas (64 MB at
    most, 16 on a phone). A document draws one page at a time, so there are
    never more than three of them, and one on a phone.
    At most four documents are open, two on a phone; those out of view make
    room (`openDocuments.js`). At most 8 pages of a document exist at a time
    and at most 1000 are shown.
  - Each page has budgets of its own, counted where the costs arise, and a
    document draws one page at a time. A page that goes over ends there, with
    a note and the download link.
    - Reading (`readerBudget.js`): 500,000 orders to draw (the largest real
      map we had needs 208,000), 32 MB of points in paths, 64 megapixels of
      images. The pages of a document that exist at the same time share twice
      that, from the moment a page is read until it is gone, since a browser
      keeps the orders of what is drawn: 1 to 4 KB for each, and it gives them
      back late. The page in view always has all that one page may have: if the
      others have it, they give way, the farthest first, and are drawn anew
      with what is left. One that finds too little left ends there, too, and
      is drawn again when it becomes the page in view.
      The limit is for the pages that are there, not for memory that the
      browser has yet to free. Someone who pages on quickly through a file of
      200 pages of 497,000 orders gets Chromium over 6 GB (we stopped there,
      so we do not know the maximum) and WebKit to 5.5 to 6. With garbage
      collection forced, Chromium stays at 3.0 to 3.2 GB (4.2 for a moment),
      and at 1.9 to 2.4 at rest; WebKit is at 0.7 GB once it has settled,
      also after ten jumps, and at 0.5 with a file of eight large maps. A file
      with twelve such pages takes 3 to 3.5 GB when it is opened, 4.7 to 4.9
      for a moment after a jump in Chromium, and over 6 in both when someone
      zooms to and fro in it.
      Nothing may wait for an answer of PDF.js with `Promise.race` against a
      promise that lives as long as the document: WebKit then keeps every page
      that was ever read. `broken.js` is for that.
      What a document begins, it also ends: PDF.js keeps the text or the page
      that it is reading, and with it the whole viewer, until the stream ends,
      also when its workers are gone. `begin` in `pdfDocument.js` gives each
      drawing and each text a signal that ends it when its page is left or the
      document is closed. A page that is cut short ends its stream for both
      sides (`cutShort` in `readerBudget.js`). PDF.js waits for the answers of
      its worker, also when that worker has ended, and WebKit then keeps the
      viewer. So PDF.js talks to the reader through a port of ours
      (`answers.js`), which answers all that is still open when the document is
      closed. The worker cannot be that port: in WebKit it hears nothing after
      its end. Of 20 viewers that were left while "Full screen" was drawn, 1
      stays in WebKit (it was all 20), and of 30 closed early none does.
      A file of 200 pages that are cut
      short stays at 0.6 GB in WebKit and 2.2 to 2.5 in Chromium (it was 4.6
      after seven jumps, and over 6 after four), with collection forced.
      Each document has its own limits: three files with pages of 490,000
      orders, open at once, take more than 6 GB.
      Many images on a page are made smaller, and large ones are unpacked one
      after the other. PDF.js cannot do that, and leaves out one that is too
      large without a word: `ui/vite-pdfjs.js` changes two places for that,
      and the build fails when one of its places is gone.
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
      | the same of an area, along a side of the page | 30 µs each, but as much as any other where slanted ones cross it | 7,911 | 237 ms | 132 ms |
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
    scans that work today, so there is none. Four costly pages at the largest
    zoom, three of them held, take 2.1 GB in WebKit and 1.5 GB in Chromium for
    the whole browser, and one takes 1.2 GB in WebKit. That does not grow while
    they wait.
  - Canvases: PDF.js makes one more for each group, mask, pattern and scaled
    image, inside of each other as deep as a file says. `canvases.js` counts
    the pixels of all that are open in a worker, the page included. A page has
    room for 34 megapixels (a phone: 8). One that needs more is drawn again
    with room for 101 (34), and only one such page at a time in the tab, also
    while it is held. What does not fit there is not made, and the page says
    that it is not complete. A page of 16.8 megapixels at the largest zoom
    needs 19 with the transparency that we saw in real exports. All canvases
    are given back when a drawing ends, however it ends. 1000 groups inside
    each other passed 8 GB in Chromium before, and take 0.7 GB now.
    Each canvas counts as 8,192 pixels at least: a tiny one takes 17 KB in
    Chromium and 58 KB in WebKit. So about 4,000 fit, or 12,000.
  - PDF.js keeps the canvas of each soft mask until the page ends. So a page
    with several masks as large as itself is not complete at a large zoom:
    four are too many at 400%, and 30 at 100%. The real exports that we tried
    are complete. To give them back sooner, PDF.js would have to count who uses them.
  - WebKit copies a canvas that is drawn on another one, and keeps the copy
    until that other one is drawn, even when the first is given back or used
    again. A pause does not help, only reading from the canvas below. The
    painter does that when the copies have more pixels than the page has room
    for. One mask of 16 megapixels, painted 200 times, passed 6 GB before.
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
  it for the whole column, and the table menu says when nothing does. Authors can correct in the table menu whether a
  column holds text, numbers or dates.
- **Rendering cleans first and checks last.** Characters that turn text around
  (bidi controls) are removed before Markdown is read, and again from the words
  and addresses once references such as `&#x202e;` are decoded. An address is
  judged as it will stand in the page, and the last step of `renderMarkdown`
  checks every `href` and `src` in the result. Nothing may change the HTML
  after that: what has to go, goes from the nodes before it, like the images of
  the banner (`images: false`). `lib/addresses.test.js` holds this for random addresses, in the
  reading view and in the editor; a new place for an address goes into its
  generator. The host of a remote image stands in a `<bdi>`, apart from the
  name.
- **Trusted Types.** The CSP (`app.rs`) makes the browser refuse a string where
  it would become HTML (`innerHTML`, `{@html}`, `DOMParser`) or the address of
  a worker. Only the policies that it names can make such a value. There is no
  `default` policy, and none may be added: it would let every string pass.
  - Ours take no HTML that someone could hand them, or keep it to themselves:

    | Policy | Takes | Where |
    | --- | --- | --- |
    | `oxidocket-markdown` | Markdown, which it renders and cleans | `trustedMarkdown` in `lib/markdown.js` |
    | `oxidocket-markup` | the name of an icon, or the logo | `components/markup.js` |
    | `oxidocket-parse` | any HTML, but gives out only nodes that are not in the page | `lib/parseHtml.js` |
    | `oxidocket-workers` | the name of a worker | `lib/workers.js` |

  - `svelte-trusted-html` (templates of components), `dompurify` (what it is
    about to clean) and `ProseMirrorClipboard` (what is pasted, in a document of
    its own) belong to packages. They pass on any string, but no other code can
    reach them, and a second policy of the same name is refused.
  - What a policy makes is another object each time, and `{@html}` builds its
    nodes again for each. Pass it through `keepSame` (`lib/trustedTypes.js`),
    or a reader loses the focus when nothing has changed.
  - `src/unsafeSinks.test.js` lists every place that makes HTML or starts a
    worker, and fails for a new one. The build does the same for packages
    (`ui/sinks.js`), because some bring other code for browsers than for tests.
    `src/trustedTypes.test.js` runs our places under these rules, and compares
    the policies with those in the CSP.
  - The Vite dev server sends no CSP. After a change here or an update of a
    package that is named here, read, edit and paste a page with a table and a
    PDF in the built UI, and look at the console.
  - `style-src` keeps `'unsafe-inline'` for `<style>` as well. The app has no
    such element, but the editor reads the style sheet in pasted HTML, and
    without it the bold words of other programs would be plain.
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
