# TODO

A stopgap until OxiDocket tracks its own issues. When that happens, import
these items as issues and delete this file.

## Highest priority

- [ ] **Encrypt personally identifying information and user-provided API keys in the database**
  - Rule: PII and user-supplied secrets are **always** encrypted at rest by the application, never stored as plaintext. Disk or database encryption alone does not count.
  - **Done (December 2026, `feat/encrypt-email`):**
    - email addresses (`users.email_ct` plus the `email_bidx` blind index);
    - SSO identities (`users.external_id_ct` plus `external_id_bidx`);
    - staged export and import archives (`portability_chunks`) and stored import analyses;
    - email-shaped login-limiter keys;
    - emails and SSO subjects in audit entries;
    - a mandatory `OXIDOCKET_SECRET_KEY`, checked against every sealed store at start.

    The shared code is in `crate::crypto` and `users::sealed`.
  - PII still stored in plaintext (audit this list and keep it complete):
    - `users`: `display_name`, `username`, `avatar_url`;
    - `sessions`: `ip`, `user_agent`;
    - `login_attempts`: `ip`, and the usernames typed at login;
    - `audit_log`: payloads that copy names or IPs;
    - notification and @mention text, and any other place that copies a user's name.
  - User-provided API keys (third-party credentials users store for integrations): always encrypted, write-only through the API, never returned, logged or exported in plaintext.
  - Approach:
    - Reuse `sso::secrets`: XChaCha20-Poly1305, with associated data that ties each ciphertext to its table, column and row id so ciphertexts cannot be swapped. Generalise it into a shared module (DRY).
    - For columns that need equality lookup or uniqueness (email, username, `external_id`, `login_attempts` keys), add a keyed blind index: an HMAC-SHA-256 of the normalised (lowercased) value, under a key separate from the encryption key. Move the unique indexes onto it.
    - Encrypt and decrypt in the repository layer, so handlers never see ciphertext. Add a type, e.g. `Encrypted<T>`, that cannot be bound to SQL as plaintext by mistake.
    - Key management:
      - a versioned keyring (key id in the ciphertext header);
      - an online re-encryption job for key rotation;
      - KMS/Vault or a Kubernetes Secret as key sources;
      - fail closed at startup if keys are missing;
      - a per-tenant data key once multi-tenancy lands.
  - Migration: a resumable background job encrypts existing rows, then drops the plaintext columns. Prove with tests that no plaintext PII remains, for example by scanning `pg_dump` output for known fixture values.
  - Knock-on effects to resolve:
    - admin user search and the @mention autocomplete (no more `ILIKE` on names; use exact matching via the blind index, or a decrypted in-memory index);
    - sorting by name;
    - search;
    - exports, which need a policy for whether archives carry decrypted PII and whether archives are encrypted themselves;
    - logs, which must never print decrypted PII.
  - Tests:
    - a test that fails if a new migration adds a PII-looking column without marking it encrypted;
    - tampered ciphertexts and wrong-row associated data are rejected.
  - Document the threat model in `docs/ARCHITECTURE.md` and the keys in `docs/operations.md`.

- [ ] **Detect personal information in free text and replace it with pointers to an encrypted PI table**
  - Why: issue descriptions, comments and other free text are full of email addresses pasted in by users. Today they are stored as plaintext, which defeats column encryption. Under the GDPR (and similar EU rules) we must protect them and be able to erase them.
  - **Detect at write time, and replace.**
    - When text is saved, find email addresses in it and replace each with an opaque reference such as `{{pi:<uuid>}}`. The exact syntax is to be decided; it must be unambiguous, safe in Markdown, and impossible for users to forge so that it points at someone else's entry.
    - The value goes into a new `pi_values` table:
      - the value encrypted with `crate::crypto`, with associated data binding it to the table and row id;
      - a blind index of the normalised value, for exact search and deduplication;
      - the kind (`email` to start with);
      - the owning project or scope, for access checks and erasure.
    - If the address belongs to a known user, consider a user reference (`{{user:<id>}}`) instead. Their email then lives only in `users`, and visibility rules decide whether it is shown.
    - Design the mechanism for more kinds later: phone numbers, IBANs, national ids, IP addresses.
  - **Interpolate at read time.** Virtually every text field must support it.
    - Fields:
      - issue summaries, descriptions and comments;
      - custom-field text;
      - project and workflow descriptions;
      - attachment names;
      - issue history (old and new values);
      - notification and @mention text;
      - outgoing email bodies;
      - webhooks and SSE event payloads;
      - MCP tool results;
      - search snippets.
    - One shared module resolves references in batches, so there are no N+1 lookups.
    - The REST API returns interpolated text by default, plus an option for the raw form. Edits round-trip: the UI edits the interpolated text and re-tokenises it on save, without creating duplicate rows.
    - A reader who can see the issue sees the value. Decide whether some kinds are masked by default.
  - **Erasure (the GDPR right to be forgotten).** Deleting or crypto-shredding a `pi_values` row redacts the value everywhere it is referenced (for example "[removed]"), without rewriting every text field.
    - Provide an admin flow to find and erase all PI matching an address, by blind-index lookup across every field.
    - Audit the erasure without recording the value.
  - **Search and OQL.** An exact email in a text search matches through the blind index. Substring search inside PI values is not supported, or only through the admin decrypt-and-filter path.
  - **Edge cases:**
    - addresses inside code blocks, inline code, URLs (`mailto:`), and quoted email headers;
    - obfuscated forms ("name at example dot com"): decide whether to detect them;
    - false positives such as `user@host` in logs or `npm` package specs like `@scope/pkg@1.0`;
    - very large pastes;
    - concurrent edits.
  - **Migration.**
    - A resumable backfill tokenises existing text, issue history and notifications.
    - Prove nothing is left with the same scan as the email encryption work: `pg_dump` contains no fixture addresses.
  - **Exports.** Archives carry the user's data, so decide whether they carry interpolated text or tokens plus the PI values. The import → export round-trip must stay byte-identical.
  - **Compliance.** Record it in a DPIA-style section of `docs/ARCHITECTURE.md` (data minimisation, purpose, retention and erasure), and test every field listed above.

- [ ] **Revisit: problems found while encrypting email addresses** (`feat/encrypt-email`, December 2026 review)
  - Still open: accepted for now and documented, to revisit.
    - **Clears made during a rolling upgrade are lost.** An address cleared on a pod still running the previous release reappears on new pods, and login by it still works. No cheap guard was found; the clear must be redone after the rollout.
    - **SSO sign-in fails on old pods during the rollout.** After 0106, old pods cannot find SSO-only users (`external_id` is cleared), and those users have no password.
    - **Exports cross versions badly during the rollout.** An old pod downloading a new pod's export gets ciphertext. A new pod refuses an old pod's unsealed export with 409 ("export again"), and the purge deletes it.
    - **Email matching uses simple lowercasing, not a full Unicode case fold.** For example, Greek `ας@` and `ασ@` count as different addresses (Postgres `lower()` treated them as the same). Fix when an age-gated case-folding crate is acceptable.
    - **Imported `external_id` values without the `<provider-uuid>:` prefix** have no provider part, so unlink and the provider guards cannot see them. Only a hand-edited archive can produce one. Reject or normalise on import.
    - **The doctor's `email_encryption` check decrypts every address on each call** (about 65–77 ms at 50,000 users). It is admin-only, not a probe endpoint.
    - **Admin email-fragment search is a per-pod decrypt-and-filter cache**, held for at most 60 s and invalidated by events. A change made outside the app (raw SQL) stays matchable until that 60 s bound. Above 250,000 users the cache is bypassed and every search is a full scan. Revisit for large instances, and for display names once they are encrypted.
    - **The rest of the `GET /users?q=` query** (`ILIKE` on username and display name, plus the count) dominates warm search time. Not optimised yet.
    - **Contract step pending.** Drop the plaintext `users.email` and `users.external_id` columns, now guarded by `CHECK (... IS NULL)`, in the next release.
    - **Not yet supported:** key rotation, a versioned keyring, and per-tenant keys. The sealed format keeps a version byte so they can be added.
  - Found and fixed during review (kept so regressions can be checked):
    - Export archives (`portability_chunks`) were stored in the database unencrypted. The raw-data scan missed it because zstd compression hid the addresses.
    - Email-shaped SAML NameIDs were stored in plaintext in `users.external_id` and in SSO audit entries (link, unlink, refused login).
    - A wrong but valid key started normally. It allowed duplicate addresses (the blind index differed) and left data sealed under two keys. Then the key check accepted a wrong key on the upgrade path, because it only sampled emails while SSO secrets were already sealed. The key is now checked against every sealed store.
    - With `OXIDOCKET_DB_MAX_CONNECTIONS=1`, every start failed: the backfill held a pooled connection while asking for more.
    - Old pods kept writing plaintext login-limiter keys, unsealed archives and raw SSO subjects during a rollout, and nothing purged them under Helm (`SKIP_MIGRATIONS`).
    - Migrations 0105 and 0106, and the guard DDL, took `ALTER TABLE users` with no or long lock timeouts. They stalled every `users` query cluster-wide for up to about 60 s behind a long reader.
    - An unsealed export was served as HTTP 200 with 0 bytes.
    - Admin email-fragment search was about 100–119 ms end to end at 50,000 users, against the builder's reported 45–49 ms. Now cached.
    - Mutation testing exposed checks no test covered: AAD and blind-index contexts for `external_id`, startup purge wiring, the key check on the `SKIP_MIGRATIONS` path, and DN subject redaction.
    - Round 3: the key probe treated any staged archive chunk starting with `0x01` as sealed. Plain zstd chunks from the previous release start with it about 1 in 256 times, which refused the instance's own key on upgrade. Also: the 7-day redaction window missed rollbacks longer than a week; a failed cleanup aborted pod start; a flaky advisory-lock test; untested hourly cleanup wiring.
    - Rounds 4–5: the high-water mark that replaced the 7-day window could still skip a row for good (`at` is the transaction start and ids are assigned at insert, not at commit). It was replaced by redaction by predicate, backed by partial indexes. Also: the first full-history redaction delayed readiness; `CREATE INDEX CONCURRENTLY` waited without bound behind open writers; the wrong-key refusal claimed "nothing was changed" after purging archives.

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
    - After a rollback to a release before 0108, MCP-only keys stop working until the upgrade is redone (by design).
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
