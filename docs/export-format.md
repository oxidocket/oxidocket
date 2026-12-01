# OxiDocket archive format, version 1

This is the normative description of the files OxiDocket writes on export and
reads on import. The implementation is `crates/oxidocket/src/portability/`
(`format.rs` for records, `archive.rs` for the container). For how to use
exports and imports, see [data-ownership.md](data-ownership.md).

## Container: `.tar.zst`

An archive is a **POSIX ustar tar file compressed with Zstandard**
(`oxidocket-<project key or "instance">-<YYYYMMDDTHHMMSSZ>.tar.zst`).

We picked tar + zstd over zip because:

- **Streaming.** Tar is read and written front to back. No central directory
  sits at the end of the file, so nothing needs seeking, and the manifest can
  come first.
- **A smaller attack surface.** Zip has two descriptions of each member (local
  header and central directory) that can disagree. Its per-member compression
  methods, encryption flags and extra fields each need handling. Tar has one
  header per member, and the whole stream has a single compression layer that
  is easy to cap.
- **Better compression** for NDJSON than deflate, at a speed suited to
  background jobs.
- **Ubiquitous tools.** `tar --zstd -xf file.tar.zst` (GNU tar 1.31+), plain
  `tar -xf` on macOS and the BSDs (libarchive detects zstd), and Windows 11's
  built-in archive support. `zstd -d` then `tar -xf` works anywhere.
- **Well-known crates:** `tar` (0.4) and `zstd` (0.14, the reference libzstd).

Writers produce byte-for-byte deterministic tar streams:

| Header field   | Value                                       |
|----------------|---------------------------------------------|
| format         | ustar                                       |
| type           | regular file (`0`)                          |
| mode           | `0644`                                      |
| uid / gid      | `0` / `0`, user and group names empty       |
| mtime          | `0` (the export time is in the manifest)    |

Member order: `manifest.json` first, then the entity files in the order of the
table below. Every entity file is always present, empty when there are no
records. The tar stream is compressed with zstd level 12 as one frame.

The compressed bytes are deterministic for a given libzstd version. They are
not guaranteed across libzstd versions, and the manifest's `created_at`
changes the stream anyway. **Compare archives by their members**, not by the
`.tar.zst` bytes: identical data gives byte-identical member files.

## `manifest.json`

```json
{
  "format": "oxidocket-archive",
  "format_version": 1,
  "oxidocket_version": "0.1.0",
  "scope": { "kind": "project", "project_key": "OXI" },
  "created_at": "2026-11-30T20:15:03.123456Z",
  "includes": { "emails": true, "password_hashes": false },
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
| `format_version`    | Integer schema version of every file in the archive (this document: `1`). |
| `oxidocket_version` | The server version that wrote it (informational). |
| `scope.kind`        | `project` (one project and the people it references) or `instance` (everything). |
| `scope.project_key` | Project scope only: the key at export time. |
| `created_at`        | Export time (RFC 3339, UTC). |
| `includes.emails`   | User emails and external (SSO) ids are present. They are written only when an instance administrator exports. |
| `includes.password_hashes` | Password hashes are present. Instance scope only, with explicit admin opt-in. |
| `counts`            | Records per entity type. |
| `files`             | **Every other member** of the archive, with its size in bytes, line count and lowercase hex SHA-256. |

Pretty-printed JSON with keys in the order shown, followed by a newline.

## Entity files (NDJSON)

One JSON object per line, UTF-8, each line ending in `\n`, with no blank
lines. Objects are compact (no spaces) with fields in the order listed. Times
are RFC 3339 UTC with up to microsecond precision; dates are `YYYY-MM-DD`; ids
are lowercase hyphenated UUIDs. Unknown fields are an error in version 1:
adding a field requires a new format version.

| File                  | Record | Sort order |
|-----------------------|--------|------------|
| `users.ndjson`        | `id, username, display_name, email?, avatar_url, auth_source, external_id?, account?` | `id` |
| `projects.ndjson`     | `id, key, name, description, lead_id, visibility, color, icon, is_archived, transitions_restricted, issue_seq, created_by, created_at, updated_at` | `key` |
| `members.ndjson`      | `project_id, user_id, role, added_at` | `project_id, user_id` |
| `issue_types.ndjson`  | `id, project_id, name, description, icon, color, level, position, created_at` | `project_id, position, id` |
| `statuses.ndjson`     | `id, project_id, name, category, color, position, created_at` | `project_id, position, id` |
| `transitions.ndjson`  | `project_id, from_status_id, to_status_id` | all three |
| `issues.ndjson`       | `id, project_id, number, type_id, status_id, summary, description, priority, assignee_id, reporter_id, labels, due_date, estimate, parent_id, rank, created_at, updated_at, resolved_at` | `project_id, number` |
| `comments.ndjson`     | `id, issue_id, author_id, body, created_at, updated_at` | `issue_id, created_at, id` |
| `links.ndjson`        | `id, source_id, target_id, kind, created_by, created_at` | `id` |
| `watchers.ndjson`     | `issue_id, user_id, added_at` | `issue_id, user_id` |
| `history.ndjson`      | `issue_id, actor_id, at, field, old_value, new_value` | `issue_id, at`, then original order |

Field notes:

- **users:** `email` and `external_id` are omitted unless `includes.emails` is
  set. `account` appears only in instance archives:
  `{is_admin, is_active, preferences, created_at, updated_at, last_login_at, password_hash?}`.
  `password_hash` (an Argon2 PHC string) appears only when
  `includes.password_hashes` is set. A project archive holds exactly the users
  its records reference: lead, creator, members, assignees, reporters, comment
  authors, link creators, watchers and history actors.
- **projects:** `visibility` is `private` or `internal`. `issue_seq` is the last
  issue number ever allocated, so deleted numbers are never reused.
- **members:** `role` is `viewer`, `member` or `admin`.
- **statuses:** `category` is `todo`, `in_progress` or `done`.
- **issue_types:** `level` orders the hierarchy: a parent's level is greater
  than its child's (Epic 1 > Story/Task/Bug 0 > Sub-task -1).
- **issues:** `priority` is `lowest`, `low`, `medium`, `high` or `highest`.
  `rank` is a 12-character base-36 string, and issues sort by plain string
  comparison of it. `description` is raw Markdown. `labels` keeps its stored
  order.
- **links:** `kind` is `blocks`, `relates` or `duplicates`, stored once per
  pair, as `source` *kind* `target`. In project archives, links to issues
  outside the project are left out.
- **history:** `old_value` and `new_value` are copied verbatim. They embed
  names (and ids) as they were at the time of the change, for example
  `{"id": "...", "name": "In Review", "category": "in_progress", "color": "#a855f7"}`.
  The importer never rewrites them. Their object keys are in Postgres `jsonb`
  order, which is canonical.

Not exported: sessions, API tokens, the audit log, jobs and pending exports.
These are operational data of one instance, not user data.

## Import rules

A reader must, before using any data:

1. **Bound the work.** Reject uploads over the size limit and stop
   decompressing once the output passes
   `min(OXIDOCKET_IMPORT_MAX_UNCOMPRESSED_BYTES, max(16 MiB, OXIDOCKET_IMPORT_MAX_RATIO × compressed size))`.
   Also reject a member whose declared size exceeds that cap.
2. **Accept only safe members.** Accept regular files only (no links,
   devices or directories). Names must match `^[a-z][a-z0-9_]{0,63}\.(ndjson|json)$`:
   no directories, so no path traversal. Reject duplicates and more than 256
   members. Never write members to disk.
3. **Verify integrity.** The manifest lists exactly the other members, and each
   one's SHA-256 and size match. A mismatch means the archive is corrupted or
   tampered with.
4. **Upgrade.** If `format_version` is older than the reader's, run the
   upgrade steps in order (see below). If it is newer, refuse and ask the
   operator to upgrade OxiDocket.
5. **Parse strictly.** Malformed JSON, unknown fields or invalid enum values
   are errors that name the file and line.
6. **Check references.** Every id a record refers to must exist in the
   archive, inside the same project.

Member files that a reader does not know about are listed in the manifest.
They may hold future entity types such as `sprints.ndjson`, `boards.ndjson`,
`filters.ndjson` or `attachments.ndjson`. Their hashes are still verified, and
then they are **ignored with a warning** in the dry-run plan.

## Versioning and upgrades

`format_version` covers the container and every file. A change that a version
1 reader cannot parse losslessly bumps the version: a new field, a new file
that must not be ignored, or a changed meaning. Each new version adds one
upgrade step to `format::UPGRADES`, where `UPGRADES[i]` turns version `i + 1`
into `i + 2`. A step rewrites the manifest (as JSON) and member files in
memory. Readers therefore only ever parse the current version, and archives
from any older version stay importable. Hashes are verified on the original
bytes, before any upgrade.

## Round-trip guarantee

Export, then import into an empty instance, then export again gives identical
member files. Only the manifest's `created_at` differs, along with the ids of
accounts that were **matched** to existing local accounts (for example the
importing administrator): those take the local account's id and profile. This
is enforced by `tests/portability.rs` for both scopes.
