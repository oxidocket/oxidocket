# Your data is yours

OxiDocket can export everything you put into it, in a documented open format,
and import it back without loss. This page covers getting your data out,
backing up, moving between instances, leaving Jira, and sizing a server for
large archives. The archive format is specified in
[export-format.md](export-format.md).

The examples use `curl` with a personal access token (create one under
**Settings → Tokens**, or `POST /api/v1/me/tokens`):

```sh
export OXI=https://oxidocket.example.com/api/v1
export AUTH="Authorization: Bearer odk_..."
```

## Getting your data out

### One project, or several together

Project administrators can export their projects. The export runs in the
background: poll the job, then download the file.

```sh
curl -s -X POST -H "$AUTH" $OXI/projects/OXI/export
# {"job_id":"0192…","status_url":"/api/v1/jobs/0192…","download_url":"/api/v1/exports/0192…/download"}

curl -s -H "$AUTH" $OXI/jobs/0192…            # until "status":"succeeded" (watch "progress")
curl -s -H "$AUTH" -OJ $OXI/exports/0192…/download
# saves oxidocket-oxi-20261130T201503Z.tar.zst
```

The archive holds:

- the project and its members;
- its issue types and workflow (statuses and transitions);
- its issues, comments, links, watchers and full change history;
- its boards (columns, card order), sprints and the saved filters shared
  with it (and their stars);
- the people all of these refer to, by name.

**Links to issues in other projects** cannot travel alone. The job's
`result.warnings` says how many were left out, for example
`{"code": "links_dropped", "count": 3}`. To keep them, export the projects
together. You must administer each one:

```sh
curl -s -X POST -H "$AUTH" -H 'Content-Type: application/json' \
  $OXI/projects/export -d '{"projects": ["OXI", "OPS"]}'
```

**Emails** are private to administrators. An instance administrator can add
them as matching hints with `?include_emails=true` (or
`"include_emails": true`). The importer uses them only to find existing
accounts, never to create one.

OxiDocket encrypts email addresses in its database ([Personal data at rest](operations.md#personal-data-at-rest)),
but **an archive is not the database**: it carries the addresses in plaintext
whenever it includes them, so that export, import and export again give
identical bytes. Treat archives that include emails (every instance export
does) as personal data, and keep them out of shared places. While an archive
waits in the database (24 hours) it is stored sealed.

### The whole instance

Instance administrators can export everything: all users and projects, every
saved filter, the instance settings, and the single sign-on providers
(without their secrets).

```sh
curl -s -X POST -H "$AUTH" "$OXI/admin/export"
# Also keep local passwords working after a restore (sensitive; audited):
curl -s -X POST -H "$AUTH" "$OXI/admin/export?include_password_hashes=true"
```

Password hashes are Argon2id. They are not reversible, but anyone holding the
file can try to guess weak passwords offline. Store hash-bearing archives like
a database backup. Downloading an instance archive with a token needs the
token's `admin` scope, the same as starting the export.

### What you get

The file is a normal `.tar.zst`:

```sh
tar --zstd -xf oxidocket-oxi-20261130T201503Z.tar.zst   # GNU tar; on macOS: tar -xf
ls
# manifest.json users.ndjson instance_settings.ndjson auth_providers.ndjson
# projects.ndjson members.ndjson issue_types.ndjson statuses.ndjson
# transitions.ndjson issues.ndjson comments.ndjson links.ndjson
# watchers.ndjson history.ndjson
jq -c 'select(.priority == "highest") | {number, summary}' issues.ndjson
```

Every file is newline-delimited JSON (one record per line), so `jq`, `grep`,
spreadsheets and your own scripts can read it. `manifest.json` lists the
SHA-256 of every file. Descriptions and comments are Markdown.

To repack an archive by hand on macOS, set `COPYFILE_DISABLE=1`. Without it,
macOS tar adds `._*` metadata files, and imports refuse those. Keep the
member order: the manifest first, then the files as listed in the format
document.

### Rules that keep exports safe

- Only the person who requested an export can download it. They must still
  have the access the export needed when they download.
- Exports expire after `OXIDOCKET_EXPORT_RETENTION_HOURS` (default 24 hours)
  and are then deleted by a cleanup job. They are stored in the database, so
  any server replica can serve them.
- Every export request, download, import, upload and discarded upload is
  written to the audit log, including the accounts an import created.

## Backups

An instance export is a **logical backup**. It is portable across OxiDocket
versions and database versions, and readable without OxiDocket. To make one
nightly:

```sh
set -eu
JOB=$(curl -fsS -X POST -H "$AUTH" "$OXI/admin/export?include_password_hashes=true" | jq -r .job_id)
while :; do
  STATUS=$(curl -fsS -H "$AUTH" "$OXI/jobs/$JOB" | jq -r .status)
  case "$STATUS" in
    succeeded) break ;;
    failed|cancelled) echo "export $STATUS:" >&2; curl -fsS -H "$AUTH" "$OXI/jobs/$JOB" | jq -r .last_error >&2; exit 1 ;;
  esac
  sleep 5
done
curl -fsS -H "$AUTH" -o "oxidocket-$(date +%F).tar.zst" "$OXI/exports/$JOB/download"
```

Use a token with the `admin` scope. Keep `pg_dump` (or your managed
database's snapshots) as well. Those also capture sessions, tokens, the
audit log and other operational data, which archives leave out on purpose.

## Importing: dry run first, then apply

Imports are for **instance administrators**, because they create accounts and
keep the original authors and timestamps.

1. **Upload.** Nothing is imported yet. The upload streams into the database
   while OxiDocket reads it once and checks everything it can without
   writing. You get back a *plan*:

   ```sh
   curl -s -H "$AUTH" -F file=@oxidocket-oxi-20261130T201503Z.tar.zst $OXI/projects/import
   # or, for a full-instance archive:
   curl -s -H "$AUTH" -F file=@oxidocket-instance-….tar.zst $OXI/admin/import
   ```

   If the archive is the wrong kind for the endpoint, or is damaged or
   tampered with, it is refused at once (422) with the reason, and nothing is
   kept. A *project* archive can never change instance-wide things: one that
   carries instance settings, SSO providers, account state or sign-in
   identities, or private and public filters, is refused on upload and again
   at apply.

   The plan shows the record counts, each project's target key, and what
   will happen to every person in the archive:

   | `action`              | Meaning |
   |-----------------------|---------|
   | `match`               | An existing account is used. `matched_by` is `id`, `external_id` (the same SSO identity), `email`, `username` (only within the same sign-in method), or `override`. |
   | `create_placeholder`  | A new **inactive** account that carries only the person's name, so their issues and comments keep their author. It has no email, password or sign-in identity, so an archive can never pre-claim someone's login. An administrator can activate it (`PATCH /users/{id}` with `is_active: true`) and set a password (`POST /users/{id}/reset-password`). |
   | `create_account`      | Full-instance archives only: the account is restored as it was (admin flag, active state, sign-in method, preferences, and the password if the archive has hashes). Each user shows `is_admin`, `is_active`, `has_password` and `auth_source`. |
   | `needs_review`        | An account with that username exists here, but signs in differently (for example through LDAP), or has another email than the archive's. Usernames alone never link accounts across sign-in methods or to someone with another email: map the person explicitly (see step 2). `matched_by` is `username` when the emails differ. |

   Each entry shows both sides: `username` and `email` from the archive,
   `local_username` and `local_email` here. A match by username where either
   side has no email (a project archive exported without emails) is kept,
   with a `matched_by_username` warning to check it.

   The plan also lists:
   - `privileges`: how many administrators, password logins and SSO logins
     the import creates, and whether it replaces the instance settings or
     adds SSO providers. Each is repeated as a prominent warning.
   - `errors`: what blocks the import, each with a `code`, a sentence for
     people, and where it is: `file`, `line`, `record` (an issue key, project
     key or username) and `field`. For example,
     `issues.ndjson line 17 (OXI-17): summary must be at most 255 characters`
     or `the key OXI is already in use here`. Every record goes through the
     same rules as an interactive edit, so problems show up here rather than
     during the apply.
   - `warnings`: what will be skipped or needs attention afterwards (SSO
     secrets to re-enter, unknown files, data a Jira export could not
     provide).
   - `settings_changes` (instance archives): every setting the import
     changes, as `{before, after}`. Settings are checked with the same rules
     as the settings page: invalid values are errors, never silently reset.
     Open sign-up, sessions longer than 30 days, a banner and maintenance
     mode each get their own warning.
   - SSO providers are always imported **disabled**. The warning for each one
     names what to check before enabling it: whether its mapping makes
     members of some groups administrators, whether it creates accounts on
     first sign-in, and which secret (if any) must be entered again.
   - A person matched to an existing **administrator** is an error
     (`matches_admin`) until you confirm it with `user_mapping` (map to that
     account, or `"create"` a placeholder instead): in a project archive every
     automatic match to an administrator, and in an instance archive one whose
     username or email differs from the administrator's, whatever it matched
     on (an archive can carry any id or SSO identity).
   - A person to be created whose username is taken here gets the first free
     one of `name-imported`, `name-imported-2`, …; the plan's
     `local_username` shows it.
   - A saved filter or board whose query names a project the archive does
     not carry, but this instance has (by key or name), gets an
     `oql_names_local_project` warning: after the import it will search
     that local project, which may not be the one its author meant.
   - `last_failure`: why the last apply failed, if one did. While the plan
     is unchanged it stays `ready: false`, and applying the same plan again
     is refused (409) unless you change something or pass `"retry": true`.
   - `fingerprint`: identifies the plan's decisions.

2. **Adjust (optional).** Try options without writing anything:

   ```sh
   curl -s -H "$AUTH" -H 'Content-Type: application/json' $OXI/imports/$ID/plan -d '{
     "project_key": "OXI2",
     "user_mapping": { "<archive user id>": "<local user id>", "<other id>": "create" }
   }'
   ```

   `project_keys` (`{"OXI": "OXI2"}`) renames projects in archives that hold
   several.

3. **Apply.** This runs as a job in **one database transaction**: the whole
   archive is imported, or nothing is. If a server dies mid-import, nothing is
   left behind, and the job queue retries it.

   ```sh
   curl -s -H "$AUTH" -H 'Content-Type: application/json' $OXI/imports/$ID/apply -d '{"project_key":"OXI2"}'
   curl -s -H "$AUTH" $OXI/jobs/<job_id>     # result: new project ids, the user map, accounts created
   ```

   Failures that a retry cannot fix are not retried: invalid data, or a
   conflict such as a record that already exists. The job fails at once with
   a message naming the file, line and record. `GET /imports/{id}` shows the
   same message as `last_failure` (and `ready: false`) until you apply again.
   Fix the cause, then apply again.

Ids, issue numbers (`OXI-42` stays `OXI-42`), ranks, timestamps, authors and
history are preserved. If the archive's ids already exist here, the copy gets
new ids; single issues, comments, links or filters whose ids happen to exist
here get new ids too (the job result counts them as `ids_regenerated`). That happens, for example, when you copy a project within the same
instance under a new key. Ids and issue keys inside its history follow, so
reports on the copy stay right.

Text follows too. In issue descriptions and comments, `@name` mentions of a
person who arrives under another username (a free name such as
`ada-imported`, or the account you mapped them to) are rewritten to that
username (`@Ada` too: usernames ignore case). Issue keys of a project
imported under a new key (`OXI-42` becomes `OXI2-42`) are rewritten in
descriptions, summaries and comments. Each mention and key is looked up
once, so renames that chain (`ada` to `ada-imported` while the archive's own
`ada-imported` becomes `ada-imported-imported`) keep every mention on its
person. Code (spans and blocks, as the UI renders them, including inside
list items), link destinations, autolinks and bare URLs are left as written;
link text follows. Saved filters and board queries follow
a new key in their `project`, `key` and `parent` conditions. Uploads you will not apply can be discarded
with `DELETE /imports/{id}`; they also expire like exports.

## Sizing and limits

Exports, uploads, dry runs and imports all **stream**. Their memory depends on
the largest records, not on how much text an archive holds: an import keeps
one batch (500 rows or about 8 MiB of text, whichever comes first) and at most
16 MiB of decoded records waiting to be written, an export encodes 16 rows or
about 8 MiB at a time, and both hold the zstd window. Exports and imports
use a database pool of their own, 3 connections per job slot (see
[Operations](operations.md#scaling)); a job's connections are closed when it
ends, so buffers grown for large rows are not kept. The upload check keeps a small index
entry per issue, comment, link and watcher (to resolve references), so it
grows with the *number* of records, by roughly 100–200 bytes each. Compression, hashing and JSON run on background
threads. Exports and imports share a per-server lane
(`OXIDOCKET_PORTABILITY_JOBS`, default 1), so a queue of large exports never
occupies every worker or slows down other requests. Jira files are the
exception: they are converted in memory, which is why their limit is lower.

| Variable | Default | Meaning |
|---|---|---|
| `OXIDOCKET_IMPORT_MAX_BYTES` | 100 MiB | Largest archive upload (larger ones get 413). |
| `OXIDOCKET_IMPORT_MAX_UNCOMPRESSED_BYTES` | 1 GiB | The most an archive may expand to. |
| `OXIDOCKET_IMPORT_MAX_RATIO` | 200 | The most an archive (over 16 MiB) may expand relative to its compressed size. |
| `OXIDOCKET_JIRA_MAX_BYTES` | 32 MiB | Largest Jira export (converted in memory, using several times its size). |
| `OXIDOCKET_EXPORT_MAX_BYTES` | 2 GiB | Largest export archive (compressed). Larger exports fail with a clear message. |
| `OXIDOCKET_EXPORT_RETENTION_HOURS` | 24 | Lifetime of exports and pending uploads. |
| `OXIDOCKET_UPLOAD_TIMEOUT_SECS` | 900 | Time allowed for an upload request. Other requests keep 60 seconds. |
| `OXIDOCKET_PORTABILITY_JOBS` | 1 | Exports and imports run at once per server. Each one adds its own memory (the figures below are per job) and up to 3 database connections of the jobs' own pool, outside `OXIDOCKET_DB_MAX_CONNECTIONS`. A queued one shows `waiting_for` on `GET /jobs/{id}`: the running jobs and their progress for administrators, only how many there are for others. |
| `OXIDOCKET_JIRA_CONVERSIONS` | 1 | Jira files converted at once per server; further uploads wait. |

Guidance:

- **Memory.** A 512 MiB container is enough. Measured on Linux with the
  release image limited by `podman run --memory=512m` (`TOKIO_WORKER_THREADS=2`):
  the process peak (`VmHWM`) and what it still held when the job had ended.

  | Project | Archive (compressed / uncompressed) | Export: peak / after | Apply: peak / after (time) |
  |---|---|---|---|
  | 5,000 issues, each with a ~20 KB description, a ~20 KB comment and a ~20 KB history value | 157 / 288 MB | 85 / 40 MB | 97 / 73 MB (53 s) |
  | 600 history values of ~700 KB | 220 / 401 MB | 122 / 43 MB | 99 / 64 MB (28 s) |
  | 60 history values of ~7 MiB | 231 / 419 MB | 154 / 39 MB | 111 / 42 MB (37 s) |

  - Uploading and dry-running each archive peaked at 52 to 60 MB. Nothing came
    near the limit. Times vary by a factor of 1.5 or so between runs on a
    shared machine.
  - The image sets `GLIBC_TUNABLES=glibc.malloc.mmap_threshold=1048576`, so
    blocks of 1 MiB and more are returned to the system when freed. Without
    it, glibc keeps freed memory: in the same build, the ~7 MiB export peaked
    at 207 MB and still held 163 MB afterwards, and its apply 198 / 156 MB.
    Set the same variable when you run the binary outside the image.
  - macOS (development machines) differs: its allocator keeps freed memory,
    and the ~7 MiB export peaked at 842 MB there, with 46 MB actually in use.
  - On macOS, a project of many small records (200,000 issues, 200,000
    comments and 200,000 watchers; 21.5 MB compressed) exported at 108 MB and
    imported at 141 MB, and a 28 MB Jira JSON file peaked at 265 MB while
    being converted. Allow about 10 × `OXIDOCKET_JIRA_MAX_BYTES` if you raise
    the Jira limit.
- **Database.** Archives are kept in the database until they expire: plan for
  the compressed size of the exports and uploads kept at once. A project
  archive is typically a third to a half of its text's size.
- **Time.**
  - Exports run at tens of megabytes per second: 8 seconds for the 200,000
    small issues above.
  - Imports write in multi-row batches and scale linearly. On macOS, for N issues,
    each with one comment, watcher and history entry: N = 20,000 took 3 s,
    40,000 took 5 s, 100,000 took 8 s and 200,000 took 15 s, at about
    100 MB peak.
  - An import holds one transaction for its whole run.
- **Ingress.** Reverse proxies have their own limits, and ingress-nginx
  allows only 1 MB bodies by default. For uploads, set for example
  `nginx.ingress.kubernetes.io/proxy-body-size: "256m"`,
  `nginx.ingress.kubernetes.io/proxy-request-buffering: "off"` and
  `nginx.ingress.kubernetes.io/proxy-read-timeout: "900"`.

## Moving to another instance

1. On the old instance, run `POST /admin/export?include_password_hashes=true`,
   then download the archive.
2. On the new instance (empty apart from its first administrator), upload the
   archive with `POST /admin/import`.
   - Your administrator account matches the archive's by email (or by
     username, if both sign in the same way).
   - Everyone else is restored with their original ids.
   - The plan warns that the instance settings will be replaced, and that
     each SSO provider arrives disabled: review it, enter its secret if it
     needs one (Admin → Authentication), then enable it.
   - If the old instance had username/password login switched off, the
     import leaves it **on**: the providers arrive without secrets, so
     switching it off would lock everyone out. Enter the secrets, check that
     SSO sign-in works, then switch local login off again.
     (`OXIDOCKET_FORCE_LOCAL_LOGIN=1` is the emergency override.) This is
     the one setting that does not round-trip.
3. Apply. Issue keys, links between issues and history all carry over, so
   bookmarks to `…/issues/OXI-42` keep working once DNS points to the new
   instance.

Exporting the new instance gives the same data files back. OxiDocket's tests
check that export, import into an empty instance and export again produce
identical files.

## Leaving Jira

OxiDocket imports a Jira project from either of Jira's export formats.

**JSON (recommended):** the REST API search response. It carries emails,
structured comments, links and status history.

```sh
# Jira Cloud (enhanced search; repeat with &nextPageToken=<token from the
# previous page> until a page has no nextPageToken):
curl -s -u you@example.com:$JIRA_API_TOKEN \
  "https://your-site.atlassian.net/rest/api/3/search/jql?jql=project=ABC%20ORDER%20BY%20key&fields=*all&expand=names,changelog&maxResults=100" \
  > abc-0.json
# Jira Server / Data Center (repeat with startAt=100, 200, ...):
curl -s -u you:$PASSWORD \
  "https://jira.example.com/rest/api/2/search?jql=project=ABC%20ORDER%20BY%20key&fields=*all&expand=names,changelog&maxResults=100&startAt=0" \
  > abc-0.json
```

- **Versions.** API version 2 bodies (wiki markup) and version 3 bodies
  (Atlassian Document Format) are both converted to Markdown. Rich-text
  elements without a Markdown equivalent keep their text, and the plan names
  them.
- **Several pages.** Save each page and combine them into a JSON array:
  `jq -s . abc-*.json > abc.json`.
- **Emails.** They are only present when Jira's privacy settings expose them
  to you. People without one are matched by name or created as placeholders.

**CSV:** *Filters → Export → Export Excel CSV (all fields)*.

- CSV exports have no email addresses. People are matched by name, or mapped
  by hand in the plan.
- There is no change history.
- Column names vary with Jira's version and language. The importer expects
  the English headers: `Issue key`, `Summary`, `Issue Type`, `Status`,
  `Created`, `Labels`, `Comment`, and so on.
- It was tested with a hand-written sample, not with a real Jira export, so
  prefer JSON where you can.

Then upload it like any import:

```sh
curl -s -H "$AUTH" -F file=@abc.json $OXI/projects/import/jira
# Dates in another format or language:
curl -s -H "$AUTH" -F file=@abc.csv "$OXI/projects/import/jira?date_format=%25d.%25m.%25Y%20%25H:%25M&locale=de"
```

**Dates** are recognised automatically in Jira's REST format, RFC 3339, ISO
(`2024-05-23 14:47`) and the CSV default (`23/May/24 2:47 PM`). For anything
else, pass `date_format`, a strftime pattern such as `%d.%m.%Y %H:%M`. Pass
`locale` (`de`, `fr`, `es`, `it`, `nl` or `pt`) for localized month names.
Times without a zone are read as UTC.

**Nothing is dropped silently.** If an issue's creation date is unreadable,
the upload is refused with a message pointing at `date_format`. Every other
item that cannot be kept appears as a `jira_dropped` warning in the plan,
naming the issue: a comment or due date with an unreadable date, an invalid
label, an empty comment, a link to an issue outside the export, or a parent
the hierarchy does not allow.

| Jira | OxiDocket |
|---|---|
| Issue types | Issue types. Sub-tasks get level -1, epics level 1, the rest level 0. |
| Statuses | Statuses, in the status category's column: To Do → `todo`, In Progress → `in_progress`, Done → `done`. |
| Priorities | Highest/Blocker → highest, High/Critical → high, Medium/Major → medium, Low/Minor → low, Lowest/Trivial → lowest. |
| Wiki markup / ADF | Markdown: headings, bold, italic, strikethrough, monospace, code and noformat blocks, quotes and panels, lists, tables (links in cells too), links (http, https, mailto and relative only), mentions (as `@username` of the imported person, or of the existing account they were matched to), web images, emoticons such as `(/)` ✅ and `(x)` ❌, rules and escapes. Attachments become `[attachment not imported: name]`. Raw HTML is escaped. |
| Comments, labels, due dates, story points | Kept, with their authors and timestamps. |
| Parent / Epic Link | The issue's parent, when the hierarchy allows it. Otherwise the plan warns. |
| Links | Blocks → blocks, Duplicate → duplicates, anything else → relates. |
| Rank | Board order. |
| People | Matched to existing accounts by email first. Otherwise created as inactive placeholders. |
| Changelog (JSON) | History of status, priority and summary changes. |

Issue keys keep their numbers (`ABC-123` stays `ABC-123`). A Jira key that
OxiDocket cannot use (for example `AB_C`) is shortened, and the plan says so.
Attachments, sprints, worklogs and custom fields other than story points are
not imported yet.
