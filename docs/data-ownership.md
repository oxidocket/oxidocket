# Your data is yours

OxiDocket can export everything you put into it, in a documented open format,
and import it back without loss. This page covers getting your data out,
backing up, moving between instances, and leaving Jira. The archive format is
specified in [export-format.md](export-format.md).

The examples use `curl` with a personal access token (create one under
**Settings → Tokens**, or `POST /api/v1/me/tokens`):

```sh
export OXI=https://oxidocket.example.com/api/v1
export AUTH="Authorization: Bearer odk_..."
```

## Getting your data out

### One project

Project administrators can export their projects. The export runs in the
background, so you poll the job and then download the file:

```sh
curl -s -X POST -H "$AUTH" $OXI/projects/OXI/export
# {"job_id":"0192…","status_url":"/api/v1/jobs/0192…","download_url":"/api/v1/exports/0192…/download"}

curl -s -H "$AUTH" $OXI/jobs/0192…            # until "status":"succeeded" (watch "progress")
curl -s -H "$AUTH" -OJ $OXI/exports/0192…/download
# saves oxidocket-oxi-20261130T201503Z.tar.zst
```

The archive holds the project, its members, issue types, workflow (statuses
and transitions), issues, comments, links, watchers and full change history,
plus the people they refer to. Emails are included only when an instance
administrator exports, because emails are private to administrators. Links to
issues in other projects are left out.

### The whole instance

Instance administrators can export everything: all users, projects and issues.

```sh
curl -s -X POST -H "$AUTH" "$OXI/admin/export"
# Also keep local passwords working after a restore (sensitive; audited):
curl -s -X POST -H "$AUTH" "$OXI/admin/export?include_password_hashes=true"
```

Password hashes are Argon2id. They are not reversible, but anyone holding the
file can try to guess weak passwords offline. Store hash-bearing archives like
a database backup.

### What you get

The file is a normal `.tar.zst`:

```sh
tar --zstd -xf oxidocket-oxi-20261130T201503Z.tar.zst   # GNU tar; on macOS: tar -xf
ls
# manifest.json users.ndjson projects.ndjson members.ndjson issue_types.ndjson
# statuses.ndjson transitions.ndjson issues.ndjson comments.ndjson links.ndjson
# watchers.ndjson history.ndjson
jq -c 'select(.priority == "highest") | {number, summary}' issues.ndjson
```

Every file is newline-delimited JSON (one record per line), so `jq`, `grep`,
spreadsheets and your own scripts can read it. `manifest.json` lists the
SHA-256 of every file. Descriptions and comments are Markdown.

### Rules that keep exports safe

- Only the person who requested an export can download it. They must still
  administer the project (or the instance) when they download.
- Exports expire after `OXIDOCKET_EXPORT_RETENTION_HOURS` (default 24 hours)
  and are then deleted by a cleanup job. They are stored in the database, so
  any server replica can serve them.
- Every export request, every download and every import is written to the
  audit log.

## Backups

An instance export is a **logical backup**: portable across OxiDocket
versions and database versions, and readable without OxiDocket. To make
one nightly:

```sh
JOB=$(curl -s -X POST -H "$AUTH" "$OXI/admin/export?include_password_hashes=true" | jq -r .job_id)
until [ "$(curl -s -H "$AUTH" $OXI/jobs/$JOB | jq -r .status)" = succeeded ]; do sleep 5; done
curl -s -H "$AUTH" -o "oxidocket-$(date +%F).tar.zst" $OXI/exports/$JOB/download
```

Use a token with the `admin` scope. Keep `pg_dump` (or your managed
database's snapshots) as well: they also capture sessions, tokens, the audit
log and other operational data, which archives leave out on purpose.

## Importing: dry run first, then apply

Imports are for **instance administrators**: they create accounts and keep
the original authors and timestamps.

1. **Upload.** Nothing is imported yet. You get back a *plan*:

   ```sh
   curl -s -H "$AUTH" -F file=@oxidocket-oxi-20261130T201503Z.tar.zst $OXI/projects/import
   # or, for a full-instance archive:
   curl -s -H "$AUTH" -F file=@oxidocket-instance-….tar.zst $OXI/admin/import
   ```

   The plan shows the record counts, each project's target key, and for
   every person in the archive what will happen:

   | `action`              | Meaning |
   |-----------------------|---------|
   | `match`               | An existing account is used. `matched_by` is `id`, `external_id` (same SSO identity), `username` or `email` (in that order), or `override`. |
   | `create_placeholder`  | A new **inactive** account with no password is created, keeping the person's name on their issues and comments. An administrator can activate it (`PATCH /users/{id}` with `is_active: true`) and set a password (`POST /users/{id}/reset-password`). |
   | `create_account`      | Full-instance archives: the account is restored as it was (admin flag, active state, preferences, and the password if the archive has hashes). |

   `errors` lists what blocks the import (for example a project key that is
   already taken). `warnings` lists what will be skipped.

2. **Adjust (optional).** Try options without writing anything:

   ```sh
   curl -s -H "$AUTH" -H 'Content-Type: application/json' $OXI/imports/$ID/plan -d '{
     "project_key": "OXI2",
     "user_mapping": { "<archive user id>": "<local user id>", "<other id>": "create" }
   }'
   ```

   `project_keys` (`{"OXI": "OXI2"}`) renames projects in multi-project
   archives.

3. **Apply.** This runs as a job in **one database transaction**: the whole
   archive is imported, or nothing is. If a server dies mid-import, nothing is
   left behind, and the job queue retries it.

   ```sh
   curl -s -H "$AUTH" -H 'Content-Type: application/json' $OXI/imports/$ID/apply -d '{"project_key":"OXI2"}'
   curl -s -H "$AUTH" $OXI/jobs/<job_id>     # result: new project ids and the user map
   ```

Ids, issue numbers (`OXI-42` stays `OXI-42`), ranks, timestamps, authors and
history are preserved. If the archive's ids already exist here (for example
when you copy a project within the same instance under a new key), the copy
gets new ids. Uploads you will not apply can be discarded with
`DELETE /imports/{id}`. They expire like exports.

**Limits** (environment variables, per server):

| Variable | Default | Meaning |
|---|---|---|
| `OXIDOCKET_IMPORT_MAX_BYTES` | 100 MiB | Largest upload (larger ones get 413). |
| `OXIDOCKET_IMPORT_MAX_UNCOMPRESSED_BYTES` | 1 GiB | The most an archive may expand to. |
| `OXIDOCKET_IMPORT_MAX_RATIO` | 200 | The most an archive (over 16 MiB) may expand relative to its compressed size. |
| `OXIDOCKET_EXPORT_RETENTION_HOURS` | 24 | Lifetime of exports and pending uploads. |

An import is checked before anything is stored. Archives whose files do not
match their checksums, contain unexpected files, links, path tricks
(`../`), malformed lines or dangling references, or expand suspiciously
(decompression bombs) are rejected with a message that says why. Uploads
must finish within the server's 60-second request timeout: very large
archives on slow links may need a faster connection or a larger timeout at
the ingress.

## Moving to another instance

1. On the old instance: `POST /admin/export?include_password_hashes=true`,
   then download the archive.
2. On the new instance (empty apart from its first administrator):
   `POST /admin/import` with the archive. Your administrator account matches
   the archive's by username or email. Everyone else is restored with their
   original ids.
3. Apply. Issue keys, links between issues and history all carry over, so
   bookmarks to `…/issues/OXI-42` keep working once DNS points to the new
   instance.

Exporting the new instance gives the same data back: OxiDocket's tests check
that export, import and export again produce identical files.

## Leaving Jira

OxiDocket imports a Jira project from either of Jira's export formats:

- **JSON (recommended):** the REST API search response, which carries emails,
  structured comments, links and status history:

  ```sh
  # Jira Cloud (enhanced search; repeat with &nextPageToken=<token from the
  # previous page> until a page has no nextPageToken):
  curl -s -u you@example.com:$JIRA_API_TOKEN \
    "https://your-site.atlassian.net/rest/api/2/search/jql?jql=project=ABC%20ORDER%20BY%20key&fields=*all&expand=names,changelog&maxResults=100" \
    > abc-0.json
  # Jira Server / Data Center (repeat with startAt=100, 200, ...):
  curl -s -u you:$PASSWORD \
    "https://jira.example.com/rest/api/2/search?jql=project=ABC%20ORDER%20BY%20key&fields=*all&expand=names,changelog&maxResults=100&startAt=0" \
    > abc-0.json
  ```

  Use API version **2**, which returns wiki markup (version 3 returns Atlassian
  Document Format, which is not supported). For more than one page, save each
  page and combine them into a JSON array: `jq -s . abc-*.json > abc.json`.
  Emails are only present when Jira's privacy settings expose them to you.
  People without one are matched by name or created as placeholders.
- **CSV:** *Filters → Export → Export Excel CSV (all fields)*. CSV exports
  have no email addresses, so people are matched by name (or mapped by hand
  in the plan), and there is no change history. Column names and date formats
  vary with Jira's version and language settings. The importer expects the
  English headers (`Issue key`, `Summary`, `Issue Type`, `Status`, `Created`,
  `Labels`, `Comment`, …) and dates like `23/May/24 2:47 PM` (read as UTC).
  The importer was tested with a hand-written sample, not with a real Jira
  export, so prefer JSON where you can.

Then upload it like any import:

```sh
curl -s -H "$AUTH" -F file=@abc.json $OXI/projects/import/jira
```

| Jira | OxiDocket |
|---|---|
| Issue types | Issue types. Sub-tasks get level -1, epics level 1, the rest level 0. |
| Statuses | Statuses, in the status category's column: To Do → `todo`, In Progress → `in_progress`, Done → `done`. |
| Priorities | Highest/Blocker → highest, High/Critical → high, Medium/Major → medium, Low/Minor → low, Lowest/Trivial → lowest. |
| Wiki markup | Markdown: headings, bold, italic, strikethrough, monospace, code and noformat blocks, quotes, lists, tables, links, mentions, images. |
| Comments, labels, due dates, story points | Kept, with their authors and timestamps. |
| Parent / Epic Link | The issue's parent, when the hierarchy allows it. Otherwise the plan warns. |
| Links | Blocks → blocks, Duplicate → duplicates, anything else → relates. Links to issues outside the export are skipped with a warning. |
| Rank | Board order. |
| People | Matched to existing accounts by email, otherwise created as inactive placeholders. |
| Changelog (JSON) | History of status, priority and summary changes. |

Issue keys keep their numbers (`ABC-123` stays `ABC-123`). A Jira key that
OxiDocket cannot use (for example `AB_C`) is shortened, and the plan says so.
Attachments, sprints, worklogs and custom fields other than story points are
not imported yet.
