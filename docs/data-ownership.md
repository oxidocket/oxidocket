# Export, import and backup

OxiDocket can export everything you put into it, in a documented open format,
and import it back without loss. This page covers getting your data out,
backing up, moving between instances, importing from Jira, and sizing a server for
large archives. The archive format is specified in
[export-format.md](export-format.md).

[Pages](pages.md) and the files that texts use are in every archive.
[Personal projects](personal-projects.md) are in an instance archive too, but sealed: only an
instance with the same `OXIDOCKET_SECRET_KEY` can bring them back. Their owners can export
them on their own.

The examples use `curl` with an API token (create one under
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
- its pages with all their versions, also those in the trash;
- the files that its texts use (not files that no text uses);
- its boards (columns, card order), sprints and the saved filters shared
  with it (and their stars);
- the people all of these refer to, by name.

Issues or pages that are turned off for the project are in the archive, too.

**Links to issues in other projects** are left out when you export one
project. The job's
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

### Your personal project

The owner of a [personal project](personal-projects.md) can export it, also while personal
projects are switched off on the instance:

```sh
curl -s -X POST -H "$AUTH" $OXI/me/space/export
```

The archive holds the personal project, whom it is shared with, its pages with all their versions
and the trash, and the files in them. Only the owner can start this export and
download the file. **The archive is not encrypted.** Imports are for administrators, so
whoever imports it for you elsewhere can read everything in it.

Administrators see in the audit log and in the job list that you exported it,
but not what is in it.

### The whole instance

Instance administrators can export everything: all users and projects with their
pages and files, every saved filter, the instance settings, and the single sign-on
providers (without their secrets).

Personal projects are in the archive as well, but sealed: administrators cannot read
them. **Only an instance with the same `OXIDOCKET_SECRET_KEY` can bring them back.**
Keep the key with the archive. See
[What a backup shows](personal-projects.md#what-a-backup-shows).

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
# transitions.ndjson attachments.ndjson pages.ndjson issues.ndjson
# comments.ndjson links.ndjson watchers.ndjson history.ndjson
# boards.ndjson board_columns.ndjson board_ranks.ndjson sprints.ndjson
# sprint_issues.ndjson saved_filters.ndjson saved_filter_stars.ndjson
# page_versions.ndjson attachment_data.ndjson spaces.ndjson
jq -c 'select(.priority == "highest") | {number, summary}' issues.ndjson
```

The bytes of files are in `attachment_data.ndjson`, in base64. To get one file out:

```sh
ID=$(jq -r 'select(.name == "plan.pdf") | .content_id' attachments.ndjson | head -1)
jq -r --arg id "$ID" 'select(.content_id == $id) | .data' attachment_data.ndjson |
  while read -r piece; do printf %s "$piece" | base64 -d; done > plan.pdf
```

Every file is newline-delimited JSON (one record per line), so `jq`, `grep`,
spreadsheets and your own scripts can read it. `manifest.json` lists the
SHA-256 of every file. Descriptions, comments and pages are Markdown. Every file
is present even when it is empty; instance archives also hold
`notification_settings.ndjson` and `sealed_spaces.ndjson`.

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
versions and database versions, and readable without OxiDocket, except for personal
projects: they need the instance's `OXIDOCKET_SECRET_KEY`. To make one nightly:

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
   kept. A *project* archive can never change instance-wide settings. If it
   contains instance settings, SSO providers, account state, sign-on
   identities, or private or public filters, it is refused on upload and again
   at apply.

   The plan shows the record counts, each project's target key, and what
   will happen to every person in the archive:

   | `action`              | Meaning |
   |-----------------------|---------|
   | `match`               | An existing account is used. `matched_by` is `id`, `external_id` (the same SSO identity), `email`, `username` (only within the same sign-on method), or `override`. |
   | `create_placeholder`  | A new **inactive** account that carries only the person's name, so their issues and comments keep their author. It has no email, password or sign-on identity, so an archive can never reserve someone's sign-on. An administrator can activate it (`PATCH /users/{id}` with `is_active: true`) and set a password (`POST /users/{id}/reset-password`). |
   | `create_account`      | Full-instance archives only: the account is restored as it was (admin flag, active state, sign-on method, preferences, and the password if the archive has hashes). Each user shows `is_admin`, `is_active`, `has_password` and `auth_source`. |
   | `needs_review`        | An account with that username exists here, but signs on differently (for example through LDAP), or has a different email from the one in the archive. Usernames alone never link accounts across sign-on methods or to someone with another email: map the person explicitly (see step 2). `matched_by` is `username` when the emails differ. |

   Each entry shows both sides: `username` and `email` from the archive,
   `local_username` and `local_email` here. A match by username where either
   side has no email (a project archive exported without emails) is kept,
   with a `matched_by_username` warning to check it.

   The plan also lists:
   - `privileges`: how many administrators, password sign-ons and SSO sign-ons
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
     Open signup, sessions longer than 30 days, a banner and maintenance
     mode each get their own warning.
   - SSO providers are always imported **disabled**. The warning for each one
     names what to check before enabling it: whether its mapping makes
     members of some groups administrators, whether it creates accounts on
     first sign-on, and which secret (if any) must be entered again.
   - A person matched to an existing **administrator** is an error
     (`matches_admin`) until you confirm it with `user_mapping`. Map the
     person to that account, or use `"create"` to make a placeholder. In a
     project archive this applies to every automatic match. In an instance
     archive it applies when the username or email differs from the
     administrator's, whatever field matched, because an archive can carry
     any id or SSO identity.
   - A person to be created whose username is taken here gets the first free
     one of `name-imported`, `name-imported-2`, …; the plan's
     `local_username` shows it.
   - A saved filter or board whose query names a project the archive does
     not carry, but this instance has (by key or name), gets an
     `oql_names_local_project` warning: after the import it will search
     that local project, which may not be the one its author meant.
   - `spaces`: each personal project by its owner, and whether it is `imported`. A
     warning says why one is left out; see [Restoring personal
     projects](#restoring-personal-projects).
   - `last_failure`: why the last apply failed, if one did. While the plan
     is unchanged it stays `ready: false`, and applying the same plan again
     is refused (409) unless you change something or pass `"retry": true`.
     This does not apply to an import that stopped because something had
     changed since the review.
   - `fingerprint`: identifies what the plan decides and says, including the
     names that accounts get and the warnings. Send it with the apply.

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
   curl -s -H "$AUTH" -H 'Content-Type: application/json' $OXI/imports/$ID/apply -d '{"project_key":"OXI2","fingerprint":"<of the plan you reviewed>"}'
   curl -s -H "$AUTH" $OXI/jobs/<job_id>     # result: new project ids, the user map, accounts created
   ```

   With the `fingerprint`, only the plan you reviewed is applied: if the
   settings or something else it depends on changed since, the apply is refused
   (409). Without it, it is refused if there is a warning of a high risk that
   the last dry run did not have. Look at the plan again, then apply.

   Failures that a retry cannot fix are not retried: invalid data, or a
   conflict such as a record that already exists. The job fails at once. Its
   `last_error` has the file, the line and the kind of problem. The record and
   what is wrong with it can name people, so only `last_failure` in
   `GET /imports/{id}` has them, until you apply again. Fix the cause, then
   apply again.

   Uploads you will not apply can be discarded with `DELETE /imports/{id}`;
   they also expire like exports.

Ids, issue numbers (`OXI-42` stays `OXI-42`), ranks, timestamps, authors and
history are preserved. If the archive's ids already exist here, the copy gets
new ids; single issues, comments, links or filters whose ids happen to exist
here get new ids too (the job result counts them as `ids_regenerated`). That happens, for example, when you copy a project within the same
instance under a new key. Ids and issue keys inside its history are updated
too, so reports on the copy stay correct.

Pages keep their versions with their numbers, authors and dates. Nobody is notified of
mentions in imported texts. A project archive always makes new projects. It adds nobody to
a project that is here already, also not to a personal one.

Text is updated too. If pages or files get new ids, links to them are rewritten, in
every version of a page. In issue descriptions, comments and pages, `@name` mentions of a
person who arrives under another username (a free name such as
`ada-imported`, or the account you mapped them to) are rewritten to that
username (`@Ada` too: usernames ignore case). Issue keys of a project
imported under a new key (`OXI-42` becomes `OXI2-42`) are rewritten in
descriptions, summaries, comments and pages. Each mention and key is replaced
once. So when two renames overlap (`ada` to `ada-imported` while the
archive's own `ada-imported` becomes `ada-imported-imported`), every mention
still points to the right person. Code (spans and blocks, as the UI renders
them, including inside list items) and addresses that lead elsewhere are left as written;
link text is updated. Saved filters and board
queries are updated to match a new key in their `project`, `key` and
`parent` conditions.

Addresses of pages and issues follow too: `/p/k7m2qx9a`, the long address of a page
as the browser shows it (`/projects/OXI/pages/guides/install-k7m2qx9a`, `/u/ada/…`)
and `/issues/OXI-42`. Of a long address only the short id at its end changes. It
leads to the page, whatever the names before it say.

An archive does not say which server it comes from. So a full address
(`https://pm.example.com/p/k7m2qx9a`, as **Copy permanent link** gives it) is
rewritten only if it is one of the server you import to
(`OXIDOCKET_PUBLIC_URL`: the same scheme, host and port). All others stay as they are
and lead to the server they name, also if the archive comes from there. If
you move to another address, those links keep leading to the old one. Links without a
server (`/p/k7m2qx9a`), which the editor makes when you choose a page, always lead to
what was imported. The exception is the address of a file: a file that gets a new id gets
it wherever a text names the old one, also in a full address.

### Restoring personal projects

From an **instance archive**, a personal project goes back to its owner or to nobody:

| On this instance | What happens to the personal project |
|---|---|
| Its owner has the same account (the same id), or the import restores it | It is imported and belongs to its owner, also if the account is deactivated. |
| Its owner's account came with an earlier import, and its password, email address or sign-on identity is not what it was when the archive was made | It is left out (`space_account_differs`), also if the owner changed their password themselves: the import cannot tell. Import the archive on an instance without that account, or use the owner's own export (below). An account that was made on this instance is not affected. |
| Its owner was matched to an account with another id | It is left out (`space_owner_differs`). Choose `"create"` for them in `user_mapping`, or use the owner's own export (below). |
| Its owner's account was already deleted when the archive was made | It is imported without an owner. Nobody but the people it is shared with can read it. |
| The secret key is another one | It is left out. One warning says how many (`space_other_key`). The owners are not told: [ask them for their own exports](operations.md#2-application-export-portability) before you move. |
| The archive names this instance's key, but a personal project does not open with it, or the account of its owner or of someone it is shared with was changed | Nothing is imported: the whole archive is refused (`space_damaged`). |
| The project is here already, or its owner has another one | It is left out (`space_exists`, `space_owner_has_one`). What is here does not change. |

The owner of each imported personal project gets a notification that says who imported it, unless
they did it themselves.

A personal project that is left out can still come here with [its owner's own
export](#your-personal-project). They make it on the old instance, or on a new one
restored from the archive. An administrator has to import that file here, and can read it,
because it is not encrypted.

An import never gives a personal project to someone else, and never changes who can read one
that is here already. For that, the rules for [giving one
away](personal-projects.md#for-administrators) apply: the owner's account must be deleted, or
deactivated for 7 days (the 7 days start again with the import), and the owner is notified. A
personal project stays shared only with people who have the same account here, by the same rules
as for its owner.

One way around this remains: whoever controls a sign-on provider can sign on as the people
who use it, and an archive can bring the settings of a provider. Check where a provider
leads before you enable it.

**Keep old archives safe, too.** Someone who can change an archive can put a whole sealed
personal project from an older one into it. It opens, and brings back the pages and the people
of that time, also people who were removed since. OxiDocket cannot detect that.

From **the archive that an owner made**, the personal project goes to the account that the owner
is matched to. If the owner's own account is here, it can go only to that one. If no account is
recognized as theirs, it goes to a new inactive one, unless you choose another before the
import: under **People** in the review, or with `user_mapping`. It arrives private and shared
with nobody, whatever the archive says, because nothing proves who wrote such a file. The owner
can share it again under **Sharing and settings**. The result of the import says so, too. Upload
it like a project archive, to `POST /projects/import`.

## Sizing and limits

Exports, uploads, dry runs and imports all **stream**. Their memory depends on
the largest records, not on how much text an archive holds. Compression,
hashing and JSON run on background threads.

- **Import.** Keeps one batch (500 rows or about 8 MiB of text, whichever
  comes first) and at most 16 MiB of decoded records waiting to be written,
  plus the zstd window.
- **Export.** Encodes 16 rows or about 8 MiB at a time, plus the zstd window.
- **Upload check.** Keeps a small index entry per issue, comment, link,
  watcher, page, version and file (to resolve references), so it grows with the *number* of records,
  by roughly 100–200 bytes each.
- **Database connections.** Exports and imports use a database pool of their
  own; see the connection budget in [Scaling](operations.md#scaling). A
  job's connections are closed when it ends, so buffers grown for large rows
  are not kept. Exports and imports share one limit per pod
  (`OXIDOCKET_PORTABILITY_JOBS`), so a queue of large exports never occupies
  every worker or slows down other requests. A queued job shows
  `waiting_for` on `GET /jobs/{id}`: the running jobs and their progress for
  administrators, only how many there are for others.
- **Jira files.** These are the exception: they are converted in memory,
  which is why their limit is lower.

The settings for these limits (`OXIDOCKET_IMPORT_*`, `OXIDOCKET_EXPORT_*`,
`OXIDOCKET_JIRA_*`, `OXIDOCKET_PORTABILITY_JOBS`, `OXIDOCKET_UPLOAD_TIMEOUT_SECS`)
and their defaults are in the
[configuration reference](operations.md#configuration-reference).

Guidance:

- **Memory.** A 512 MiB container is enough. The table shows the peak memory
  of the process (`VmHWM`) and the memory it still held after the job ended.
  It was measured on Linux with the release image, limited by
  `podman run --memory=512m` (`TOKIO_WORKER_THREADS=2`).

  | Project | Archive (compressed / uncompressed) | Export: peak / after | Apply: peak / after (time) |
  |---|---|---|---|
  | 5,000 issues, each with a ~20 KB description, a ~20 KB comment and a ~20 KB history value | 157 / 288 MB | 85 / 40 MB | 97 / 73 MB (53 s) |
  | 600 history values of ~700 KB | 220 / 401 MB | 122 / 43 MB | 99 / 64 MB (28 s) |
  | 60 history values of ~7 MiB | 231 / 419 MB | 154 / 39 MB | 111 / 42 MB (37 s) |

  - Memory grows with `OXIDOCKET_PORTABILITY_JOBS`, because each running
    export or import holds its own batches: three heavy exports at once
    reached 362 MiB. Add about 150 MiB of limit per extra job slot.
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
- **Files.** An archive holds files in base64, compressed. So files that are compressed
  already (pictures, PDFs) take about their own size, and those in personal projects about
  a third more. An export of more than `OXIDOCKET_EXPORT_MAX_BYTES` (16 GiB) fails with
  a message that says so. If the import limits of the instance would refuse its own
  export, the result of the export has the warning `import_limits`, which names the
  settings to change.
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
  - Files take the most time. On a busy macOS machine, an instance with 100 files of
    20 MiB in a project, 25 in a personal project, and 700 and 175 pages gave an archive of
    2.7 GB. The export took 88 s, the upload with its check 65 s, and the import 64 s.
    The memory of the process peaked at 441, 119 and 215 MB. The database grew by the size
    of the archive while it was kept.
  - In a Linux container of 512 MiB, with the variable above, 45 files of 20 MiB and 750
    pages (an archive of 976 MB) peaked at 119 MB for the export, 62 MB for the upload and
    220 MB for the import. A second export right after the import reached 266 MB.
    Eight people who opened lists, pages and searches all the while got every answer, the
    slowest after 0.4 s. The server had been built with fewer optimizations, so its times
    say nothing.
- **Ingress.** Reverse proxies have their own limits, and ingress-nginx
  allows only 1 MB bodies by default. For uploads, set for example
  `nginx.ingress.kubernetes.io/proxy-body-size: "16g"`,
  `nginx.ingress.kubernetes.io/proxy-request-buffering: "off"` and
  `nginx.ingress.kubernetes.io/proxy-read-timeout: "900"`.

## Moving to another instance

1. On the old instance, run `POST /admin/export?include_password_hashes=true`,
   then download the archive.
2. On the new instance (empty apart from its first administrator), upload the
   archive with `POST /admin/import`.
   - Your administrator account matches the archive's by email (or by
     username, if both sign on the same way).
   - Everyone else is restored with their original ids.
   - So your own personal project, if you have one, is left out: your account here has
     another id. To keep it, create the first administrator of the new instance with a
     username and email address that are not in the archive. The import then restores your
     own account too, and you can deactivate the other one.
   - The plan warns that the instance settings will be replaced, and that
     each SSO provider arrives disabled: review it, enter its secret if it
     needs one (Admin → Authentication), then enable it.
   - If the archive sets a [maximum API token
     lifetime](operations.md#maximum-api-token-lifetime), API tokens that exist
     here keep their expiry. The plan warns how many are over it.
   - If the old instance had username/password sign-on switched off, the
     import leaves it **on**: the providers arrive without secrets, so
     switching it off would lock everyone out. Enter the secrets, check that
     SSO sign-on works, then switch local sign-on off again.
     (`OXIDOCKET_FORCE_LOCAL_LOGIN=1` is the emergency override.) This is
     the only setting that an export and import does not keep.
3. Apply. Issue keys, links between issues and history all carry over, so
   bookmarks to `…/issues/OXI-42` keep working once DNS points to the new
   instance.

Personal projects come along only if the new instance has the same
`OXIDOCKET_SECRET_KEY` as the old one. Set it before the first start of the new instance,
because it cannot be changed later. If it must have another key, ask the owners to export
theirs before you switch the old instance off: nobody tells them that one
was left out.

Exporting the new instance gives the same data files back; see the
[round-trip guarantee](export-format.md#round-trip-guarantee).

## Importing from Jira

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

**Dates** are recognized automatically in Jira's REST format, RFC 3339, ISO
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
