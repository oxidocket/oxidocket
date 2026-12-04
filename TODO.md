# TODO

A stopgap until OxiDocket tracks its own issues. When that happens, import
these items as issues and delete this file.

## Highest priority

- [ ] **Encrypt personally identifying information and user-provided API keys in the database**
  - Rule: PII and user-supplied secrets are **always** encrypted at rest by the application, never stored as plaintext. Disk or database encryption alone does not count.
  - **Done (December 2026, `feat/encrypt-email` and `feat/encrypt-pii`).** The plaintext columns are dropped; there was no deployed data to migrate. Encrypted:
    - email addresses and SSO identities (sealed, plus blind indexes);
    - usernames (sealed, plus a blind index carrying uniqueness), display names and avatar URLs;
    - session IP addresses and user agents;
    - the login limiter, which stores keyed digests only;
    - audit payloads (IPs, user agents and renamed names are sealed inside the entry);
    - issue history, notifications and mention jobs, which store user ids, not names;
    - staged export and import archives, stored import analyses and import results;
    - a mandatory `OXIDOCKET_SECRET_KEY`, checked against `instance_key_check` at every start.
  - **Where things live.**
    - Shared code: `crate::crypto`, `users::sealed`, `users::name`.
    - Name search, @mention autocomplete and sorting by name use a per-pod decrypted directory (`users::directory`). It is patched per user from change events and fully rescanned every 60 s.
    - `src/pii.rs` classifies every text, jsonb and bytea column, and a test fails on any unclassified column.
- **Free text** (done December 2026, `feat/pi-tokens`; see the PI item below): no column is left `free_text_pending`. Email addresses in summaries, descriptions, comments, history values, project descriptions, sprint goals, saved filters, board OQL and token names are tokenised. Job errors and archive failures are redacted, and labels and archive filenames reject addresses.
  - **User-provided API keys** (third-party credentials stored for integrations): none exist yet. When added, they must be sealed, write-only through the API, and never returned, logged or exported in plaintext.
  - **Key management** (not started):
    - a versioned keyring (the sealed format keeps a version byte);
    - online re-encryption for key rotation;
    - KMS/Vault or Kubernetes Secret key sources;
    - a per-tenant data key once multi-tenancy lands.
  - **Follow-ups from the `feat/encrypt-pii` review:**
    - OQL `ORDER BY assignee`/`reporter` is about 1.8× slower than plaintext SQL sorting (50 against 29 ms at 50k users and 100k issues), and up to 2.7× with a costly filter, because a pre-query repeats the filter scan. Consider caching rank arrays per directory version.
    - Under steady renames, a cold directory may keep rescanning instead of caching, because a named event during a full scan discards the scan.
    - Deleting the `instance_key_check` row by hand makes the next start accept any key, since the per-store probes were removed with the upgrade code.
    - The hard-WIP check finds the pod's directory through a process-wide registry. If the database name doesn't match, it falls back to "the only directory with this key". Revisit for multi-tenancy (pass the directory through `GuardContext` instead).
    - Email matching uses simple lowercasing, not a full Unicode case fold. For example, Greek `ας@` and `ασ@` count as different addresses.
    - Imported `external_id` values without the `<provider-uuid>:` prefix have no provider part, so unlink and the provider guards cannot see them. Reject or normalise on import.
    - Memory: about 50 MB warm and 140 MB peak at 50k users, in the container. Above 250,000 users, directory refreshes are throttled and searches can be up to 60 s stale. Measure again before claiming support for large instances.

- [x] **Detect personal information in free text and replace it with pointers to an encrypted PI table** (done December 2026, `feat/pi-tokens`, 5 review rounds; see the DPIA section of `docs/ARCHITECTURE.md`)
  - `crate::pi` detects email addresses at write time. It stores each one sealed in `pi_values`, bound by AAD to its owner row, column and kind, with a blind index. The text holds an unforgeable private-use reference instead (incoming U+E000 is doubled).
  - Reads interpolate in batches and check the owner. An unresolvable reference renders `[removed]`. Exports carry the interpolated text, and the import → export round trip is byte-identical.
  - Admin `POST /api/v1/admin/pi/find` and `/erase`. Find marks each place `exact` or `alias`. Erase takes exact matches only, unless `include_aliases: true`. The audit records counts, never the value.
  - Exact-address search (quick search, OQL `text ~`, list `q`, saved filters) goes through the blind index and the `pi_value_aliases` side table. It stays indexable under the search guard (no bitmap scans, generic plan). Hidden projects' values do not affect a restricted caller's latency.
  - Follow-ups:
    - Other kinds: phone numbers, IBANs, national ids, IP addresses (one more entry in `pi::detect::DETECTORS`). Also consider `{{user:<id>}}` references for addresses that belong to known users.
    - Detector gaps, documented in the DPIA:
      - glued words of four letters or fewer after a dot (`.then`, `.ok`);
      - lower-case words glued without a dot (`ada@example.comthanks`);
      - an accented Latin letter glued before the address (`éada@`);
      - words in spaced non-Latin scripts glued before the local part (`спросиada@`, `उदाहरणab@`, `مرحباab@`);
      - a long real TLD also reading as the shorter domain.

      Each is sealed, but found and erased only as the longer text.
    - Admin `text ~ <address>` hashes every instance-wide value of that address: 44 ms with none, 353 ms with 120k, about 950 ms with 360k. It approaches the 2 s guard at around 0.8M values of one address. Use the per-row form when the statement is selective.
    - `pi_values.project_id` must equal the owning issue's project (the visible-project limit relies on it). No path moves issues between projects today. Add a test or trigger if one is added.
    - The lock-order tests (`a_*_edit_takes_its_row_before_its_values`, `an_edit_waits_for_the_lock_of_its_text`) use fixed 10 s and 30 s waits, and failed under extreme CPU starvation (load 93 on 32 cores). Poll `pg_locks` for the specific lock instead.
    - Cost, in a debug build, plain → tokenised:
      - 50 comments: 11 → 24 ms;
      - activity feed: 12 → 23 ms;
      - export of 400k rows: 19 → 28 s.

      Release numbers were not measured. OQL `comment ~` takes about 0.5 s with or without addresses.
    - Running several test binaries against one Postgres can exhaust `max_connections` (100) and cause sporadic 500s (`too many clients`, 53300); that is the likely cause of a one-off `identity` login flake. In testing builds a 500 now carries the error chain in `detail` (compiled out of release builds).
  - Problems found in review (kept so regressions can be checked):
    - The detector failed open:
      - runs of more than 64 local characters and leading dots or dashes discarded the whole match, leaving the address in plaintext;
      - combining marks split Devanagari, Thai and NFD names;
      - zero-width characters and soft hyphens hid addresses.
    - A comment edit racing a delete deadlocked (500), because values were replaced before the owner row was locked. The first race test was non-deterministic and did not catch the mutation.
    - Glued words (`.Thanks`, CJK text, emoji) escaped find, erase and search. A later fix made emoji part of names (a regression).
    - Saved-filter names lost uniqueness, and the filter cursor leaked reference characters (`pi_values` ids).
    - The occurrence cap counted distinct values only, so text was amplified 14×. `ON DELETE SET NULL` rewrote every value before deleting it.
    - `id = ANY(ARRAY(subquery))` inside the visibility `CASE` made a popular-address count 6.5× slower.
    - The GIN alias index was unusable under the search guard. A restricted member's popular-address quick search returned 422 every time, and the benchmarks, run as root, missed it.
    - The set-of-hits join then made restricted latency depend on data in hidden projects (422 with 40k hidden values), and admins took about 1.1 s once the generic plan was cached. Fresh-connection benchmarks hid both.
    - Alias matches erased a different person's address (`ada@news.acme` erased `ada@news.acme.cloud`).
    - A one-letter non-Latin rule gave Greek, Cyrillic and IPA names false aliases (`Σam@` → `am@`).
    - The mutation script aborted on a rustfmt line split. The builder blamed machine load for not finishing the gate; the gate takes about 6 minutes.

- [ ] **Revisit: problems found during the PII encryption reviews** (December 2026; kept so regressions can be checked)
  - Email (`feat/encrypt-email`, 5 rounds):
    - Export archives stored in the database were unencrypted; zstd compression hid the addresses from the raw scan.
    - Email-shaped SAML NameIDs were stored in plaintext in `external_id` and in SSO audit entries.
    - A wrong but valid key started normally, allowing duplicate addresses and data sealed under two keys.
    - With `OXIDOCKET_DB_MAX_CONNECTIONS=1`, every start deadlocked.
    - An unsealed export was served as HTTP 200 with 0 bytes.
    - Mutation testing found AAD and blind-index contexts that no test covered.
    - Most other findings concerned rolling upgrades and backfills, now removed because nothing has been deployed: lock timeouts on `ALTER TABLE users`, old pods writing plaintext, watermark races in redaction, and unbounded index builds.
  - Names, sessions, limiter and audit (`feat/encrypt-pii`, 3 rounds):
    - After the upgrade, hard-WIP boards whose OQL named a person refused every issue write (409).
    - Old pods let anyone sign up with an existing username (the unique index only saw placeholders), and the duplicate then blocked start. Removed with the contract step.
    - Plaintext usernames survived in nested audit payloads (`users_created[].username`) and in job payloads. The classification test only checked that a column was listed, not its class.
    - Sorting by name switched to byte order, and the `ORDER BY assignee` cursor held a snapshot rank, so pages repeated and skipped issues after any signup.
    - Short user searches got 14× slower (`ANY(all ids)` joined to `unnest(all ids)`).
    - Every edit rebuilt the whole directory, so memory reached 340–390 MB at 50k users.
    - Smaller: the users list stopped paging early on a stale directory; a refresh could drop a re-marked user; the hard-WIP lookup key could differ from the directory's registration.

## API and integrations

- [x] **Built-in MCP server at `/mcp`** (done December 2026, `feat/mcp`; see `docs/mcp.md`)
  - Six tools: `search_issues`, `get_issue`, `create_issue`, `update_issue` (comments included), `delete_issue` and `find_users`. Each needs its own per-key grant (`api_tokens.mcp_grants`). A key never exceeds its owner's current rights.
  - Tool calls run in-process through the REST router, so permissions, audit, events, notifications and maintenance mode are the same as REST.
  - Legacy scopes give nothing on MCP. A grants-only key gets nothing on REST, and is stored under a separate digest so older releases refuse it.
  - The protocol is hand-written and stateless. `rmcp` was rejected: it added 11 crates, several younger than the 7-day age gate.
  - Follow-ups:
    - Rate-limit tool calls (the MCP spec requires it; REST has no general limiter either).
    - Audit entries and issue history record the key's owner but do not say a change came through MCP.
    - `update_issue` is two REST calls (PATCH, then comment), not one transaction. A partial failure is reported to the agent.
    - Protocol 2026-07-28 and `server/discover` are not supported, and neither are JSON-RPC batches.
    - The `Authorization` scheme must be written `Bearer`; lowercase `bearer` gets 401 (this predates MCP).
    - The API explorer's `openapi.json` fixture was not regenerated.
  - Problems found in review (kept so regressions can be checked):
    - The router held a reference to itself through the in-process dispatcher, which leaked every app and its database pool. Tests failed with `PoolTimedOut`; the builder blamed machine load.
    - Grants-only keys were stored with scopes `["mcp"]`, which an older release treats as read access to all of REST. This held during a rolling upgrade, and indefinitely after a rollback.
    - No test pinned which routes each grant reaches: widening `issues.read` to DELETE went unnoticed.
    - The server advertised protocol 2025-03-26 but rejected its batches. Large integer ids were echoed back as floats. A timeout could hide "the changes were saved" from the agent after a partial update.
    - Minor: a plain-text 413; `last_used_at` written up to 6 times per call; a UUID-shaped username tie fell through to display names; clippy failed on the reviewer's own suggested fix.

- [ ] **Per-project, API-only service accounts**
  - Service accounts are not people: they cannot sign in to the UI (no password or SSO), only use tokens.
  - Each one is scoped to a single project.
  - Project admins can create, disable and audit them.

- [ ] **Fine-grained, editable API token permissions**
  - Today a token has coarse scopes (`read` ⇒ `write` ⇒ `admin`), fixed when the token is created. MCP grants (`api_tokens.mcp_grants`) are a first per-action step, but they are also fixed at creation and apply only to `/mcp`.
  - Allow per-resource or per-action permissions, and optionally restrict a token to certain projects.
  - Let the owner update a token's permissions in place, without recreating it. Audit every change.
  - A token can never be given more than its owner can do.

- [ ] **Token expiration with a site-wide maximum**
  - Users can set an expiry on a key (`expires_at` exists today but is optional and unbounded).
  - Site owners set the maximum lifetime: 30 days, 90 days, 1 year, or not required.
  - Enforce the maximum on both creation and update. Decide what happens to existing tokens when the policy tightens.
  - Show the expiry in the UI and warn before keys expire.

## Privacy and data ownership

- [ ] **Let every user see their own audit log; grant full-log access separately**
  - Principle: users own their data, so each user can see **everything** we log about them, not only admins.
  - "About them" includes:
    - entries where they are the actor;
    - entries where they are the target (for example, an admin changing their role, a password reset, an SSO link or unlink);
    - login attempts and refused logins against their account;
    - token create and revoke events, and sessions.

    Decide whether to include entries that only mention them in `data` (for example, as an assignee in an issue change). Prefer completeness.
  - **Record how each action was taken.** Today `audit_log` stores only `actor_id`, with no credential.
    - Add the credential kind: a signed-in session (UI), an API key on REST, an API key on `/mcp`, SSO, or system (jobs, the CLI).
    - For API keys, also store the key's id. Show the key's **name** at read time (a join), so a renamed or revoked key still shows something meaningful.
    - This also closes the MCP follow-up "audit entries do not say a change came through MCP".
    - Consider recording the session id too, so a user can link actions to a sign-in they don't recognise.
  - **The user's view.**
    - `GET /me/audit`: paginated and filterable by action, date and credential, plus a "Security & activity" page in settings.
    - Entries are shown in plain language. Where they reference other people (the admin who changed your role), show the names that are already visible to that user.
    - Add the user's own audit history to their portability export. `docs/data-ownership.md` currently says archives leave the audit log out on purpose; revisit that for the user's own entries.
  - **The full audit log stays restricted.** Non-admins never see other users' entries unless they are explicitly granted access.
    - Add a dedicated permission, e.g. `audit.read` (instance-wide, optionally per project), that an admin can grant to a user or role. The use case is InfoSec running regular security audits without full admin rights.
    - It is read-only: it confers no other admin rights, cannot change or delete entries, and cannot grant itself.
    - Granting and revoking it is audited. Reads of the full log by non-admin auditors are audited too (who looked, when, and with which filters).
    - Decide whether it can be time-limited, e.g. for the length of an audit engagement. It ties into the fine-grained token permissions item: an `audit.read` token grant for SIEM export.
  - **Security:**
    - Audit payloads are PII and fall under the highest-priority encryption rule, so decrypt only for authorised readers.
    - Never expose secrets, token hashes or other users' emails beyond existing visibility rules.
    - Rate-limit and paginate the endpoints.
  - **Tests:**
    - A user sees all and only their own entries.
    - A non-admin without the grant gets 403/404 on the full log.
    - The auditor grant gives read-only access and nothing else.
    - The credential kind and key name are correct for UI, REST, MCP and system actions.

## Projects

- [ ] **Service desk projects with customer accounts**
  - Off by default. Only the site operator can turn the feature on for the site (instance setting, audited). While it is off, no project can be made a service desk and no customer account can be created.
  - **Customer accounts** are a separate kind of account, not a project role:
    - they do not count against the site's account users (any user limit or licensed count, once one exists), and reports of user counts list them separately;
    - they can only reach service desk projects they belong to: never ordinary projects, boards, OQL over other projects, the user directory, @mention autocomplete or admin pages;
    - they can sign up or be invited per service desk (decide whether self-sign-up is a project setting), and can sign in like a user (password or SSO);
    - their email addresses and names fall under the highest-priority PII encryption rule, like any user's.
  - **Per-project visibility setting** for customers:
    - *own tickets*: a customer sees only the tickets they filed or have been CC'd on;
    - *shared*: a customer sees all of the project's tickets (e.g. one customer organisation per project). Decide whether an organisation-level middle ground is wanted.
  - **CC:** the reporter or an agent can CC other customers (and decide whether arbitrary email addresses, which would then be invited or tokenised into `pi_values`). CC grants visibility under *own tickets*; removing a CC revokes it. Decide how CC relates to the existing watchers (`work::watchers`).
  - **What customers see on a ticket:** the summary, description, public comments and a simplified status. Internal comments, history, fields marked internal, assignee details and other customers' identities beyond CCs stay hidden. Agents (project members) see everything and choose public or internal per comment.
  - **Enforcement in one place:** extend `project_role_of` (or a sibling SQL function) so every visibility query, search, export, event stream, notification and MCP/REST path applies the customer rule. A customer must never learn that a hidden ticket exists (404, not 403; counts and search results exclude it).
  - **Tests:**
    - With the operator setting off, customer creation and service desk projects are refused.
    - Customers are excluded from the user count.
    - Under *own tickets*, a customer sees exactly their filed and CC'd tickets across issue reads, lists, search, OQL, the activity feed, live events, notifications and exports.
    - Internal comments and fields never reach a customer.
    - Losing a CC or a membership revokes access immediately, including open event streams.

## Platform

- [ ] **Multi-tenant support on a wildcard domain**
  - The platform operator (owner of the top domain) configures a base wildcard domain, e.g. `*.oxidocket.example`.
  - Each tenant gets its own site at `<site-name>.<base-domain>`, fully isolated from other tenants (data, users, settings, exports).
  - Site owners choose a site name that is:
    - at least 3 characters long;
    - unique across all tenants, including names still reserved by an active redirect;
    - a valid DNS label (lowercase letters, digits, hyphens; no leading or trailing hyphen). Reserved names such as `www`, `api` and `admin` are not allowed.
  - Renaming a site:
    - A site owner may rename the site at most once every 30 days, and only to a unique name.
    - The old name redirects (HTTP 301/308, keeping the path and query) to the new name for a grace period. The operator sets that period in tenant management: 30, 90, 180 or 365 days.
    - The old name cannot be claimed by another tenant while its redirect is active. Decide whether it is released afterwards.
    - Audit every rename, and show the site owner when they can next rename and when the redirect ends.
  - Tenant management (operator-only): list, create, suspend and delete tenants; set the base domain and the redirect period.
  - Open questions:
    - Schema-per-tenant or a `tenant_id` column with row-level security.
    - How SSO (SAML/OIDC callback URLs) and session cookies are scoped per subdomain.
    - Wildcard TLS certificates.
    - Whether portability exports work per tenant.

- [ ] **Multi-region tenant router**
  - An edge router sends each request for `<site-name>.<base-domain>` to the cluster that hosts that tenant, so tenants can live in different regions (e.g. for data residency or latency).
  - Keep a tenant → cluster/region registry, owned by tenant management. The router caches it and invalidates the cache on change. The router stays stateless and can be scaled horizontally.
  - Handles:
    - HTTP and the long-lived connections the UI uses for live updates (server-sent events);
    - the old-name redirects from site renames;
    - suspended tenants and unknown site names.
  - Operators choose a tenant's region at creation and can move it to another region later. A move:
    - exports the tenant, imports it in the target region (reusing portability), switches the route, then cleans up the source;
    - keeps writes consistent during the cutover, with a brief read-only window.
  - Security:
    - TLS ends at the router, or is passed through.
    - The router-to-cluster hop is authenticated (mTLS or signed headers), so a cluster only trusts tenant routing from the router.
    - A cluster refuses requests for tenants it does not host.
  - Health checks, per-region metrics, and a clear error page when a region is down. No silent failover for single-homed data.
  - Open questions: build it in Rust (axum/hyper, part of this workspace) or use Envoy/a gateway driven by the registry; and whether to use DNS-level routing (per-tenant CNAMEs) instead of, or alongside, the router.
