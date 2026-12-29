# OxiDocket archive format, version 2

This document defines the files OxiDocket writes on export and
reads on import. The implementation is `crates/oxidocket/src/portability/`
(`format.rs` for records, `codec.rs` for the container). For how to use
exports and imports, see [data-ownership.md](data-ownership.md).

## Container: `.tar.zst`

An archive is a **POSIX ustar tar file compressed with Zstandard**. Its name
is `oxidocket-<project key, "<key>-and-N-more", "instance" or "space">-<YYYYMMDDTHHMMSSZ>.tar.zst`.

We chose tar + zstd over zip because:

- **Streaming.** Tar is read and written front to back, with no central
  directory at the end, so the manifest comes first. Export, upload, dry run
  and import all work as streams in bounded memory, whatever the archive
  size.
- **A smaller attack surface.** Zip describes each member twice (local header
  and central directory), and the two can disagree. It also has per-member
  compression methods, encryption flags and extra fields. Tar has one header
  per member, and the whole stream has one compression layer that is easy to
  cap.
- **Better compression** for NDJSON than deflate, at a speed that suits
  background jobs.
- **Common tools.** `tar --zstd -xf file.tar.zst` (GNU tar 1.31+), plain
  `tar -xf` on macOS and the BSDs, Windows 11's archive support, or
  `zstd -d` then `tar -xf` anywhere.
- **Well-known crates:** `tar` (0.4) and `zstd` (0.14, the reference libzstd).

Writers produce byte-for-byte deterministic tar streams:

| Header field   | Value                                       |
|----------------|---------------------------------------------|
| format         | ustar                                       |
| type           | regular file (`0`)                          |
| mode           | `0644`                                      |
| uid / gid      | `0` / `0`, user and group names empty       |
| mtime          | `0` (the export time is in the manifest)    |
| size           | octal; from 8 GiB in the binary form of GNU tar |

`manifest.json` comes first, followed by every entity file in the order of
the table below. Every entity file is always present, empty when there are
no records. The exceptions are `notification_settings.ndjson` and
`sealed_spaces.ndjson`, which only instance archives contain. The tar stream ends with two zero blocks and is compressed with
zstd level 12 as one frame, with smaller tables than the level has.

**What "deterministic" means here:** exporting the same data produces byte-identical
*entity files*. The manifest differs only in `created_at`, and the
compressed `.tar.zst` bytes differ too, because the manifest is part of the
stream. Compare archives by their members, not by their compressed bytes.
OxiDocket's tests do exactly that.

## `manifest.json`

```json
{
  "format": "oxidocket-archive",
  "format_version": 2,
  "oxidocket_version": "0.1.0",
  "scope": { "kind": "project", "project_keys": ["OXI"] },
  "created_at": "2026-11-30T20:15:03.123456Z",
  "includes": { "emails": false, "password_hashes": false },
  "counts": { "comments": 3, "history": 7, "issue_types": 5, "issues": 4, "...": 0 },
  "files": {
    "comments.ndjson": { "bytes": 812, "records": 3, "sha256": "9f2c…" },
    "...": {}
  }
}
```

| Field               | Meaning |
|---------------------|---------|
| `format`            | Always `oxidocket-archive`. |
| `format_version`    | Integer schema version of every file in the archive (this document: `2`). |
| `oxidocket_version` | The server version that wrote it (informational). |
| `scope.kind`        | `project` (one or more projects and the people they reference) `instance` (everything), or `space` (one personal project, exported by its owner). |
| `spaces_key`        | Instance scope only: which key the personal projects are sealed with (see [Sealed personal projects](#sealed-personal-projects)). It says nothing about the key itself. |
| `scope.project_keys`| Project scope only: the exported projects' keys at export time. |
| `created_at`        | Export time (RFC 3339, UTC). |
| `includes.emails`   | User emails are present. In project archives they are matching hints only, and only instance administrators can include them. |
| `includes.password_hashes` | Password hashes are present (instance scope, explicit admin opt-in). |
| `counts`            | Records per entity type. |
| `files`             | **Every other member** of the archive, with its size in bytes, line count and lowercase hex SHA-256. |

The manifest is pretty-printed JSON with keys in the order shown, followed
by a newline.

## Entity files (NDJSON)

Each file has one JSON object per line, in UTF-8. Every line ends in `\n`
and there are no blank lines. Objects are compact (no spaces), with fields in
the order listed. Times are RFC 3339 UTC with up to microsecond precision;
dates are `YYYY-MM-DD`; ids are lowercase hyphenated UUIDs. Unknown fields
are an error, so adding a field requires a new format version.

| File                        | Record | Sort order |
|-----------------------------|--------|------------|
| `users.ndjson`              | `id, username, display_name, email?, avatar_url, auth_source?, external_id?, account?` | `id` |
| `instance_settings.ndjson`  | `settings, local_login_enabled` (instance scope; one record) | — |
| `auth_providers.ndjson`     | `id, kind, name, enabled, position, config, created_at, updated_at` (instance scope) | `id` |
| `projects.ndjson`           | `id, key, name, description, lead_id, visibility, color, icon, is_archived, transitions_restricted, tickets_enabled, pages_enabled, tickets_public, pages_public, issue_seq, created_by, created_at, updated_at` | `key` (byte order) |
| `spaces.ndjson`             | `id, name, owner_id, visibility, created_at, updated_at` (`space` scope; one record) | `id` |
| `members.ndjson`            | `project_id, user_id, role, added_at` | `project_id, user_id` |
| `issue_types.ndjson`        | `id, project_id, name, description, icon, color, level, position, created_at` | `project_id, position, id` |
| `statuses.ndjson`           | `id, project_id, name, category, color, position, created_at` | `project_id, position, id` |
| `transitions.ndjson`        | `project_id, from_status_id, to_status_id` | all three |
| `attachments.ndjson`        | `id, project_id, content_id, uploaded_by, name, size_bytes, sha256, created_at` | `project_id, id` |
| `pages.ndjson`              | `id, short_id, project_id, parent_id, slug, slug_is_custom, rank, version, created_by, updated_by, created_at, updated_at, deleted_at, deleted_by, trash_root_id` | `project_id, id` |
| `issues.ndjson`             | `id, project_id, number, type_id, status_id, summary, description, priority, assignee_id, reporter_id, labels, due_date, estimate, parent_id, rank, created_at, updated_at, resolved_at` | `project_id, number` |
| `comments.ndjson`           | `id, issue_id, author_id, body, created_at, updated_at` | `issue_id, created_at, id` |
| `links.ndjson`              | `id, source_id, target_id, kind, created_by, created_at` | `id` |
| `watchers.ndjson`           | `issue_id, user_id, added_at` | `issue_id, user_id` |
| `history.ndjson`            | `issue_id, actor_id, at, field, old_value, new_value` | `issue_id, at`, then original order |
| `boards.ndjson`             | `agile::import::BoardRecord`: `id, project_id, name, kind, filter, filter_oql, swimlanes, ordering, allow_parallel_sprints, hide_done_after_days, sprint_manager_role, sprint_seq, version, created_by, created_at, updated_at` | per project (by key), `created_at, id` |
| `board_columns.ndjson`      | `id, board_id, name, position, min_wip, max_wip, wip_enforce, status_ids` | per project, board, `position` |
| `board_ranks.ndjson`        | `board_id, issue_id, rank` | per project, board, `rank` |
| `sprints.ndjson`            | `id, board_id, project_id, number, name, goal, state, start_date, end_date, started_at, completed_at, committed_count, committed_points, completed_count, completed_points, incomplete_count, incomplete_points, snapshot, created_by, created_at, updated_at` | per project, `board_id, number` |
| `sprint_issues.ndjson`      | `issue_id, sprint_id, project_id, added_at` | per project, `sprint_id, issue_id` |
| `saved_filters.ndjson`      | `id, owner_id, name, description, oql, visibility, project_id, created_at, updated_at` | `id` |
| `saved_filter_stars.ndjson` | `user_id, filter_id, starred_at` | `filter_id, user_id` |
| `notification_settings.ndjson` | `user_id, mentioned, assigned, commented, updated, resolved, updated_at` (instance scope) | `user_id` |
| `page_versions.ndjson`      | `id, page_id, version, title, body, author_id, created_at` | `page_id, version` |
| `attachment_data.ndjson`    | `content_id, seq, data` | `content_id, seq` |
| `sealed_spaces.ndjson`      | `space_id, owner_id, seq, last, data` (instance scope) | `space_id, seq` |

Field notes:

- **users:**
  - **Project archives** hold exactly the users their records reference:
    lead, creator, members, assignees, reporters, comment authors, link
    creators, watchers and history actors. Each record carries only what a
    placeholder account keeps (`id`, `username`, `display_name`,
    `avatar_url`), plus `email` on request as a hint for matching existing
    accounts.
  - **Instance archives** add `auth_source` (`local`, `ldap`, `oidc`,
    `saml`), `external_id` (the identity provider's subject) and `account`:
    `{is_admin, is_active, preferences, created_at, updated_at, last_login_at, password_hash?}`.
    `password_hash`, an Argon2 PHC string, appears only when
    `includes.password_hashes` is set.
- **instance_settings:** `settings` is the administration settings document,
  normalized with every key present (instance name, banner, signup policy,
  default theme and visibility, session and maximum API token lifetime,
  maintenance). `local_login_enabled` is the
  username/password sign-on switch.
- **auth_providers:** single sign-on providers. `config` holds non-secret
  settings only. Secrets (LDAP bind password, OIDC client secret, SAML SP
  private key) are never exported and must be entered again after an import.
- **projects:** `visibility` is `private` or `internal`. `issue_seq` is the
  last issue number ever allocated, so deleted numbers are never reused.
  `tickets_enabled` and `pages_enabled` are the areas that are on. What an area
  holds is in the archive also when it is off. `tickets_public` and `pages_public`
  say what [everyone can read](public-access.md). In an archive without them, both
  are `false`.
- **members:** `role` is `viewer`, `member` or `admin`.
- **spaces, and `project_id`:** the format calls personal projects `spaces`. One has members,
  files and pages like any project. In their records, `project_id` is its id.
- **attachments:** the files that a text of the project refers to: a
  description, a comment or any version of a page. Files that no text uses are
  left out. `sha256` and `size_bytes` are those of the whole file. The media type
  is not in the archive, because an import finds it from the bytes again. Nor are
  previews: they are made again when somebody looks at the file.
- **attachment_data:** the bytes of the files, in pieces of at most 1 MiB (every
  piece but the last has exactly that), in standard base64 with padding. `seq`
  counts from 0 without gaps. Copies of a file have the same `content_id`, and
  their bytes are there once.
- **pages:** a page is in the trash if `deleted_at` is set. `trash_root_id` is then
  the page that was moved to the trash and took this one along (or the page
  itself). `short_id` is the id in links (`/p/<short_id>`). `version` is the
  current version: its title and body are those of the page, and only
  `page_versions` has them.
- **page_versions:** the numbers of the versions of a page can have gaps.
- **statuses:** `category` is `todo`, `in_progress` or `done`.
- **issue_types:** `level` orders the hierarchy, and a parent's level is
  greater than its child's (Epic 1 > Story/Task/Bug 0 > Sub-task -1).
- **issues:**
  - `priority` is `lowest`, `low`, `medium`, `high` or `highest`.
  - `rank` is a 12-character base-36 string, and issues sort by plain string
    comparison of it.
  - `description` is raw Markdown.
  - `labels` keeps its stored order.
- **links:**
  - `kind` is `blocks`, `relates` or `duplicates`. Each link is stored once,
    as `source` *kind* `target`.
  - An archive keeps only links whose two ends are both in it. Export
    several projects together to keep the links between them. The export
    job's result reports how many links to other projects were left out.
- **history:** `old_value` and `new_value` embed names and ids as they were
  at the time of the change, for example
  `{"id": "...", "name": "In Review", "category": "in_progress", "color": "#a855f7"}`.
  Their object keys are in Postgres `jsonb` order, which is canonical.

- **boards, columns, ranks, sprints, sprint issues:** written by
  `agile::import::export_project` for each exported project, in
  project key order. Completed sprints keep their snapshot; burndown,
  velocity and flow reports replay history by id. When an import assigns new
  ids, it also updates the ids inside filters, snapshots and `sprint`/`status`
  history values, and it rewrites the project key in board OQL (see saved
  filters).
- **saved filters:** project archives carry only filters shared with an
  exported project (`visibility: project`) and their stars; instance archives
  carry every filter. On import, the OQL is validated.
  If a project is renamed, its key is updated in the values of `project`,
  `key` and `parent` conditions, in any letter case. Quoted text searched in
  other fields is not changed. If the owner already uses the filter's name on
  this instance, the filter is imported as `… (imported)`.

- **notification settings:** which notifications each person wants (one
  switch per reason; a person without a record gets every kind). Instance
  archives only: project archives leave the file out entirely. Older readers ignore this file with a warning and lose
  only these settings. For that reason the file did not need a new format
  version.

**Instance-only data.** A project archive must not contain instance settings,
SSO providers, users' `account`/`auth_source`/`external_id`, saved filters
that are not shared with a project, notification settings, or personal projects. The
archive of a personal project holds that project, its members, files and pages, and the
names of the people they refer to, but nothing else. An instance archive must not
contain a personal project that is not sealed. OxiDocket refuses such an archive on upload
(422, with the file and line) and again at apply, whatever the plan said.

Not exported: sessions, API tokens, the audit log, jobs, pending exports,
the outgoing email settings, invitations and notifications (the inbox). These are operational or short-lived data of one
instance, not user data. Of personal projects, names on hold and who opened one are
not exported either. Notifications only show recent activity, which the
archived issues, comments and history already contain.

## Sealed personal projects

An instance archive holds the personal projects of everyone, but whoever makes the
archive may not read them (see [Personal projects](personal-projects.md)). So they
are encrypted, in `sealed_spaces.ndjson`. The archive shows the id of each personal project,
the id of its owner, and how much it holds in total. It does not show its name,
whom it is shared with, or how many pages or files it has.

**The content.** Each personal project is one stream of lines:

1. `#people`, then a JSON object in one line: the id of the owner and of each
   member, each with two digests in hexadecimal:
   - `record`: the SHA-256 digest of their account in `users.ndjson` (id, username,
     email, sign-on source and identity, whether it is active, password hash).
   - `sign_on`: of how they sign on (id, email, sign-on source and identity, password
     hash), also if the archive leaves some of it out. This is an HMAC-SHA-256 with a key
     derived from `OXIDOCKET_SECRET_KEY`.
2. For each of `spaces`, `members`, `attachments`, `pages`, `page_versions` and
   `attachment_data`, in this order: a line with `#` and the file name (such as
   `#pages.ndjson`), then the records as described above.

**The blocks.** The stream is cut into blocks of 1 MiB. `seq` counts them from 0, and
`last` is `true` for the last one. `data` is the block, encrypted with
XChaCha20-Poly1305, in base64: a version byte, the nonce of 24 bytes, and the
ciphertext with its tag.

- The key is derived from `OXIDOCKET_SECRET_KEY` for this purpose alone.
- Each block is bound to `space_id`, `owner_id`, `seq`, `last` and the nonce of the
  block before it. Blocks that are changed, moved, left out, or taken from another
  project or from another version of the same project do not open.
- **A whole sealed personal project from an older archive does open** in a newer one, if the
  accounts of its people have not changed since. It brings back what the project held then, and
  shares it with the people it was shared with then, also those who were removed since. An
  importer cannot detect this. So protect old archives like new ones.
- The nonce is computed from all of these and the content. So the same data gives the
  same bytes again (see [Round-trip guarantee](#round-trip-guarantee)), and equal
  pages in two projects look different.

**To import them**, an instance needs the same secret key. It compares `manifest.spaces_key`
with its own. If they differ, it leaves the personal projects out, with a warning in the plan
that says how many, and imports the rest. If they are the same, every personal project must
open, and the account of its owner and of each member in `users.ndjson` must match its `record`
digest: otherwise someone could change a password in the archive and read the personal project
after the import. If not, the **whole archive is refused**, because it was changed or was not
sealed with the key it names. It is also refused if a project, or anything else outside the
personal project, has an id from inside it.

The accounts that are on the instance already count as well. One that was made there is
the same person if it has the same id. One that came with an earlier import must also have
the same `sign_on` digest: otherwise someone could first import an account with the id of
the owner and a password that they know, and then a genuine archive. If it differs for the
owner, the personal project is left out. If it differs for a member, it is not shared with them.

## Import rules

Before it uses any data, a reader must:

1. **Bound the work.**
   - Refuse uploads over the size limit.
   - Refuse more records (without history and the bytes of files) than
     `OXIDOCKET_IMPORT_MAX_RECORDS`.
   - Refuse zstd frames that need a window larger than 16 MiB (for example
     archives made with `zstd --long`).
   - Stop decompressing once the output passes
     `min(OXIDOCKET_IMPORT_MAX_UNCOMPRESSED_BYTES, max(16 MiB, OXIDOCKET_IMPORT_MAX_RATIO × compressed bytes read so far))`,
     and refuse any member that declares a larger size. The ratio is not checked
     in `page_versions`, `attachment_data` and `sealed_spaces`: the versions of a page
     repeat each other, and a file can hold anything.
   - Refuse lines longer than 8 MiB.
2. **Accept only safe members.**
   - Only regular files: no links, devices or directories.
   - Names must match `^[a-z][a-z0-9_]{0,63}\.(ndjson|json)$`, so there are
     no directories and no path traversal.
   - No duplicate names and no more than 256 members.
   - `manifest.json` must come first, and entity files must follow in the
     order of the table above.
   - Only zero padding may follow the tar end-of-archive marker, and nothing
     may follow the zstd frame.
   - Never write members to disk.
3. **Verify integrity.** The manifest must list exactly the other members,
   and each one's SHA-256 and size must match. A mismatch means the archive
   is corrupted or was modified.
4. **Upgrade.** If `format_version` is older than the reader's, run the
   upgrade steps (see below). If it is newer, refuse and ask the operator to
   upgrade OxiDocket.
5. **Parse strictly.** Malformed JSON, unknown fields or invalid enum values
   are errors that name the file and line.
6. **Respect the scope.** A project archive with instance-only data (see
   above) is refused.
7. **Validate before writing.**
   - Every record passes the same field rules as interactive edits: lengths,
     colors, icons, labels, keys, estimates.
   - Every reference resolves inside the archive, within the same project.
   - Ids, numbers, ranks and names are unique.
   - Parents sit higher in the type hierarchy.
   - The pages of a project form trees, and only what is below a page in the trash
     is in the trash with it.
   - The bytes of every file are complete and have its size and SHA-256.

   OxiDocket reports each problem with its file, line, record (an issue key,
   project key or username) and field.

A file that no text uses is not imported. A text that names a file of another project
gets no access to it.

A reader may meet member files it does not know, from a future
version.
They must still be listed in the manifest. Their hashes are verified, and
then they are **ignored with a warning** in the dry-run plan.

## Versioning and upgrades

`format_version` covers the container and every file. Bump it for any change
that a reader of the current version cannot read without losing data: a new field, a new file that
must not be ignored, or a changed meaning.

Each new version adds one step to `format::UPGRADES`, where `UPGRADES[i]`
turns version `i + 1` into `i + 2`. Archives are read as streams, so a step
has two parts:

- `manifest`: rewrites the manifest (as JSON) once.
- `record`: rewrites each record (as JSON) of each file as it is read.

| Version | What changed |
|---|---|
| 1 | The first format. |
| 2 | Pages, files and personal projects: `spaces`, `attachments`, `pages`, `page_versions`, `attachment_data`, `sealed_spaces`, `manifest.spaces_key`, the scope `space`, and `tickets_enabled` and `pages_enabled` of projects (both are `true` for a version 1 archive). |

Readers therefore only ever see the current version, and archives from any
older version stay importable. Hashes are verified on the original bytes,
before any upgrade.

## Round-trip guarantee

Export a project, a set of projects or the whole instance, import it into an empty instance,
then export again. The entity files come out byte-identical. This includes the bytes of files
and, if the secret key is the same, the sealed personal projects, provided that the archives
include the password hashes (without them, people sign on in another way after the import, and
the sealed personal projects say so). The archive of a single personal project comes back
without the people it was shared with, and private. The manifest differs only in `created_at`.
Accounts that were **matched** to existing local accounts (for example the importing
administrator) differ too: they take the local account's id and profile, and references to them
are updated to match. An import never switches local sign-on off (`local_login_enabled`),
because SSO secrets are not exported. `tests/portability.rs`, `tests/portability_pages.rs` and
`tests/portability_spaces.rs` enforce this.