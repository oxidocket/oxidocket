# Operating OxiDocket

This guide covers running OxiDocket after it is installed. See
[deploy.md](deploy.md) for installation.

- [Configuration reference](#configuration-reference)
- [Health, probes and graceful shutdown](#health-probes-and-graceful-shutdown)
- [Metrics](#metrics)
- [Scaling](#scaling)
- [Backup and restore](#backup-and-restore)
- [Personal data at rest](#personal-data-at-rest)
- [Upgrading](#upgrading)
- [Administration](#administration)
- [Troubleshooting](#troubleshooting)

## Configuration reference

OxiDocket reads all of its configuration from environment variables, so
there are no config files to manage. Empty values count as unset. An invalid
value stops the server at startup with a message that names the variable.

| Variable | Default | Description |
|----------|---------|-------------|
| `OXIDOCKET_DATABASE_URL` | **required** | PostgreSQL URL, for example `postgres://user:pass@host:5432/oxidocket?sslmode=require`. Falls back to `DATABASE_URL`. **Secret.** |
| `OXIDOCKET_LISTEN` | `0.0.0.0:8080` | Address for the UI, the API and the health probes. |
| `OXIDOCKET_PUBLIC_URL` | `http://localhost:<listen port>` | The external base URL, used for SSO callbacks and links. With an `https://` URL, session cookies are marked `Secure`. **Set this in production.** |
| `OXIDOCKET_UI_DIR` | unset (the API only) | Directory of the built web UI. The image sets it to `/usr/share/oxidocket/ui`. |
| `OXIDOCKET_DB_MAX_CONNECTIONS` | `20` (chart: `10`) | Maximum database connections per pod. See [Scaling](#scaling). |
| `OXIDOCKET_SESSION_TTL_HOURS` | `336` (14 days) | Lifetime of a browser session. |
| `OXIDOCKET_WORKERS` | `4` | Concurrent background jobs per pod. |
| `OXIDOCKET_LOG_FORMAT` | `json` | `json` (structured logs, one object per line) or `pretty`. |
| `OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD` | unset | If set and the database has **no users**, creates an `admin` account with this password at startup. Remove it once you have signed in. Alternatively use `oxidocket create-admin`; see [The first administrator](#the-first-administrator). **Secret.** |
| `OXIDOCKET_ALLOW_SIGNUP` | `false` | Lets users register themselves. Accepts `1/true/yes/on` or `0/false/no/off`; when off, administrators create the accounts. Chart: `config.allowSignup`. |
| `OXIDOCKET_TRUSTED_PROXY_HOPS` | `0` (chart: `1` when `ingress.enabled`) | The number of reverse proxies (ingress controller, load balancer) in front of the pods that append to `X-Forwarded-For`. The client IP is read that many entries from the right; `0` ignores the header. **Set it correctly behind a proxy.** If it is too low, every client appears to share the proxy's IP and the per-IP login limit locks everyone out. If it is too high, clients can spoof their IP. Count one per hop: a cloud load balancer in front of ingress-nginx makes 2. Chart: `config.trustedProxyHops`, where `null` means automatic. |
| `OXIDOCKET_LOGIN_MAX_PER_USER` | `10` | Failed logins allowed per account from one client address within the window (IPv6 clients count per /64). Past this many failures from all addresses together, each further attempt is delayed, from 250 ms doubling up to 4 s. Also the per-address signup limit and the limit on wrong current passwords at `/me/password`. The limit holds across all pods. Chart: `config.loginMaxPerUser`. |
| `OXIDOCKET_LOGIN_MAX_PER_IP` | `50` | Failed logins allowed per client address (IPv6: per /64) within the window, across all accounts. This depends on `OXIDOCKET_TRUSTED_PROXY_HOPS`. Chart: `config.loginMaxPerIp`. |
| `OXIDOCKET_LOGIN_MAX_PER_ACCOUNT` | `100` | Failed logins per account from all addresses together. At this ceiling the account is **locked** until the window passes; see [Locked-out accounts](#locked-out-accounts). Add it through `extraEnv` in the chart. |
| `OXIDOCKET_LOGIN_WINDOW_MINUTES` | `15` | The sliding window for all login limits. Chart: `config.loginWindowMinutes`. |
| `OXIDOCKET_REDIS_URL` | unset | Optional Redis URL. It is accepted and validated, but the current release coordinates entirely through PostgreSQL, so Redis is not needed. **Secret.** |
| `OXIDOCKET_METRICS_LISTEN` | unset (off) | `host:port` for the separate Prometheus listener, or `off`. The container image sets `0.0.0.0:9090`. |
| `OXIDOCKET_METRICS_TOKEN` | unset | If set, a scrape must send `Authorization: Bearer <token>`. **Secret.** |
| `OXIDOCKET_DOCS_URL` | unset (no doc links) | Base URL of the documentation for the release you run, e.g. your own docs site or a release-tagged copy. Published in `GET /api/v1/meta` as `docs_url` (normalised to end in `/`); the UI joins relative doc paths such as the health checks' `operations.md#upgrading` onto it. Must be `http(s)://`. |
| `OXIDOCKET_SKIP_MIGRATIONS` | unset | `1` skips migrations at startup. Set it when a separate `oxidocket migrate` step runs them, as the Helm migration Job does. |
| `OXIDOCKET_SECRET_KEY` | **required** | **32 random bytes, base64-encoded** (44 characters). Generate it with `openssl rand -base64 32`. `serve`, `migrate` and `create-admin` refuse to start without a valid key. It encrypts personal data (email addresses, see [Personal data at rest](#personal-data-at-rest)) and stored SSO credentials (LDAP bind passwords, OIDC client secrets, SAML keys), and keys the blind index that finds an account by email. The chart generates one if you leave it empty. **Never change it once in use**: encrypted data becomes unreadable (key rotation is not supported yet). Back it up with the database. Chart 0.1.0 generated an incompatible value; chart 0.2.0 refuses to upgrade until you replace it. **Secret.** |
| `OXIDOCKET_FORCE_LOCAL_LOGIN` | unset | Set to `1` or `true` as an emergency override: it turns username/password login back on even if an administrator disabled it, for example when the identity provider is down. Remove it afterwards. Chart: add it through `extraEnv`. (Read by the SSO feature.) |
| `RUST_LOG` | `info,oxidocket=debug,sqlx=warn,tower_http=info` | Log filter ([syntax](https://docs.rs/tracing-subscriber/latest/tracing_subscriber/filter/struct.EnvFilter.html)). In the chart this is `config.logLevel`. |

The startup log line prints the effective configuration with secrets redacted.

**CLI**: `oxidocket serve` (the default) · `oxidocket migrate` applies
migrations and exits · `oxidocket openapi` prints the OpenAPI document ·
`oxidocket healthcheck` exits 0 when the local server answers `/healthz` ·
`oxidocket create-admin <username>` creates an administrator (see below).

### The first administrator

A new instance has no accounts. Until the first one exists, the server logs a
warning at startup and the sign-in page says the instance is not set up yet.
Create the first administrator in one of two ways:

- Set `OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD` before the first start. This
  creates `admin` with that password, and is ignored once any account exists.
- Run `oxidocket create-admin <username>` against the database. The command
  reads the password from `OXIDOCKET_ADMIN_PASSWORD` or from standard input,
  never from the command line (which would leave it in shell history and
  process listings; extra arguments are refused). At a terminal it asks
  twice without echoing what you type. It applies pending migrations first, unless
  `OXIDOCKET_SKIP_MIGRATIONS=1`:

  ```sh
  printf '%s' "$ADMIN_PASSWORD" | oxidocket create-admin admin
  # Kubernetes:
  printf '%s' "$ADMIN_PASSWORD" | kubectl exec -i deploy/oxidocket -- oxidocket create-admin admin
  ```

`create-admin` works at any time, so it also recovers an instance whose
administrators have all lost access. The name must be new, and the password
must meet the usual policy (at least 10 characters). The account is audited
as `user.create` with `"via": "cli"`.

## Health, probes and graceful shutdown

| Endpoint | Meaning | Used by |
|----------|---------|---------|
| `GET /healthz` | The process is up and serving HTTP. It never touches the database. | Liveness and startup probes, `HEALTHCHECK` |
| `GET /readyz` | The pod can reach PostgreSQL. It returns 503 when it cannot. | Readiness probe |

Shutdown sequence on Kubernetes:

1. The pod is marked terminating and is removed from Service endpoints.
2. The `preStop` sleep (`preStopSleepSeconds`, 10 s) keeps it serving while
   kube-proxy and the load balancers catch up.
3. On SIGTERM, the server stops accepting connections and drains in-flight
   requests, which time out after 60 s at most. At the same moment the job
   workers stop claiming new jobs, and the jobs already running are allowed to
   finish in parallel. Once HTTP has drained, the server waits up to another
   30 s for those jobs.
4. Kubernetes sends SIGKILL after `terminationGracePeriodSeconds` (110 s).
   That covers the worst case of the 10 s sleep, 60 s of HTTP drain and the
   final 30 s job wait, plus a 10 s margin. If you lower it, keep it above that
   sum.

A job that is still running at SIGKILL is not lost. It is re-queued when its
lease expires and retried, which is why job handlers must be idempotent.
Live-update streams (SSE) end at shutdown. Browsers reconnect an
`EventSource` stream automatically, and the reconnect lands on another pod.

## Metrics

Prometheus metrics in OpenMetrics text format are served at `/metrics` on a
**separate listener**: port 9090 in the image and chart. The app port (8080)
does not serve them, and neither do the Service's `http` port or the
Ingress. To also require a token, set `OXIDOCKET_METRICS_TOKEN` (chart:
`metrics.token`, or the `metrics-token` key of your Secret). To disable the
listener, set `OXIDOCKET_METRICS_LISTEN=off` (chart: `metrics.enabled=false`).

| Metric | Type | Labels | Notes |
|--------|------|--------|-------|
| `oxidocket_http_requests_total` | counter | `method`, `route`, `status` | `route` is the matched template (`/api/v1/jobs/{id}`), never the raw path. Requests that match no route are grouped as `<unmatched>`; that includes UI pages served by the SPA fallback. |
| `oxidocket_http_request_duration_seconds` | histogram | `method`, `route` | Time to response headers. Buckets run from 1 ms to 16 s. |
| `oxidocket_db_pool_connections` | gauge | `state` = `idle`/`active` | Per pod. |
| `oxidocket_db_pool_max_connections` | gauge | | Per pod. |
| `oxidocket_db_up` | gauge | | 0 if the scrape could not query PostgreSQL. |
| `oxidocket_jobs` | gauge | `status` = `queued`/`running` | Covers the whole cluster, so every pod reports the same value. Aggregate with `max`, not `sum`. |
| `oxidocket_jobs_oldest_queued_age_seconds` | gauge | | Age of the oldest runnable job across the cluster. Aggregate with `max`. |
| `oxidocket_build_info` | info | `version` | |

Example queries and alerts:

```promql
# p95 latency per route
histogram_quantile(0.95, sum by (le, route) (rate(oxidocket_http_request_duration_seconds_bucket[5m])))
# 5xx ratio
sum(rate(oxidocket_http_requests_total{status=~"5.."}[5m])) / sum(rate(oxidocket_http_requests_total[5m]))
# job backlog is stuck (alert at > 600 for 10m)
max(oxidocket_jobs_oldest_queued_age_seconds)
# pool saturation per pod (alert at > 0.9)
oxidocket_db_pool_connections{state="active"} / oxidocket_db_pool_max_connections
```

## Scaling

The pods are **stateless**. Sessions, jobs, locks and live-update fan-out all
go through PostgreSQL, so you scale by adding replicas: set `replicaCount`,
or enable `autoscaling` (an HPA on CPU, plus memory if you set it).

**Mind the database connection budget.** Each pod opens up to
`OXIDOCKET_DB_MAX_CONNECTIONS` pooled connections, one dedicated `LISTEN`
connection, and up to 3 per export/import slot (`OXIDOCKET_PORTABILITY_JOBS`,
default 1) while exports or imports run:

```
max pods × (dbMaxConnections + 1 + 3 × portabilityJobs) + migration job (1) + admin/backup headroom (~5)  ≤  max_connections
```

PostgreSQL's default `max_connections` is 100. With the chart defaults (HPA
up to 6 pods, 10 connections each, 1 job slot) the formula gives
6 × (10 + 1 + 3) + 1 + 5 = 90,
which fits. To go beyond that, raise `max_connections` or put PgBouncer in
transaction mode in front of the database. Note that live updates need
`LISTEN`, so they need one session-mode connection per pod.

Exports and imports use a small pool of their own, so they never take the
connections requests need, nor starve each other: 3 per job slot (an export's
snapshot reader and writer, or an import's transaction and the reader of its
upload, plus the job's heartbeat). It connects only while jobs run and closes
idle connections after a minute.

A job that fails because the database is busy or unreachable is queued again
and retried later (after 10 s, 40 s, 90 s, …, up to its attempt limit), not
failed for good. If the database is still down when the job ends, the worker
keeps trying to record that (after 0.5 s, then doubling up to 30 s) and does so
as soon as the database is back. It gives up after the job's 5-minute lease, or
at shutdown; the job is then re-queued when the lease expires.

Guidance:

- **2–3 replicas** cover most teams. They give you redundancy across zones,
  and the PDB plus topology spread keep at least one pod up during node
  drains.
- **CPU**: password hashing (Argon2id) makes logins the most CPU-intensive
  requests. The default request is `100m`; size requests from the real load
  you observe, because the HPA computes utilization from them.
- **Memory**: an idle pod used about 3 MiB in local testing; usage grows with
  concurrent requests and large jobs. The 512 MiB limit leaves headroom for large imports and
  exports at the default of one at a time per pod (`OXIDOCKET_PORTABILITY_JOBS=1`): one
  heavy export peaked at about 150 MiB. Memory scales with that setting, since each
  running export or import holds its own batches: three heavy exports at once reached
  362 MiB. Add about 150 MiB of limit per extra job slot (see
  [data ownership](data-ownership.md#sizing-and-limits)). Adjust it from observed usage
  (`container_memory_working_set_bytes`).
- **Background jobs** run on every pod (`OXIDOCKET_WORKERS` each) and are
  claimed with `SKIP LOCKED`, so more pods means more job throughput. Watch
  `oxidocket_jobs_oldest_queued_age_seconds`.
- **PostgreSQL** is the scaling limit. Give it fast storage and enough
  `shared_buffers`. Add read replicas only once a future release supports
  them.

## Backup and restore

Your data lives entirely in PostgreSQL. Back up the database together with
`OXIDOCKET_SECRET_KEY`: email addresses and stored SSO credentials are
encrypted with it and cannot be read without it. A database restored without
the key works, but nobody can sign in by email and no address can be shown. Use two complementary kinds of
backup.

### 1. Database backups (disaster recovery)

Prefer your platform's continuous backups with point-in-time recovery:
managed snapshots, CloudNativePG/pgBackRest or WAL archiving. For a portable
logical backup:

```sh
# Backup (custom format, compressed, consistent snapshot)
pg_dump --format=custom --no-owner --no-privileges \
  --dbname="$OXIDOCKET_DATABASE_URL" --file="oxidocket-$(date +%F).dump"

```

From inside the cluster, without copying the database URL out of its Secret
(adjust the Secret name: `oxidocket-secrets` for `existingSecret`, or
`<release>-oxidocket` when the chart manages it):

```sh
kubectl -n oxidocket run pgdump --rm -i --restart=Never --quiet \
  --image=docker.io/library/postgres:17-alpine --overrides='{
    "spec": {"containers": [{
      "name": "pgdump", "image": "docker.io/library/postgres:17-alpine", "stdin": true,
      "command": ["sh", "-c", "pg_dump -Fc --no-owner --no-privileges -d \"$DATABASE_URL\""],
      "env": [{"name": "DATABASE_URL", "valueFrom": {"secretKeyRef": {"name": "oxidocket-secrets", "key": "database-url"}}}]
    }]}}' > "oxidocket-$(date +%F).dump"
```

If `networkPolicy.egress.restrict` is on, the database must also accept
connections from this pod.

Restore into an **empty** database while OxiDocket is stopped:

```sh
kubectl -n oxidocket scale deploy/oxidocket --replicas=0     # (and suspend the HPA if enabled)
createdb -h DBHOST -U OWNER oxidocket_restored
pg_restore --no-owner --no-privileges --exit-on-error \
  --dbname="postgres://OWNER:…@DBHOST:5432/oxidocket_restored" oxidocket-2026-11-30.dump
# point database-url at the restored database (or rename databases), then:
kubectl -n oxidocket scale deploy/oxidocket --replicas=2
```

The dump includes the `_sqlx_migrations` table, so on startup OxiDocket
applies only the migrations that are newer than the backup. Test your restore
procedure regularly against a scratch database.

### 2. Application export (portability)

OxiDocket is designed to provide a versioned, documented **export archive**
of single projects or of the whole instance, through the API. The
import/export feature owns it; see its documentation once it ships. Its
contract is a lossless round trip (export → import → export gives identical
output). Use it to move
data between instances or versions, to hand a project to another team, or to
keep a human-readable copy outside PostgreSQL. It complements `pg_dump`
rather than replacing it, because it is not a point-in-time snapshot of
sessions, jobs and audit internals.

## Personal data at rest

Personally identifying information is encrypted **by the application** before
it reaches the database, so a database dump, a replica, a backup or an
administrator with SQL access sees no readable addresses. Disk or volume
encryption is a good complement, not a substitute.

**What is encrypted today:** email addresses (`users.email_ct`), the
identity-provider identity of SSO accounts (`users.external_id_ct`: a SAML
`NameID` is often an email address and an LDAP subject a distinguished name)
usernames, display names and avatar URLs (`users.username_ct`,
`display_name_ct`, `avatar_url_ct`), the address and user agent of every session
(`sessions.ip_ct`, `user_agent_ct`), the personal values in audit payloads and
import results, and the staged export and import archives. Email addresses that
people write into free text (descriptions, comments, history, filter queries,
token names) are sealed too, see [Free text and erasure](#free-text-and-erasure).
`src/pii.rs` classifies every text,
jsonb, bytea and text-array column, and a test fails when a column is added
without a class.

- **Cipher.** XChaCha20-Poly1305 with a random 192-bit nonce per value. The
  associated data names the table, the column and the user id, so a value
  copied to another row or column does not open. The stored format starts with
  a version byte so a keyring can be added later.
- **Finding an account.** Login by email, sign-up and SSO account matching need
  exact lookups, and uniqueness needs to compare addresses. For that the row
  also stores `email_bidx`, a keyed HMAC-SHA-256 of the normalised address
  (lower-cased, domain in IDNA form; this is Unicode lower-casing, not full case
  folding, so for example the Greek `ας` and `ασ` stay different addresses). Without `OXIDOCKET_SECRET_KEY` it reveals
  nothing, but equal addresses have equal indexes, so someone holding the
  database can tell that two rows share an address.
- **Searching.** The administrator search for a fragment of an address
  (`GET /users?q=`) cannot be done by the database. The application decrypts
  every stored address and filters in memory; the matching ids go back into the
  query, so paging and counts are unchanged. Non-administrators never match on
  addresses, so addresses cannot be enumerated. Scanning 50,000 users takes about 46 ms (release build, local
  PostgreSQL), 90 to 120 ms for the whole `GET /users?q=` request cold; so each
  pod keeps the decrypted, lower-cased addresses in memory, for at most 60
  seconds and dropped at once when any address changes anywhere (every write
  path announces it through the same Postgres NOTIFY channel as other events;
  a missed notification is bounded by the 60 seconds). Searches that arrive
  during a reload share one scan. A warm request is dominated by the rest of the
  query (about 35 to 70 ms at 50,000 users) and 20 concurrent cold searches take
  about 0.25 s. The cache holds up to 250,000 users and is bypassed above that.
- **Elsewhere.** The audit log records that an address *changed*, not the new
  value; the
  login limiter keys failed logins by email with a keyed digest; the stored
  analysis of an uploaded archive seals the addresses it holds; SSO subjects
  that look like an email are logged as a digest; logs never contain
  addresses. The identity subject gets the same blind-index treatment as the
  address (unique per sign-in source), and the provider part stays readable so
  provider-level checks keep working. An identity imported from an archive that
  does not have the `<provider id>:<subject>` shape (a hand-edited archive) is
  stored and matched like any other, but has no readable provider part, so
  unlinking it and the provider-level checks do not see it; it can never match a
  real sign-in anyway.
- **Archives are not the database.** An export archive carries the addresses
  in plaintext when it includes emails (users own their data, and export to
  import must round-trip byte for byte), and an instance export always does.
  The copy that waits in the database for 24 hours (`portability_chunks`) is
  sealed chunk by chunk (the archive id and position are part of the
  associated data) and opened again on download and import, so the downloaded
  file is unchanged.
- **Keys.** There is one instance key. Rotation and a versioned keyring are not
  implemented yet (the format reserves a version byte for them). The first
  start records a check value of the key in the database
  (`instance_key_check`); every later start (`serve`, `migrate`,
  `create-admin`, also with `OXIDOCKET_SKIP_MIGRATIONS=1`) compares it and
  **refuses to start with a different key**, so a wrong key can never store
  new data under a second key. If the key is lost, the encrypted data cannot
  be recovered: restore it from your backup. As a last resort an
  administrator with SQL access can `DELETE FROM instance_key_check`, start
  with a new key and enter every address again; previously sealed values stay
  unreadable (the health check *Stored email addresses cannot be read* counts
  them, and users show no email until an administrator sets a new address with
  `PATCH /users/{id}`).

### Free text and erasure

Email addresses written into summaries, descriptions, comments, issue history,
project descriptions, sprint goals, saved filters, board scopes and token names
are found when the text is saved, sealed in the `pi_values` table, and replaced
in the text by an opaque reference; reading interpolates them back, so nothing
changes for users. The database holds no readable address (a database dump shows
references and ciphertext). The design, what is and is not detected and the
known gaps are in `docs/ARCHITECTURE.md` ("Personal information in free text").

- **Right to be forgotten.** Administrators find and erase an address:

  ```sh
  curl -sX POST $URL/api/v1/admin/pi/find -H "Authorization: Bearer $TOKEN" \
       -H 'content-type: application/json' -d '{"email": "ada@example.com"}'
  # {"kind":"email","count":3,"exact":2,"aliases":1,"owners":[{"owner_table":"issues",
  #   "owner_id":"...","owner_column":"description","project_key":"OXI",
  #   "issue_key":"OXI-12","match":"exact"}, ...]}
  curl -sX POST $URL/api/v1/admin/pi/erase -H "Authorization: Bearer $TOKEN" \
       -H 'content-type: application/json' -d '{"email": "ada@example.com"}'
  # {"kind":"email","erased":2,"exact":2,"aliases":0,"aliases_kept":1}
  ```

  `match` is `exact` where the text holds the address and `alias` where it holds
  something that reads as it with a word glued to it (`ada@example.com.Thanks`,
  `ada@example.com谢谢`): that may be another person's address
  (`ada@example.com.cloud`). `erase` deletes the exact ones and leaves the
  aliases (it reports how many in `aliases_kept`); review them in `find`, and
  erase again with `"include_aliases": true` when they are the same person.

  Erasing deletes the stored values (the address is gone for good: backups
  taken before the call still hold it, as with any erasure), and every text that
  mentioned it reads `[removed]`. It is idempotent and matches the address in
  any case. The audit log records that a lookup or an erasure happened, its
  kind and count, never the address. A lookup lists at most 500 places (and
  the total). It does not touch the account of a user with that address:
  deactivate or delete the user separately.
- **Archives** carry the text as written (users own their data); an archive
  made before an erasure still contains the address.
- **Cost.** Reading a page of issues or comments costs one extra query to
  resolve the references on it, and none when the page holds no address.
  Measured with `tests/pi_bench.rs` (debug build, local PostgreSQL, 100,000
  issues and 300,000 comments, a tenth of them with one to three addresses,
  best of five; "plain" is the same data with the addresses written in the
  text, as before the feature):

  | | plain | tokenised |
  |---|---|---|
  | issue list page (50, with descriptions) | 21.7 ms | 22.3 ms |
  | issue detail | 4.0 ms | 4.6 ms |
  | 50 comments, all with addresses | 10.9 ms | 23.7 ms |
  | activity feed (50 comments) | 11.6 ms | 23.0 ms |
  | quick search, a word | 26.7 ms | 29.9 ms |
  | OQL `comment ~` an address | 0.50 s | 0.54 s |
  | export of the project (400,000 rows) | 19.1 s | 28.1 s |

  The export reads a row's values only when one of its texts holds a
  reference (before that guard: 39.6 s plain, 58.4 s tokenised).

  Searching for an address (the sixth run on a connection, so with the generic
  plan cached, milliseconds), as an administrator and as a member who cannot see
  every project (those run without bitmap scans and with generic plans,
  `search::guard`). The popular address is in a tenth of the issues, and
  40,000 more values of it sit in a project the member cannot see; the rare one
  is in one issue; the absent one in none. The plain build does not search
  addresses at all (its text is searched as words): its columns show the cost of
  the rest of the search.

  | | admin plain | admin tokenised | member plain | member tokenised |
  |---|---|---|---|---|
  | quick search, popular | 4.8 | 24.1 | 13.1 | 54.1 |
  | quick search, rare | 4.6 | 17.4 | 13.5 | 25.9 |
  | quick search, absent | 6.6 | 16.2 | 15.1 | 23.5 |
  | OQL `text ~`, popular (page and total) | 6.9 | 258.1 | 33.6 | 54.7 |
  | OQL `text ~`, rare | 4.8 | 5.3 | 41.9 | 48.7 |
  | OQL `text ~`, absent | 5.0 | 4.5 | 36.2 | 41.7 |
  | project list `q`, popular | 12.6 | 59.8 | 12.4 | 56.3 |
  | project list `q`, rare | 11.3 | 52.1 | 12.1 | 51.1 |
  | project list `q`, absent | 13.0 | 48.8 | 11.7 | 40.8 |

  `comment ~` is slow with or without addresses (it is evaluated per issue).
  Addresses are searched by index: a statement over a whole table joins one set
  of hits (a value's own blind index and the `pi_value_aliases` side table,
  limited to the caller's visible projects through `(value_bidx, project_id)`),
  a short list of candidate rows (the quick search's window) probes the owner
  index per row, so what a search costs does not depend on how many values of the
  address exist, hidden ones included. Nothing needs a bitmap scan. (Joining the
  set of hits to the candidate rows nested a loop over the hits, which took
  seconds and timed out under the generic plans a restricted caller runs; two
  `EXISTS` joined by `OR` scanned every issue; a GIN index on an array column was
  unusable without bitmap scans.)

### Names, sessions, the login limiter and the audit log

- **Usernames** are sealed (`users.username_ct`, bound to the user id) and found
  through a blind index (`username_bidx`, HMAC-SHA-256 of the lower-cased
  name, its own key context). The unique index is on the blind index, so two
  concurrent sign-ups of one name give exactly one account. Login, `/users/{name}`,
  `@mentions`, OQL `assignee = alice` and the importer use the index.
- **Display names and avatar URLs** are sealed per row and column. Anything that
  matches a fragment of a name or orders by a name uses a per-pod **directory**
  of decrypted `(id, username, display name, email)`: it serves `GET /users?q=`,
  the `@` autocomplete, the user resolver, OQL name filters and sorting, and
  the OQL editor's suggestions. It is rebuilt at most every 60 seconds and
  kept current when a name or address changes anywhere in the cluster: a change
  names the users it touched, and every pod reads just those rows again and
  replaces their entries (the others are shared, not copied), so a rename costs
  one row, not a rescan. Only a change that touches many users (an import) or a
  missed announcement drops the whole directory.
  Email addresses are matched only for administrators. Above 250,000 users such
  a whole drop happens at most every 30 seconds (searches there can be that
  much staler). Staleness never exceeds 60 seconds, the interval of the full
  rescan that runs regardless. One scan or refresh runs at a time per pod, and
  the hard WIP limits read the same directory. A search or keystroke never reads or decrypts the
  table: it scans the in-memory directory (about a millisecond at 50,000 users);
  the scan that rebuilds it costs about 0.2 s and is shared by concurrent callers.
- **Ordering.** Lists that sorted by `lower(username)` or `display_name` in SQL
  now sort in the application (`GET /users`, project members, watchers, the
  `@` autocomplete) or by a rank from the directory (`ORDER BY assignee`
  in OQL, which joins `unnest(ids, ranks)`). The order is the byte order of the
  text, the order of the `C` collation: an instance on a database with another
  collation (for example `en_US.UTF-8` on glibc, which ignores case at first
  pass) sees names ordered slightly differently than before. Ties between names
  that differ only in case put the lower-case one first. The cursor of
  `ORDER BY assignee` holds the sort key, not a rank, so people coming and going
  between two pages never repeat or skip an issue. Only the people in the
  results are ranked, so the cost follows the results, not the number of users.
- **Sessions** keep the address and user agent sealed, bound to the session id
  (`ip_ct`, `user_agent_ct`); the session list and the administrator view
  decrypt them. The **login limiter** stores only keyed digests (`h1:<hex>`)
  of the typed identifier and of the client address bucket, never the text.
- **Audit entries** record user ids, not names. Values kept for a security
  review (a sign-in's address and user agent, a rename's old and new display
  name, the usernames of accounts an import created) are sealed inside the
  payload (`{"sealed": ...}`, bound to the entry's `entry` id) and shown
  decrypted to administrators reading the log. **Issue history** stores an
  assignee by id and looks the name up when read. **Jobs** carry ids, and an
  import's stored result seals the usernames it lists.
- **Cost** (release build, 50,000 users and 100,000 issues, local PostgreSQL,
  `tests/pii_bench.rs`; best of five, in milliseconds). `GET /users?q=surname5`
  6 (the first call after a whole-directory drop about 100: the scan);
  `GET /users?q=al` (half the users) 3; `GET /users?is_active=true&limit=50` 2;
  `GET /users?limit=50` 2; the `@` autocomplete 7; login 17 (Argon2 dominates).
  **OQL `ORDER BY assignee`** costs most, about 50 over the whole 100,000 issues
  and 36 for a 10-issue project (sorted by priority: 18): ranking happens in the
  directory, and the database gets the ranks of the people in the results.
- **Memory** (the shipped container image, `podman run --memory 512m`, 50,000
  users, resident set of the server process): 41 MB at start, 60 MB with the
  directory loaded, 59 MB (peak 63 MB) after 200 renames each followed by an
  `@` search, 61 MB (peak 80 MB) after 20 created accounts, 84 MB (peak 89 MB)
  after two full 60-second rescans. A rename updates one entry, so the
  directory is not rebuilt; the full rescan is the only time two copies exist.
- **Logs** never contain names, addresses or user agents at info level or above
  (request logs show `/users/:username` instead of the name).

## Upgrading

Compatibility with earlier releases starts at the first public release.
OxiDocket follows semantic versioning. Read the release notes before a
**minor** or **major** upgrade.

1. **Back up** the database (see above). Managed snapshots are fine.
2. **Upgrade the chart and image together**:

   ```sh
   helm upgrade oxidocket deploy/helm/oxidocket -n oxidocket -f oxidocket-values.yaml \
     --set image.tag=0.2.0 --wait --timeout 15m
   ```

   Helm first runs the **migration Job** as a `pre-upgrade` hook, while the
   old pods keep serving. If migrations fail, the upgrade stops there and the
   old version keeps running. Inspect the Job with
   `kubectl logs job/oxidocket-migrate-<revision>`, then fix the problem and
   re-run.
3. The Deployment then rolls out the new pods with `maxUnavailable: 0`. A new
   pod receives traffic only after `/readyz` passes.
4. **Verify**: check that `kubectl -n oxidocket rollout status deploy/oxidocket`
   finishes, that the UI loads, and that `oxidocket_build_info` shows the
   new version.

**Rollback.** Because migrations run before the rollout, old and new pods
briefly share the new schema. This model requires each release's migrations
to stay compatible with the previous release's code (expand/contract), and
release notes call out any exception. Migrations are never rolled back.
Instead, `oxidocket serve` and `oxidocket migrate` tolerate migrations
applied by a newer release (they skip unknown versions rather than
refusing to start), so the older pods start normally.

- `helm rollback oxidocket <revision>` to the **immediately previous**
  release is supported, provided the newer release's notes do not flag a
  contract (destructive) migration.
- Going back **more than one release**, or across a flagged migration, is
  not supported: the old code may not understand the schema. Restore the
  backup from step 1 instead.

**Without Helm**: apply the new `deploy/k8s` manifests. In `app` mode, the
first new pod migrates and the others wait on the advisory lock. With
Compose: `podman compose -f deploy/compose.yaml up -d --build`.

## Administration

Administrators manage the running instance through `/api/v1/admin/*`
(admin accounts only; an API token needs the `admin` scope, which
`POST /me/tokens` grants together with `read` and `write`). Settings edits
carry optimistic concurrency: send the `ETag` from `GET /admin/settings`
back as `If-Match`, and a `409` with the current document means someone
else saved first.

**Instance settings** (`GET/PATCH /admin/settings`) live in the database
and take effect on every pod within seconds, without a redeploy: instance
name and logo, the default theme, an announcement banner (Markdown,
severity, optional expiry), the signup policy (`off`, `open`, or
`domains` with an allow-list), the default project visibility, a session
lifetime and maintenance mode. Two of them override environment variables
when set, and fall back to them when `null`:

| Setting | Overrides |
|---------|-----------|
| `signup` | `OXIDOCKET_ALLOW_SIGNUP` |
| `session_ttl_hours` | `OXIDOCKET_SESSION_TTL_HOURS` (applies to new sessions) |

The domain allow-list matches the email address a user types at signup.
Addresses are not verified, so treat it as a convenience filter, not proof
of membership.

**Signup reveals which names are taken.** Without email verification, the
signup form has to say "is already taken" (username) or "is already in use"
(email), so anyone who can reach it can test whether an account exists.
Each address (IPv6: each /64) gets `OXIDOCKET_LOGIN_MAX_PER_USER` (10)
signup attempts per window, successful or not. Sign-in itself does not leak:
every failure gets the same answer, and so does a lockout. If account names
or email addresses are sensitive for you, keep signup `off` and create
accounts as an administrator (invite-only). `domains` mode does **not** help
here: addresses are not verified, so anyone can type an allowed address and
probe usernames the same way. `GET /instance` is public and gives the login page the
name, logo, banner, signup availability and maintenance state. Every
change is in the audit log with a before/after diff.

**Maintenance mode** makes API writes by anyone but an administrator fail
with `503` and a `Retry-After` header (from `expected_end_at`, else 5
minutes); the problem `detail` is your message followed by "Try again in
about N minutes." Reads keep working. These writes stay open for everyone:

- everything under `/api/v1/auth/` except `POST /auth/signup` (signing in
  and out, so an administrator can always get in to switch it off);
- `PUT /api/v1/me/preferences` (personal UI preferences such as the theme).

**Consoles**: `/admin/audit` (filters, keyset pages) and
`/admin/audit/export?format=ndjson|csv` for compliance exports; `/admin/jobs`
with retry, cancel and `/admin/jobs/stats`; `/admin/sessions` and
`DELETE /admin/users/{id}/sessions` to sign someone out everywhere.

**Doctor**: `GET /admin/system/health-checks` runs named checks (HTTPS
public URL, secret key, proxy hops, number of administrators, bootstrap
password, stuck or failed jobs, migrations, maintenance mode, signup policy)
and returns `ok`, `warn` or `fail` with a hint for each. `GET /admin/system`
shows the version, uptime, database, migrations, counts and job queue.

## Troubleshooting

| Symptom | Check |
|---------|-------|
| Pods never become Ready | `kubectl logs deploy/oxidocket`. A `/readyz` 503 means the database is unreachable: check the `database-url` key, NetworkPolicy egress and `sslmode`. |
| Install stuck on the hook | `kubectl get jobs` / `kubectl logs job/<release>-oxidocket-migrate-<rev>`. The usual causes are a wrong database URL or missing privileges on the database. |
| `invalid configuration: …` at startup | The message names the variable; fix its value. |
| Logged out at random / cookies not sticking | `config.publicUrl` must match the URL users open, and must be `https://` behind TLS. |
| Live updates stall behind the Ingress | Raise the proxy read timeout (nginx: `proxy-read-timeout: "3600"`) and make sure response buffering is not enabled for `text/event-stream`. |
| Everyone gets "too many login attempts" at once | All clients share one IP from the server's point of view. Set `OXIDOCKET_TRUSTED_PROXY_HOPS` to the number of proxies in front of the pods (chart: `config.trustedProxyHops`). |
| `too many connections` | See the connection budget in [Scaling](#scaling). |
| Metrics scrape gets 401 | The scraper must send `Authorization: Bearer <metrics-token>`. The ServiceMonitor wires this up automatically from the Secret. |
| One user gets "too many requests" even with the right password | Their account or address is locked out. See [Locked-out accounts](#locked-out-accounts). |

### Locked-out accounts

Failed logins are counted in PostgreSQL, so the limits hold across all pods.
Every counted failure is written to the audit log as `auth.login_failed`, with
the client IP and a reason. A blocked attempt returns `429 Too Many Requests`.
A user can be blocked in two ways:

- **From one address.** After `OXIDOCKET_LOGIN_MAX_PER_USER` (10) failures
  from one address, logins to that account from that address are blocked for
  the window (15 minutes). IPv6 clients count per /64. Users elsewhere are not
  affected.
- **Everywhere (account lock).** After `OXIDOCKET_LOGIN_MAX_PER_ACCOUNT` (100)
  failures from all addresses together, every login to the account is
  refused, even the right password from a new address, until the oldest
  failures leave the window. Reaching it takes failures from at least 10
  addresses (or /64 networks). This lock is a deliberate trade-off: without
  it, a distributed attacker could guess passwords without limit.

To recover before the window passes, an administrator can:

- unlock the account: `POST /api/v1/users/{id}/unlock` (audited as
  `user.unlock`), or
- reset the password: `POST /api/v1/users/{id}/reset-password`. This also
  clears the lockout, signs out all of the user's sessions and revokes their
  API tokens.

Reactivating a deactivated account also clears its lockout. A signed-in
user's password changes have their own limit and are never blocked by
anonymous failures. If the only administrator is locked out and has no open
session, wait for the window to pass, or as a last resort clear the lockout
in the database: `DELETE FROM login_attempts WHERE key = 'user:<user id>';`.

### Temporary passwords

A password an administrator hands out (generated by default, or chosen with
"choose a new password at next sign-in") must be replaced at the next
password sign-in: until then that session can only change the password.
The change step does not ask for the temporary password again, because the
person typed it seconds ago to sign in. That sign-in leaves a one-shot
marker on its session: a digest of the password hash it verified. A change
without the current password is accepted only during a forced change, from
that password (not SSO) session, within 5 minutes, once, and only while the
marker still matches the current hash, so a reset in between invalidates
it. A cookie without the marker (stolen, or created any other way) must give
the current password like any other change.

Accepted residual risk: someone who steals the session cookie within those
5 minutes can set the password before the person does, exactly as they could
by reading the temporary password over their shoulder. The change is audited
as `user.password_change` with `"current_password": "session"`; if that
happens, reset the password again and the account's sessions are revoked.

Sign-ins also re-check the password under a row lock when they create the
session. A sign-in with an old password that was already in flight when an
administrator reset it gets no session, and a password change only applies
if the password it verified is still the current one. SSO sessions are not
held at the change step, but they cannot skip the current password either,
or create API tokens until it is changed.
