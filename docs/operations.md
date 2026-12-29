# Operating OxiDocket

This guide covers running OxiDocket after it is installed. See
[deploy.md](deploy.md) for installation.

- [Configuration reference](#configuration-reference)
- [Setting up a new instance with only the API](#setting-up-a-new-instance-with-only-the-api)
- [Health, probes and graceful shutdown](#health-probes-and-graceful-shutdown)
- [Metrics](#metrics)
- [Scaling](#scaling)
- [Backup and restore](#backup-and-restore)
- [Personal data at rest](#personal-data-at-rest)
- [Upgrading](#upgrading)
- [Administration](#administration) (including [outgoing email](#outgoing-email))
- [Troubleshooting](#troubleshooting)

## Configuration reference

OxiDocket reads all of its configuration from environment variables, so
there are no config files to manage. Empty values count as unset. An invalid
value stops the server at startup with a message that names the variable.

| Variable | Default | Description |
|----------|---------|-------------|
| `OXIDOCKET_DATABASE_URL` | **required** | PostgreSQL URL, for example `postgres://user:pass@host:5432/oxidocket?sslmode=require`. Falls back to `DATABASE_URL`. **Secret.** |
| `OXIDOCKET_LISTEN` | `0.0.0.0:8080` | Address for the UI, the API and the health probes. |
| `OXIDOCKET_PUBLIC_URL` | `http://localhost:<listen port>` | The external base URL, used for SSO callbacks and links, and to recognize a link to a page or an issue here in a text. [Invitations](#inviting-people) and [token expiry emails](#maximum-api-token-lifetime) need one that is not this machine. With an `https://` URL, session cookies are marked `Secure`. **Set this in production.** |
| `OXIDOCKET_UI_DIR` | unset (the API only) | Directory of the built web UI. The image sets it to `/usr/share/oxidocket/ui`. |
| `OXIDOCKET_DB_MAX_CONNECTIONS` | `20` (chart: `10`) | Maximum database connections per pod. See [Scaling](#scaling). |
| `OXIDOCKET_SESSION_TTL_HOURS` | `336` (14 days) | Lifetime of a browser session. |
| `OXIDOCKET_WORKERS` | `4` | Concurrent background jobs per pod. The jobs of one kind that one person caused take at most half of them. |
| `OXIDOCKET_LOG_FORMAT` | `json` | `json` (structured logs, one object per line) or `pretty`. |
| `OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD` | unset | If set and the database has **no users**, creates an `admin` account with this password at startup. Remove it once you have signed on. Alternatively use `oxidocket create-admin`; see [The first administrator](#the-first-administrator). **Secret.** |
| `OXIDOCKET_ADMIN_API_KEY_HASH` | unset | Turns on the master admin API key: the SHA-256 of the key, as 64 lowercase hexadecimal characters. Never set it to the key itself. See [The master admin API key](#the-master-admin-api-key). Chart: `secrets.adminApiKeyHash`. |
| `OXIDOCKET_ALLOW_SIGNUP` | `false` | Lets users register themselves. Accepts `1/true/yes/on` or `0/false/no/off`; when off, administrators create the accounts. Chart: `config.allowSignup`. |
| `OXIDOCKET_TRUSTED_PROXY_HOPS` | `0` (chart: `1` when `ingress.enabled`) | The number of reverse proxies (ingress controller, load balancer) in front of the pods that append to `X-Forwarded-For`. OxiDocket reads the client IP address that many entries from the right. `0` ignores the header. **Set it correctly behind a proxy.** If it is too low, all clients seem to share the proxy's IP address, and the per-IP sign-on limit locks everyone out. If it is too high, clients can fake their IP address. Count one per proxy: a cloud load balancer in front of ingress-nginx makes 2. Chart: `config.trustedProxyHops`, where `null` means automatic. |
| `OXIDOCKET_LOGIN_MAX_PER_USER` | `10` | Failed sign-ons allowed per account from one client IP address within the window (IPv6 clients count per /64). After this many failures from all addresses together, each further attempt is delayed. The delay starts at 250 ms and doubles up to 4 s. Also the per-address signup limit, the limit on wrong current passwords at `/me/password` and the failed attempts to accept one [invitation](#inviting-people). The limit holds across all pods. Chart: `config.loginMaxPerUser`. |
| `OXIDOCKET_LOGIN_MAX_PER_IP` | `50` | Failed sign-ons allowed per client IP address (IPv6: per /64) within the window, across all accounts. Also the failed attempts to use an invitation, counted separately. This depends on `OXIDOCKET_TRUSTED_PROXY_HOPS`. Chart: `config.loginMaxPerIp`. |
| `OXIDOCKET_LOGIN_MAX_PER_ACCOUNT` | `100` | Failed sign-ons per account from all addresses together. At this ceiling the account is **locked** until the window passes; see [Locked-out accounts](#locked-out-accounts). Add it through `extraEnv` in the chart. |
| `OXIDOCKET_LOGIN_WINDOW_MINUTES` | `15` | The sliding window for all sign-on limits. Chart: `config.loginWindowMinutes`. |
| `OXIDOCKET_REDIS_URL` | unset | Optional Redis URL. It is accepted and validated, but the current release coordinates entirely through PostgreSQL, so Redis is not needed. **Secret.** |
| `OXIDOCKET_CONVERTER_URL` | unset (no previews) | The address of a Gotenberg service that turns office documents into PDF, for example `http://converter:3000`. `http://` or `https://`, without credentials, query or fragment. See [Office previews](#office-previews). Chart: `converter.enabled` or `converter.url`. |
| `OXIDOCKET_CONVERTER_PARALLEL` | `1` | How many documents the converter gets at once from all pods together, 1 to 16. Not more than it has instances. Each server sends 2 at most. Chart: `converter.replicas`. |
| `OXIDOCKET_METRICS_LISTEN` | unset (off) | `host:port` for the separate Prometheus listener, or `off`. The container image sets `0.0.0.0:9090`. |
| `OXIDOCKET_METRICS_TOKEN` | unset | If set, a scrape must send `Authorization: Bearer <token>`. **Secret.** |
| `OXIDOCKET_DOCS_URL` | unset (no doc links) | Base URL of the documentation for the release you run, for example your own docs site or a release-tagged copy. Published in `GET /api/v1/meta` as `docs_url` (normalized to end in `/`); the UI joins relative doc paths such as the health checks' `operations.md#upgrading` onto it. Must be `http(s)://`. |
| `OXIDOCKET_SKIP_MIGRATIONS` | unset | `1` skips migrations at startup. Set it when a separate `oxidocket migrate` step runs them, as the Helm migration Job does. |
| `OXIDOCKET_SECRET_KEY` | **required** | **32 random bytes, base64-encoded.** `serve`, `migrate` and `create-admin` refuse to start without a valid key. **Never change it once in use**, and back it up with the database. See [The secret key](#the-secret-key). **Secret.** |
| `OXIDOCKET_FORCE_LOCAL_LOGIN` | unset | Set to `1` or `true` as an emergency override: it turns username/password sign-on back on even if an administrator disabled it, for example when the identity provider is down. Remove it afterwards. Chart: add it through `extraEnv`. (Read by the SSO feature.) |
| `OXIDOCKET_SEARCH_TIMEOUT_MS` | `2000` | Time limit of a search statement, from 100 to 60,000. A slower search gets 422 "took too long". See [oql.md](oql.md#limits). |
| `OXIDOCKET_SEARCH_CONCURRENCY` | `2` | Full searches one user may run at once per pod, from 1 to 64. Interactive lookups (quick search, autocomplete) get the same number again. |
| `OXIDOCKET_SEARCH_GLOBAL_CONCURRENCY` | half of the pod's connection pool, at least 2 | Searches all users together may run at once per pod, from 1 to 1,024. Board queries get a separate share of half this number. |
| `OXIDOCKET_PORTABILITY_JOBS` | `1` | Exports and imports that may run at once per pod. Each adds its own memory and up to 3 connections of the jobs' own pool, outside `OXIDOCKET_DB_MAX_CONNECTIONS`. See [Scaling](#scaling). |
| `OXIDOCKET_IMPORT_MAX_BYTES` | 100 MiB | Largest archive upload, in bytes. Larger uploads get 413. If `OXIDOCKET_EXPORT_MAX_BYTES` is more, that is the limit, so an instance can always take back what it exported. |
| `OXIDOCKET_IMPORT_MAX_UNCOMPRESSED_BYTES` | 64 GiB | The most an archive may expand to, in bytes. Files count with 4/3 of their size, and those in personal projects with 16/9. |
| `OXIDOCKET_IMPORT_MAX_RECORDS` | 20,000,000 | The most records in an archive, without history and the bytes of files. The check remembers a little of each, about 100 to 200 bytes. |
| `OXIDOCKET_IMPORT_MAX_RATIO` | `200` | The most an archive over 16 MiB may expand, relative to its compressed size. Versions of pages, files and personal projects do not count. |
| `OXIDOCKET_JIRA_MAX_BYTES` | 32 MiB | Largest Jira export, in bytes. It is converted in memory, which takes several times its size. |
| `OXIDOCKET_JIRA_CONVERSIONS` | `1` | Jira files converted at once per pod. Further uploads wait. |
| `OXIDOCKET_EXPORT_MAX_BYTES` | 16 GiB | Largest export archive (compressed), in bytes. A larger export fails with a clear message. |
| `OXIDOCKET_EXPORT_RETENTION_HOURS` | `24` | How long finished exports and pending uploads are kept. |
| `OXIDOCKET_UPLOAD_TIMEOUT_SECS` | `900` | Time allowed for an upload request. An archive gets another second for every 2 MiB. Other requests keep 60 seconds. |
| `RUST_LOG` | `info,oxidocket=debug,sqlx=warn,tower_http=info` | Log filter ([syntax](https://docs.rs/tracing-subscriber/latest/tracing_subscriber/filter/struct.EnvFilter.html)). In the chart this is `config.logLevel`. |

The startup log line prints the effective configuration with secrets redacted.

The search, import and export settings (`OXIDOCKET_SEARCH_*`,
`OXIDOCKET_IMPORT_*`, `OXIDOCKET_EXPORT_*`, `OXIDOCKET_JIRA_*`,
`OXIDOCKET_PORTABILITY_JOBS` and `OXIDOCKET_UPLOAD_TIMEOUT_SECS`) are read
when first used, not at startup. An invalid value falls back to the default
(the import and export settings log a warning), and a search value out of
range is moved into the range.

**CLI**: `oxidocket serve` (the default) · `oxidocket migrate` applies
migrations and exits · `oxidocket openapi` prints the OpenAPI document ·
`oxidocket healthcheck` exits 0 when the local server answers `/healthz` ·
`oxidocket create-admin <username>` creates an administrator (see below).

### The first administrator

A new instance has no accounts. Until the first one exists, the server logs a
warning at startup and the sign-on page says the instance is not set up yet.
Create the first administrator in one of four ways:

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
- Call the API with [the master admin API key](#the-master-admin-api-key), which
  also explains `oxi` and `$OXI`. Without a `password`, the server generates
  one, returns it once as `generated_password`, and requires a new one at the
  first sign-on:

  ```sh
  oxi -X POST -H 'Content-Type: application/json' \
    -d '{"username": "admin", "is_admin": true}' "$OXI/users"
  ```
- Invite a person by email with the master admin API key and promote them, so
  that they choose their own password. See [Setting up a new instance with only
  the API](#setting-up-a-new-instance-with-only-the-api).

`create-admin` works at any time, so it also recovers an instance whose
administrators have all lost access. The name must be new, and the password
must meet the usual policy (at least 10 characters). The account is audited
as `user.create` with `"via": "cli"`.

### The master admin API key

The master admin API key administers the instance through the API without a
user account. Use it to set up an instance from a script, before the first
account exists. The server knows only the key's hash, so reading its
environment does not reveal the key.

1. Generate a key and its hash:

   ```sh
   ruby scripts/hash_api_key.rb --generate
   ```

   This prints the key (`odk_…`) first and its hash on the last line. The key is
   not shown again: put it in a password manager.

2. Set `OXIDOCKET_ADMIN_API_KEY_HASH` to the **hash** for every pod, and
   restart. In the chart, set `secrets.adminApiKeyHash`, or put it in your own
   Secret under `admin-api-key-hash`.
3. Send the **key** as a bearer token, always over HTTPS. In bash or zsh, run this
   line on its own and paste the key. It is not shown and does not get into the
   shell history:

   ```sh
   read -rs ADMIN_API_KEY
   ```

   Then define `oxi`, which the examples in this guide use. It is `curl` with the
   key, passed so that other users of the machine cannot see it in the process
   list:

   ```sh
   OXI=https://oxidocket.example.com/api/v1
   oxi() { curl -H @<(printf 'Authorization: Bearer %s\n' "$ADMIN_API_KEY") "$@"; }

   oxi "$OXI/admin/settings"
   ```

The key can also [make a user an administrator](#inviting-people), invited or not.

**What it can do.** The key works on the administrator operations, which the
OpenAPI document marks with `x-oxidocket-admin`, and during maintenance mode.
Everything else answers `403`:

- Operations for signed-on users, such as projects, issues, live updates and
  `/mcp`. This includes `GET /users` and `GET /users/{id}`, so take a user's id
  from the response that created the account, from `accepted_user_id` of their
  [invitation](#inviting-people), or from the audit log.
- Exports and imports, because each belongs to the administrator who started it.
  Use an administrator's own API key.

The key cannot demote or deactivate the last active administrator. Its changes
are in the audit log without an actor and with `"via": "master_key"`.

**Rotate** it by generating a new key, replacing the hash and restarting every
pod. The old key stops working on a pod when that pod restarts. **Remove** it by
unsetting the variable and restarting. If you manage the Secret yourself, restart
with `kubectl rollout restart deploy/oxidocket`: pods read a Secret only when
they start. If the key leaks, rotate or remove it at once, then look for
`"via": "master_key"` in the audit log export.

### Setting up a new instance with only the API

This is the whole way from an empty instance to its first administrator, without
a bootstrap password. The linked sections have the commands and the details.

1. [Generate the master admin API key](#the-master-admin-api-key) and keep it in a
   password manager.
2. Set `OXIDOCKET_ADMIN_API_KEY_HASH` to its hash and `OXIDOCKET_PUBLIC_URL` to the
   address people open, then start (or restart) every pod.
3. Define `$OXI` and `oxi` in your shell as shown in [the same
   section](#the-master-admin-api-key). `GET /admin/settings` shows that the key
   works.
4. Set up email with [SendGrid](#sendgrid) or [Amazon SES](#amazon-ses).
5. [Send a test message](#testing-the-settings) to yourself. Continue when it answers
   `"ok": true` and the message has arrived.
6. [Invite](#inviting-people) the future administrator, and wait until they have
   followed the link and the invitation's `state` is `accepted`.
7. [Promote them](#inviting-people): `PATCH /users/<accepted_user_id>` with
   `{"is_admin": true}`. It takes effect at once, also where they are already
   signed on.
8. Check the [audit log](#administration), `GET /admin/audit`. It lists the email
   settings, the test message, the invitation and the promotion, each with
   `"via": "master_key"`, and the person accepting and signing on. It does not list
   steps 1 to 3 or the delivery of the invitation, which the invitation itself shows.

From then on that person can administer the instance. If you no longer need the
master key, [remove it](#the-master-admin-api-key).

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
| `oxidocket_document_conversions_total` | counter | `outcome` | Office documents that this pod sent to the converter: `ready`, `unreadable`, `timeout`, `out_of_memory`, `result_too_large`, `unavailable` (no answer), `broken` (tried again), `interrupted` (the pod stopped) or `not_allowed` (switched off meanwhile). |
| `oxidocket_document_conversion_duration_seconds` | histogram | | Time of one conversion. |
| `oxidocket_build_info` | info | `version` | |

Example queries and alerts:

```promql
# p95 latency per route
histogram_quantile(0.95, sum by (le, route) (rate(oxidocket_http_request_duration_seconds_bucket[5m])))
# 5xx ratio
sum(rate(oxidocket_http_requests_total{status=~"5.."}[5m])) / sum(rate(oxidocket_http_requests_total[5m]))
# job backlog is stuck (alert at > 600 for 10m)
max(oxidocket_jobs_oldest_queued_age_seconds)
# the converter does not answer
sum(rate(oxidocket_document_conversions_total{outcome="unavailable"}[10m])) > 0
# pool saturation per pod (alert at > 0.9)
oxidocket_db_pool_connections{state="active"} / oxidocket_db_pool_max_connections
```

## Scaling

The pods are **stateless**. Sessions, jobs, locks and live-update fan-out all
go through PostgreSQL, so you scale by adding replicas: set `replicaCount`,
or enable `autoscaling` (an HPA on CPU, plus memory if you set it).

**Check the database connection budget.** Each pod opens up to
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
connections requests need, and never block each other. Each job slot uses 3: (an export's
snapshot reader and writer, or an import's transaction and the reader of its
upload, plus the job's heartbeat). The pool connects only while jobs run and
closes idle connections after a minute.

A job that fails because the database is busy or unreachable is queued again
and retried later (after 10 s, 40 s, 90 s, …, up to its attempt limit: 3 attempts
for most jobs, 31 for [invitation](#inviting-people) and [token expiry](#maximum-api-token-lifetime) emails), not failed for good. If the database is still down when the job ends, the worker
keeps trying to record that (after 0.5 s, then doubling up to 30 s) and does so
as soon as the database is back. It gives up after the job's 5-minute lease, or
at shutdown; the job is then re-queued when the lease expires.

Guidance:

- **2–3 replicas** cover most teams. They give you redundancy across zones,
  and the PDB plus topology spread keep at least one pod up during node
  drains.
- **CPU**: password hashing (Argon2id) makes sign-ons the most CPU-intensive
  requests. The default request is `100m`; size requests from the real load
  you observe, because the HPA computes utilization from them.
- **Memory**: an idle pod used about 3 MiB in local testing; usage grows with
  concurrent requests and large jobs. 50 people at work took 40 MiB, and an
  import of 6,000 pages 77. The limit of 768 MiB is for people who try to use
  up the memory: with 512 MiB they can get a pod killed. It leaves room for one
  large export or import at a time per pod (`OXIDOCKET_PORTABILITY_JOBS=1`).
  Add about 150 MiB of limit per extra job slot; the measurements are in
  [data-ownership.md](data-ownership.md#sizing-and-limits). Adjust the limit
  from observed usage (`container_memory_working_set_bytes`).
- **Background jobs** run on every pod (`OXIDOCKET_WORKERS` each) and are
  claimed with `SKIP LOCKED`, so more pods means more job throughput. Watch
  `oxidocket_jobs_oldest_queued_age_seconds`.
- **PostgreSQL** is the scaling limit. Give it fast storage and enough
  `shared_buffers`. Add read replicas only once a future release supports
  them.

### Large requests

A request to the API can have 2 MiB, one that writes a page or goes to `/mcp` 3 MiB, and its
JSON at most 20,000 values (400 otherwise). Archives are not held in memory and have [limits of
their own](#configuration-reference). An answer about wrong values has at most 20 messages for
one field.

So that large requests cannot use up the memory of a pod, each pod holds at most 48 MiB of
them at once, and 16 MiB for one person. The first 64 KiB of each request do not count, so
ordinary requests, signing on and health checks always pass. Whoever is over the limit
gets `503` with `Retry-After` at once. A request that counts must arrive within 20 seconds, or
it gets `408`. The limits are per pod and cannot be configured.

Long answers are limited as well. A list ends early at 512 KiB of texts, with a `next_cursor` for the
rest. The long answers that a pod builds or sends at once take at most 36 MiB, and 12 MiB for one
person; answers to changes that the client has not read yet take at most 24 MiB more, and 10 MiB for one
person. Whoever is over the limit waits for up to 2 seconds (agents: 10). Then a list comes in
shorter pages, and a single text over 64 KiB gets `503` with `Retry-After`, as does a list that
begins with a very long one. A slow client gets its whole answer, but one that takes nothing of
it for a minute is disconnected. So is one that reads for longer than a minute while there is no
room for the answers of others.

Each pod also limits what is not finished: 256 requests at once (64 for one person, of which 8 always
pass and do not count), changes on three quarters of its database connections (a quarter of those for
one person), 2 archives that are uploaded (1 for one person), 20 files that are uploaded (4 for one
person), and 4,096 live-update streams (32 for one person). A request counts from when all of it has
arrived until the client has read its answer; 64 more can be on their way, on the same terms.
Over a limit it gets `503` with `Retry-After` (a file that is uploaded `429`, and the UI tries again), and
nothing was changed. Files that are opened are sent in small pieces that take turns, those who have
the least first. If a pod has nothing left for someone, it disconnects a client that takes more than 5
seconds for a piece (64 KiB if it is slow); it can go on with `Range`. Health checks, signing on
and the files of the UI do not count. Limit the number of connections and the size of request
headers in your Ingress.

Someone who is not signed on can send at most 64 KiB (`413` otherwise). The one exception is a
SAML response from your identity provider, which can have 256 KiB. Ordinary ones are far
smaller than 64 KiB and always pass. Those over 64 KiB, for example with many hundreds of
groups, share 16 MiB per pod. Anyone can send such requests, so under
an attack these sign-ons can get `503`. To avoid that, let the provider send only the groups
that OxiDocket needs.

## Backup and restore

Your data lives entirely in PostgreSQL. Back up the database together with
`OXIDOCKET_SECRET_KEY`: without the key, the encrypted data cannot be read
(see [The secret key](#the-secret-key)). This is also true for the personal projects
in an [application export](#2-application-export-portability). Use two complementary kinds of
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

OxiDocket can export single projects or the whole instance to a versioned,
documented **export archive**, through the API. See
[data-ownership.md](data-ownership.md). Use it to move data between instances or versions, to give a
project to another team, or to keep a readable copy outside PostgreSQL. It does
not replace `pg_dump`, because it leaves out sessions, jobs and the audit log.

**Keep `OXIDOCKET_SECRET_KEY` with an instance export, too.** Personal projects are in it, but
sealed with this key, because administrators may not read them. An instance with another key
imports everything else and leaves the personal projects out. If the server and its key are
lost, nobody can open them any more. The dry run of an import says how many are left out and
why, before anything is written.

**Before you move to an instance with another key,** ask everyone who has a personal
project (`GET /admin/spaces` lists them) to export it while the old instance still runs.
OxiDocket does not tell the owners whose personal projects are left out. See
[What a backup shows](personal-projects.md#what-a-backup-shows).

## Personal data at rest

Personally identifying information is encrypted **by the application** before
it reaches the database, so a database dump, a replica, a backup or an
administrator with SQL access sees no readable email addresses. Disk or volume
encryption is a good complement, not a substitute.

**What is encrypted today:** email addresses (`users.email_ct`), the
identity-provider identity of SSO accounts (`users.external_id_ct`: a SAML
`NameID` is often an email address and an LDAP subject a distinguished name),
usernames, display names and avatar URLs (`users.username_ct`,
`display_name_ct`, `avatar_url_ct`), the client IP address and user agent of every session
(`sessions.ip_ct`, `user_agent_ct`), the sender of outgoing email
(`email_settings.from_address_ct`, `from_name_ct`, `reply_to_ct`), the addresses of
invitations (`invitations.email_ct`), the personal values in audit payloads and
import results, and the staged export and import archives. Email addresses that
people write into free text (descriptions, comments, history, pages, filter queries,
token names) are sealed too, see [Free text and erasure](#free-text-and-erasure).
[Attached files](#attachments), their names and their [previews](#office-previews)
are sealed whole.
`src/pii.rs` classifies every text,
jsonb, bytea and text-array column, and a test fails when a column is added
without a class.

- **Cipher.** XChaCha20-Poly1305 with a random 192-bit nonce per value. The
  associated data names the table, the column and the user id, so a value
  copied to another row or column does not open. The stored format starts with
  a version byte so a keyring can be added later.
- **Finding an account.** Sign-on by email, signup and SSO account matching need
  exact lookups, and uniqueness needs to compare email addresses. For that the row
  (like that of an invitation) also stores `email_bidx`, a keyed HMAC-SHA-256 of the normalized address
  (lower-cased, domain in IDNA form; this is Unicode lower-casing, not full case
  folding, so for example the Greek `ας` and `ασ` stay different addresses). Without `OXIDOCKET_SECRET_KEY` it reveals
  nothing, but equal addresses have equal indexes, so someone holding the
  database can tell that two rows share an address.
- **Searching.** The database cannot do the administrator search for a
  fragment of an email address (`GET /users?q=`). The application decrypts
  every stored address and filters in memory. The matching ids go back into the
  query, so paging and counts are unchanged. Non-administrators never match on
  addresses, so they cannot list them. Scanning 50,000 users takes about 46 ms
  (release build, local PostgreSQL). The whole `GET /users?q=` request takes
  90 to 120 ms when nothing is cached. So each pod keeps the decrypted,
  lower-cased addresses in memory for at most 60 seconds. It drops them at
  once when any address changes on any pod: every write announces the change
  through the same Postgres NOTIFY channel as other events. If a notification
  is missed, the cache is at most 60 seconds old. Searches that arrive during
  a reload share one scan. A cached request takes about 35 to 70 ms at 50,000
  users, almost all of it the rest of the query. 20 concurrent uncached
  searches take about 0.25 s. The cache holds up to 250,000 users and is not
  used above that.
- **Elsewhere.** The audit log records that an email address *changed*, not
  the new value. The sign-on limiter keys failed sign-ons by email with a keyed
  digest. The stored analysis of an uploaded archive seals the addresses it
  holds. SSO subjects that look like an email are logged as a digest. Logs
  never contain addresses. The identity subject gets the same blind-index treatment as the
  address (unique per sign-on source), and the provider part stays readable so
  provider-level checks keep working. An identity imported from an archive that
  does not have the `<provider id>:<subject>` shape (a hand-edited archive) is
  stored and matched like any other, but has no readable provider part, so
  unlinking it and the provider-level checks do not see it; it can never match a
  real sign-on anyway.
- **Archives are not the database.** An export archive can carry email
  addresses in plaintext; see
  [data-ownership.md](data-ownership.md#one-project-or-several-together). The copy that waits in the database for 24 hours (`portability_chunks`) is
  sealed chunk by chunk (the archive id and position are part of the
  associated data) and opened again on download and import, so the downloaded
  file is unchanged.

### The secret key

`OXIDOCKET_SECRET_KEY` is 32 random bytes, base64-encoded (44 characters).
Generate it once with `openssl rand -base64 32`. Give every pod the same key,
keep it in a Secret, and back it up together with the database. The chart
generates one if you leave it empty.

- **What it protects.** It encrypts the personal data above and the stored
  SSO credentials (LDAP bind passwords, OIDC client secrets, SAML keys) and email
  provider credentials, and it keys the blind indexes.
- **Never change it.** The first start records a check value of the key in
  the database (`instance_key_check`). Every later start (`serve`, `migrate`,
  `create-admin`, also with `OXIDOCKET_SKIP_MIGRATIONS=1`) compares it and
  **refuses to start with a different key**, so data is never stored under a
  second key. There is one instance key. Rotation and a versioned keyring are
  not implemented yet (the stored format reserves a version byte for them).
- **If the key is lost,** the encrypted data cannot be recovered: restore the
  key from your backup. As a last resort, an administrator with SQL access can
  `DELETE FROM instance_key_check`, start with a new key and enter every email
  address again. Values sealed before stay unreadable: the health check
  *Stored email addresses cannot be read* counts them, users show no email
  until an administrator sets a new address with `PATCH /users/{id}`, and SSO
  providers need their secrets entered again (see [sso.md](sso.md#server-configuration)), and so do the
  [email settings](#outgoing-email).
- **Chart upgrades.** Chart 0.1.0 generated an incompatible key. Chart 0.2.0
  refuses to upgrade until you replace it.

### Free text and erasure

Email addresses written into summaries, descriptions, comments, issue history,
pages and their versions, project descriptions, sprint goals, saved filters, board scopes and token names
are found when the text is saved, sealed in the `pi_values` table, and replaced
in the text by an opaque reference; reading interpolates them back, so nothing
changes for users. The database holds no readable address (a database dump shows
references and ciphertext). The design, what is and is not detected and the
known gaps are in [ARCHITECTURE.md](ARCHITECTURE.md#personal-data-in-free-text-data-protection-impact).

- **Right to be forgotten.** Administrators find and erase an address (for `oxi`
  and `$OXI`, see [The master admin API key](#the-master-admin-api-key)):

  ```sh
  oxi -s -X POST "$OXI/admin/pi/find" \
       -H 'content-type: application/json' -d '{"email": "ada@example.com"}'
  ```

  ```json
  {"kind":"email","count":3,"exact":2,"aliases":1,"owners":[{"owner_table":"issues",
    "owner_id":"...","owner_column":"description","project_key":"OXI",
    "issue_key":"OXI-12","match":"exact"}, ...],"invitations":1,
    "personal_spaces_included":true,"attachments_not_searched":12}
  ```

  `"personal_spaces_included": false` means that you used an API token that [does not include
  personal projects](personal-projects.md#api-tokens-of-administrators), so there may be more.

  ```sh
  oxi -s -X POST "$OXI/admin/pi/erase" \
       -H 'content-type: application/json' -d '{"email": "ada@example.com"}'
  ```

  ```json
  {"kind":"email","erased":2,"exact":2,"aliases":0,"aliases_kept":1,"invitations":1,
    "personal_spaces_erased":true,"personal_spaces_counted":true,"attachments_not_searched":12}
  ```

  `erase` always covers personal projects. With a token that does not include them, the numbers
  leave out what was in them, and `personal_spaces_counted` is `false`.

  `match` is `exact` where the text holds the address and `alias` where it holds
  something that reads as it with a word glued to it (`ada@example.com.Thanks`,
  `ada@example.com谢谢`): that may be another person's address
  (`ada@example.com.cloud`). `erase` deletes the exact ones and leaves the
  aliases (it reports how many in `aliases_kept`); review them in `find`, and
  erase again with `"include_aliases": true` when they are the same person.

  Erasing deletes the stored values (the address is gone from these texts for
  good: backups taken before the call still hold it, as with any erasure), and
  every text that mentioned it reads `[removed]`. The [invitations](#inviting-people) sent to the
  address are deleted too, in any state (`invitations` is their number), and a
  link that is still open stops working. Erasing is idempotent and matches the address in
  any case. The audit log records that a lookup or an erasure happened, its
  kind and count, never the address. A lookup lists at most 500 places (and
  the total). It does not touch the account of a user with that address, also
  one created with an invitation: deactivate or delete the user separately.
- **Pages** are named in `find` by their `page_short_id`, so open `/p/<short id>`.
  A page in someone's personal project is
  [counted, but not shown](personal-projects.md#for-administrators).
- **Attachments are not covered.** Neither the names nor the contents of
  [attached files](#attachments) are searched or erased;
  `attachments_not_searched` says how many there are. To remove an address from
  them, ask the person which files it is in, or look through the issues that
  `find` lists, and delete those files: `DELETE /api/v1/attachments/<id>`, with
  the id from the link in the text. That deletes the name, the content and its
  [preview](#office-previews). A page that was moved to another project may have
  a copy there, with a name of its own, which keeps the content: delete it too. The audit entry
  `page.move_in` in that project says in `files_copied` how many there were.
  Files that no text refers to go by themselves after 30 days; a project
  administrator can delete them sooner (see [Attachments](#attachments)). As
  with texts, earlier backups still hold them.
- **Archives** carry the text as written (users own their data); an archive
  made before an erasure still contains the address.
- **Cost.** Reading a page of issues or comments costs one extra query to
  resolve the references on it, and none when the page holds no address.
  Measured with `tests/pi_bench.rs` (debug build, local PostgreSQL, 100,000
  issues and 300,000 comments, a tenth of them with one to three addresses,
  best of five; "plain" is the same data with the addresses written in the
  text, as before the feature):

  | | plain | tokenized |
  |---|---|---|
  | issue list page (50, with descriptions) | 21.7 ms | 22.3 ms |
  | issue detail | 4.0 ms | 4.6 ms |
  | 50 comments, all with addresses | 10.9 ms | 23.7 ms |
  | activity feed (50 comments) | 11.6 ms | 23.0 ms |
  | quick search, a word | 26.7 ms | 29.9 ms |
  | OQL `comment ~` an address | 0.50 s | 0.54 s |
  | export of the project (400,000 rows) | 19.1 s | 28.1 s |

  The export reads a row's values only when one of its texts holds a
  reference (before that guard: 39.6 s plain, 58.4 s tokenized).

  The next table shows searches for an email address, in milliseconds. Each
  value is the sixth run on a connection, so the generic plan is cached. The
  searches run as an administrator and as a member who cannot see every
  project. A member's searches run without bitmap scans and with generic plans
  (`search::guard`). The popular address is in a tenth of the issues, and
  40,000 more values of it sit in a project the member cannot see; the rare one
  is in one issue; the absent one in none. The plain build does not search
  addresses at all (its text is searched as words): its columns show the cost of
  the rest of the search.

  | | admin plain | admin tokenized | member plain | member tokenized |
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
  Addresses are searched by index, so the cost of a search does not depend on
  how many values of the address exist, hidden ones included. A statement over
  a whole table joins one set of hits: a value's own blind index and the
  `pi_value_aliases` side table, limited to the caller's visible projects
  through `(value_bidx, project_id)`. A short list of candidate rows (the
  quick search's window) looks up the owner index once per row. Nothing needs
  a bitmap scan.

### Names, sessions, the sign-on limiter and the audit log

- **Usernames** are sealed (`users.username_ct`, bound to the user id) and found
  through a blind index (`username_bidx`, HMAC-SHA-256 of the lower-cased
  name, its own key context). The unique index is on the blind index, so two
  concurrent signups of one name give exactly one account. Sign-on, `/users/{name}`,
  `@mentions`, OQL `assignee = alice` and the importer use the index.
- **Display names and avatar URLs** are sealed per row and column.
  - **What uses the directory.** Anything that matches a fragment of a name or
    orders by a name uses a per-pod **directory** of decrypted
    `(id, username, display name, email)`. It serves `GET /users?q=`, the `@`
    autocomplete, the user resolver, OQL name filters and sorting, the OQL
    editor's suggestions and the hard WIP limits. Email addresses are matched
    only for administrators.
  - **How it stays current.** A change to a name or email address on any pod
    names the users it touched. Every pod reads just those rows again and
    replaces their entries (the others are shared, not copied), so a rename
    costs one row, not a rescan. Only a change that touches many users (an
    import) or a missed announcement drops the whole directory. Above 250,000
    users, the whole directory is dropped at most every 30 seconds, so search
    results there can be up to 30 seconds old. Entries are never more than 60
    seconds old, because a full rescan runs every 60 seconds. One scan or
    refresh runs at a time per pod.
  - **Cost.** A search or keystroke never reads or decrypts the table. It
    scans the in-memory directory (about a millisecond at 50,000 users). The
    scan that rebuilds the directory takes about 0.2 s, and concurrent callers
    share it.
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
- **Sessions** keep the client IP address and user agent sealed, bound to the session id
  (`ip_ct`, `user_agent_ct`); the session list and the administrator view
  decrypt them. The **sign-on limiter** stores only keyed digests (`h1:<hex>`)
  of the typed identifier and of the client IP address bucket, never the text.
- **Audit entries** record user ids, not names. Values kept for a security
  review (a sign-on's client IP address and user agent, a rename's old and new display
  name, the usernames of accounts an import created) are sealed inside the
  payload (`{"sealed": ...}`, bound to the entry's `entry` id) and shown
  decrypted to administrators reading the log. **Issue history** stores an
  assignee by id and looks the name up when read. **Jobs** carry ids, and an
  import's stored result seals the usernames it lists.
- **Cost** (release build, 50,000 users and 100,000 issues, local PostgreSQL,
  `tests/pii_bench.rs`; best of five):

  | Request | ms |
  |---|---|
  | `GET /users?q=surname5` | 6 (about 100 for the first call after a whole-directory drop, because of the scan) |
  | `GET /users?q=al` (half the users) | 3 |
  | `GET /users?is_active=true&limit=50` | 2 |
  | `GET /users?limit=50` | 2 |
  | the `@` autocomplete | 7 |
  | sign-on (mostly Argon2) | 17 |
  | OQL `ORDER BY assignee`, all 100,000 issues | about 50 |
  | OQL `ORDER BY assignee`, a 10-issue project | 36 (sorted by priority: 18) |

  `ORDER BY assignee` costs most. Ranking happens in the directory, and the
  database gets the ranks of the people in the results.
- **Memory** (the shipped container image, `podman run --memory 512m`, 50,000
  users, resident set of the server process): 41 MB at start, 60 MB with the
  directory loaded, 59 MB (peak 63 MB) after 200 renames each followed by an
  `@` search, 61 MB (peak 80 MB) after 20 created accounts, 84 MB (peak 89 MB)
  after two full 60-second rescans. A rename updates one entry, so the
  directory is not rebuilt; the full rescan is the only time two copies exist.
- **Logs** never contain names, addresses or user agents at info level or above
  (request logs show `/users/:username`, `/spaces/:name`, `/projects/:name` and
  `/u/:path` instead).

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
`POST /me/tokens` grants together with `read` and `write`), or with
[the master admin API key](#the-master-admin-api-key). Settings edits
carry optimistic concurrency: send the `ETag` from `GET /admin/settings`
back as `If-Match`, and a `409` with the current document means someone
else saved first.

**Instance settings** (`GET/PATCH /admin/settings`) live in the database
and take effect on every pod within seconds, without a redeploy: instance
name and logo, the default theme, an announcement banner (Markdown,
severity, optional expiry), the signup policy (`off`, `open`, or
`domains` with an allow-list), the default project visibility, a session
lifetime, a [maximum API token lifetime](#maximum-api-token-lifetime), whether
people can have a [personal project](#personal-projects), the
[attachment limits](#attachments), [office previews](#office-previews) and
maintenance mode. `GET /instance` is public and gives the sign-on
page the name, logo, banner, signup availability and maintenance state. Every
settings change is written to the audit log with a before/after diff. Two
settings override environment variables when set, and fall back to them when
`null`:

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
Each client IP address (IPv6: each /64) gets `OXIDOCKET_LOGIN_MAX_PER_USER` (10)
signup attempts per window, successful or not. Sign-on itself does not leak:
every failure gets the same answer, and so does a lockout. If account names
or email addresses are sensitive for you, keep signup `off` and create
accounts as an administrator or [invite people](#inviting-people). `domains` mode does **not** help
here: addresses are not verified, so anyone can type an allowed address and
probe usernames the same way.

Usernames and the names of [personal projects](#personal-projects) share one
namespace, so the same answer can mean that a personal project has the name, or had it in
the last 90 days. It does not say which.

**Maintenance mode** makes API writes by anyone but an administrator fail
with `503` and a `Retry-After` header (from `expected_end_at`, else 5
minutes); the problem `detail` is your message followed by "Try again in
about N minutes." Reads keep working. These writes stay open for everyone:

- everything under `/api/v1/auth/` except creating an account with
  `POST /auth/signup` or `POST /auth/invitations/accept` (signing on
  and out, so an administrator can always get in to switch it off);
- `PUT /api/v1/me/preferences` (personal UI preferences such as the theme).

**What administrators see in the audit log.** The log covers every project,
also those an administrator is not a member of and those whose issues or pages
are turned off. An entry names what it is about: a project by its name and key,
an issue by its key, and a board, sprint, status, issue type or saved filter by
its name. Entries about deleted issues keep the summary (with email addresses
removed). Turning issues off hides them in the project, but not here. A page is
only named by its short id: its title, address and text are never in the log.
Entries about a [personal project](personal-projects.md#for-administrators) say whose it was
and nothing about its pages is recorded. An API token sees them only [if it includes personal
projects](personal-projects.md#api-tokens-of-administrators).

**Consoles**: `/admin/audit` (filters, keyset pages) and
`/admin/audit/export?format=ndjson|csv` for compliance exports; `/admin/jobs`
with retry, cancel and `/admin/jobs/stats`; `/admin/sessions` and
`DELETE /admin/users/{id}/sessions` to sign someone out everywhere.

**Health checks**: `GET /admin/system/health-checks` runs named checks (HTTPS
public URL, secret key, proxy hops, number of administrators, bootstrap
password, master admin API key, stuck or failed jobs, migrations, maintenance
mode, signup policy, email, office previews)
and returns `ok`, `warn` or `fail` with a hint for each. `GET /admin/system`
shows the version, uptime, database, migrations, counts and job queue.

### Personal projects

The setting `personal_spaces_enabled` (on by default) lets everyone have a private project
for pages. [Personal projects](personal-projects.md) says what administrators can and cannot
see, how to give the one of someone who left to another person, and what the audit log
and the search for email addresses show about them.

### Access without signing on

The setting `public_access_enabled` (off by default) lets project admins open the issues or
pages of a project to everyone who can reach the server. [Access without signing
on](public-access.md) says what people see then.

### Attachments

People can attach files to issues, comments and pages. Two instance settings
limit them:

| Setting | Default | Range | Limits |
|---------|---------|-------|--------|
| `max_attachment_mib` | `25` | 1 to 1024 | One file, in MiB |
| `max_project_attachments_mib` | `5120` (5 GiB) | 1 to 1048576 (1 TiB) | All files of one project, also a personal one, in MiB |

A lower limit deletes nothing: it only refuses new files. The first limit cannot
be more than the second. Each person can send 4 files at a time. An
upload is refused with 409 `unused_quota_exceeded` if the person's files in the
project that no text has ever used would then take more than 10 times
`max_attachment_mib`. It only refuses new uploads and
deletes nothing.

- **Storage.** The files are encrypted with
  [the secret key](#the-secret-key) and stored in PostgreSQL. So the database
  and its backups grow with them, and encrypted content does not compress. An
  [application export](#2-application-export-portability) contains the files that
  a text uses.
- **Cleanup.** A file that no text has referred to for 30 days is deleted. A
  job (`attachments.cleanup`) looks for them every hour. Every version of a page
  counts as a text, also while the page is in the trash or the pages of the
  project are turned off. So a file goes 30 days after the last version that
  shows it is gone. The history of an issue does not count: a picture that was
  removed from a description is gone from its history after 30 days. Uploads that never
  finished are removed within minutes after `OXIDOCKET_UPLOAD_TIMEOUT_SECS`.
- **Unused files**, which no text refers to now, can be read only by the person
  who uploaded them. People find and delete their own in their settings, under
  Files; project administrators see everyone's, and the space in use, in the
  project settings. `GET /api/v1/projects/<KEY>/attachments/unused` lists the
  size, uploader and date of your own, and for project administrators of
  everyone's. Delete one with
  `DELETE /api/v1/attachments/<id>?unused_only=true`: if a text uses the file by
  then, the answer is 409 `attachment_in_use` and the file stays. A link to such
  a file counts only when the person who uploaded it writes the link. If someone
  else wrote it there first, the uploader uploads the file again and uses the new
  link. A file that a text used before counts again as soon as its uploader
  saves a text with it. OxiDocket cannot tell in two cases that someone else
  wrote a link: when the uploader creates a new issue, comment or page from text
  that has it, and when they save an old copy of an issue or comment after the
  link was removed there. Both make the file readable, so look at links in text
  that you take over.
- **Hidden files.** Turning issues or pages off hides the files that only they
  use, and keeps them. They count in the space of the project. To delete one,
  turn the area on first. Files that only pages in the trash use can be read by
  the members of the project.
- **Moving pages.** A page that moves to another project takes its files along.
  One that something in the old project still uses is copied. The copy counts
  in full in the other project, but takes no more space in the database. The
  move is refused with 409 `attachment_quota_exceeded` if the files do not fit
  there, and with 409 `move_too_large` if the copied files are used in too much
  text (32 MiB, old versions included). Then put the pages that share files under
  one page and move that one: files that only the moved pages use are not copied.
  It does not help to remove a file from a page that stays, because its old
  versions still use it. Issues and comments have no old versions, so there it
  does.
- **Ingress.** Your proxy must accept bodies as large as the largest file, and
  should pass them on without buffering. The ingress-nginx annotations are in
  [data-ownership.md](data-ownership.md); `proxy-body-size` has to be at least
  `max_attachment_mib`.
- **Places in photos.** The editor takes the place where a photo was taken out of
  the file before it uploads it, unless the person keeps it. If the photo has
  Content Credentials (a signed record of its origin), they are removed with the
  place. It finds the usual fields for a place and those of some camera makers,
  not every note that a camera may keep. It does not check videos. The server
  changes nothing: a photo that a program sends to the API is stored with all
  that is in it.
- **Scanning.** OxiDocket does not scan files for malware. It finds the type of
  a file from its content and lets browsers show only images; anything else is
  a download.

### Office previews

OxiDocket can show text documents, presentations and spreadsheets as PDF
(Word, PowerPoint, Excel and OpenDocument files). It does not read them itself:
a separate service, [Gotenberg](https://gotenberg.dev) with LibreOffice,
converts them. **It is off by default.** Without it everything else works, and
people download such files. PDF files need no converter.

**Read this first.** The converter opens files that anyone with an account may
have written, in a large program with a long history of security holes. Take it
for hostile:

- Give it no way out. The Compose file and the chart do that. In the chart it
  needs `networkPolicy.enabled` and a network plugin that enforces policies.
  Test that: from the converter's pod, no address may answer.
- Keep `unsafe_previews_enabled` off unless you trust everyone who can attach
  files. [GHSA-84jm-m229-j23p](https://github.com/gotenberg/gotenberg/security/advisories/GHSA-84jm-m229-j23p)
  lets a crafted Excel file run code in the converter. On 2026-12-25 every
  release had this hole, and no fixed image existed.
- What remains with the switch off: LibreOffice still reads text documents and
  presentations from everyone who can attach files. OxiDocket takes them apart
  first and sends a new file (see below), so none of them can
  bring a spreadsheet, an embedded file or a macro along. That does not help
  against a hole in how LibreOffice reads texts, slides or pictures.
- What an attacker could get there: the documents converted after theirs, and a
  way to send false PDFs. There are no credentials, no names of files or people
  and no database access in the converter. In Compose it can reach the ports of
  OxiDocket itself, because they share a network; in the chart it cannot.

**Set it up.**

| Where | How |
|-------|-----|
| Compose | `OXIDOCKET_CONVERTER_URL=http://converter:3000 podman compose -f deploy/compose.yaml --profile converter up -d` |
| Chart | `converter.enabled=true`. `converter.replicas` pods convert up to as many documents at once. |
| Your own Gotenberg | `OXIDOCKET_CONVERTER_URL` (chart: `converter.url`). Take the environment of `converter` in `deploy/compose.yaml`, and isolate it. `LIBREOFFICE_MAX_QUEUE_SIZE` must be `1`: a document that waits in the converter uses up its 60 s there and then fails for good, although another one was slow. |

The address comes only from the environment, so an administrator of the
application cannot point it at something else in your network. OxiDocket follows
no redirects and uses no proxy to reach it.

Two instance settings switch it at runtime:

| Setting | Default | Meaning |
|---------|---------|---------|
| `office_previews_enabled` | `true` | Previews at all, if there is a converter |
| `unsafe_previews_enabled` | `false` | Also what OxiDocket cannot make safe first: spreadsheets (`.xlsx`, `.ods`, `.xls`) and the other old formats (`.doc`, `.ppt`, `.rtf`). They are sent as they are. |

While a switch is off, previews that exist are not shown either. The health
check `converter` says whether the converter answers, and warns while
`unsafe_previews_enabled` is on.

**What the converter gets.** LibreOffice decides by the content how to read a
file, whatever its name. So OxiDocket does not search for dangerous files. It makes a new Word, PowerPoint
or OpenDocument file from the parts that it knows, with the switch on or off:

- **Kept:** text, styles, tables, headers, notes, slides with their masters,
  drawings, charts with the numbers stored in them, SmartArt, formulas in Office
  files, and pictures (PNG, JPEG, GIF, WebP, TIFF, BMP, EMF, WMF).
- **Shown as the picture that the document has of them:** embedded files,
  and charts and formulas in OpenDocument files. If a document has no such
  picture, readers see nothing there.
- **Left out:** the embedded files themselves, workbooks behind charts, macros,
  controls and OpenDocument form fields, chart types that are newer than Office
  2013 (such as funnels), embedded fonts (another font takes their place), sound
  and video, SVG and PDF pictures (programs store a PNG next to them, which is
  shown), the targets of links (the text stays), comments and speaker notes of
  slides, and everything that OxiDocket does not know.
- **Fields that load another file** show the result that is stored in the
  document. In Office files their instructions stay, but nothing that they name
  is in the new file. LibreOffice opened none of them in our tests, and the
  converter has no way out.

A document whose main part is not what it should be, that has a DTD or another
encoding than UTF-8, or that names the same attribute twice is not sent. Nor is
one that is too much work: what is read of it and what is written may be 256 MiB
unpacked, together.

If something is missing that readers would have seen, such as a chart without a
stored picture, a form field or a control, the preview says so (`incomplete` in
the API). It does not say so for fonts, sound, links and comments.

EMF, WMF and SVM pictures are drawings that LibreOffice has to run, and its
readers for them have had holes before. They are kept, because many documents
show equations, embedded tables and charts only in this way: 51 of the 796
documents that we tested with have one.

**What happens.** The first person who looks at a file starts its conversion;
an upload does not. Files wait in a queue, and people take turns, so many files
of one person do not hold up the others. The PDF is encrypted and stored like
the file, can be read by exactly those who can read the file, and is deleted
with it. Copies of a file share it. It takes space in the database but does not
count in the quota of the project. A preview that nobody opened for 30 days is
deleted, and made again when somebody asks.

| Limit | Value |
|-------|-------|
| File | 25 MiB |
| Result | 32 MiB, and the first 200 pages. The page says if there are more. |
| Time | 20 s to make the new file, and 60 s in the converter |
| At once | `OXIDOCKET_CONVERTER_PARALLEL` for all servers together, and 2 for each server, because it holds the file, the new file and the PDF in memory. With more than 2, run more servers. |
| Memory | 1280 MiB for the container: 700 MB for LibreOffice and 512 MiB for its files |

A document that is damaged, protected by a password, too slow or too large fails
once and for all. If the converter breaks, OxiDocket tries 3 times. If the server
itself is killed while it has a document, it tries once more. After a second time
nothing happens for a day: then the next person who looks starts it a last time,
and a third time is final. An ordinary restart does not count. If the converter
does not answer, the next person who looks a minute later starts it again. What
failed for good is forgotten after 30 days, and can be tried again then.

**What it takes.** Measured with the image and limits of the Compose file on 2
CPUs of an ARM laptop, from the request to the finished preview. Memory is the
peak of the container without its files.

| Files | Time | Memory |
|-------|------|--------|
| Word and OpenDocument text, 0.1 to 2.9 MB, 2 to 54 pages | 0.5 to 1.4 s | 105 to 196 MiB |
| PowerPoint and OpenDocument presentations, 0.2 to 2.2 MB, 1 to 28 pages | 0.5 to 3.0 s | 109 to 387 MiB |
| Excel and OpenDocument spreadsheets, 0.2 to 2.6 MB, 3 to 66 pages | 0.4 to 3.3 s | 107 to 198 MiB |
| A spreadsheet with 300,000 rows (first 200 pages) | 5.6 s | 193 MiB |
| A text of 3,000 pages | given up after 60 s | 207 MiB |
| A file of 0.7 MB that unpacks to 700 MB | refused after 2.6 s | 512 MiB of files |

**The version.** The image is `gotenberg:9.16.0-libreoffice`, the variant
without Chromium, pinned by digest. It was the newest release on 2026-12-25 and
has the fixes for all other published advisories. Older ones have more known
holes, among them
[GHSA-3v3v-7mvv-p8cw](https://github.com/gotenberg/gotenberg/security/advisories/GHSA-3v3v-7mvv-p8cw)
(before 9.11.1), with which a document could reach internal services. Follow the
[advisories](https://github.com/gotenberg/gotenberg/security/advisories) and
update when a release brings LibreOffice 26.8.4.1 or later.

### Maximum API token lifetime

`max_token_lifetime_days` limits how long an API token may live after its
creation: `30`, `90` or `365` days (of 24 hours), or `null`, the default, for no
maximum. It covers every token people create, also those for `/mcp` only. It
does **not** cover [the master admin API key](#the-master-admin-api-key), which
the operator sets and rotates.

With a maximum, a new token needs an expiry within it. People can change the
expiry of their own tokens, but not beyond the maximum: to go on for longer, they
create a new token. An expired token never works again.

**Existing tokens.** When you set a maximum, or a shorter one, you must say what
happens to the tokens over it, in `existing_tokens`:

| `existing_tokens` | Tokens over the maximum |
|-------------------|-------------------------|
| `{"action": "expire_now"}` | stop working at once |
| `{"action": "grace", "days": 14}` | stop working in 14 days (1 to 365), or at the end of their own maximum if that is later; one that expires sooner anyway keeps its expiry |
| `{"action": "keep"}` | keep their expiry, even if they have none |

Tokens within the maximum never change, and a longer maximum, or none, extends
no token. To see how many tokens and people a maximum would affect, ask first:

```sh
oxi "$OXI/admin/token-policy/preview?max_lifetime_days=90"
```

```sh
oxi -X PATCH -H 'Content-Type: application/json' \
  -d '{"max_token_lifetime_days": 90, "existing_tokens": {"action": "grace", "days": 14}}' \
  "$OXI/admin/settings"
```

The response says how many tokens changed (`tokens_changed`), and so does the audit
log. If you chose `keep`, you can decide again later: send
`existing_tokens` alone, and it applies the maximum in force. The preview with that
maximum shows how many tokens are still over it.

**Restoring an instance archive** also restores its maximum, and keeps the tokens
that exist here. The import plan warns how many are over it. From the start of the
import until it ends, creating a token, changing its expiry and changing the
instance settings answer `503` (`overloaded`, with `Retry-After`) after about a
second: try again when the import is done. Everything else about tokens keeps
working.

**Emails before tokens expire.** With or without a maximum, people get an email about their
tokens that expire within 7 days: one message for all of them, once for
each token and expiry. Tokens made for 7 days or less are left out. Nobody gets more than
one of these emails in 24 hours, whatever they do with their tokens or their address. The
one exception is a provider that delivers a message but answers with an error: OxiDocket
takes that as not sent and tries again.
A token that becomes due in that time waits for the next email. If it expires
first, only the notice in the web UI warns about it. This needs
[outgoing email](#outgoing-email) and an `OXIDOCKET_PUBLIC_URL` that is not `localhost`; until both are set up, nothing is
sent and nothing is lost. The message names the tokens (the first ten; it counts the others)
and links to the page that manages them. `/admin/jobs?kind=tokens.expiry_warning` lists the jobs. A failed or
canceled one is repeated after a day, or after an hour if a token has less than two
days left. The exception is a provider that takes the message and does not
answer. The message may have arrived, so it counts as the email of that day: the
job fails, and there is another try 24 hours later. A person can get a copy on
each of those days, or none. A pod that stops while sending has the same effect.
Finished jobs are deleted after a week. Warnings are sent one at a time on each pod,
apart from invitations, which do not wait for them unless `OXIDOCKET_WORKERS` is `1`. An email provider that
hangs can therefore hold two workers per pod, about 10 seconds for each message, so with
`OXIDOCKET_WORKERS` at `2` other jobs may wait too.

### Inviting people

An administrator, or the [master admin API key](#the-master-admin-api-key)
before any account exists, invites a person by email address. The person gets a
link, opens it, chooses a username, display name and password, and is signed on.
Invitations work with signup `off`. They need:

- [outgoing email](#outgoing-email), set up and enabled;
- `OXIDOCKET_PUBLIC_URL` with the address people open. Unset, or with
  `localhost`, the link would lead to the reader's own machine;
- the web UI, which shows the page behind the link. The image includes it;
- username and password sign-on. If it is turned off, people use
  [single sign-on](sso.md) instead, which by default creates their account the
  first time.

If email, the public URL or password sign-on is missing, inviting answers `409`
and says which. For `oxi` and `$OXI`, see [The master admin API
key](#the-master-admin-api-key).

**Invite.** The response has the id of the invitation:

```sh
oxi -X POST -H 'Content-Type: application/json' \
  -d '{"email": "ada@example.com"}' "$OXI/admin/invitations"
```

**Follow up.** See whether one was sent and accepted, or list those still open:

```sh
oxi "$OXI/admin/invitations/<invitation id>"
```

```sh
oxi "$OXI/admin/invitations?state=pending"
```

**Send it again** with a new link:

```sh
oxi -X POST "$OXI/admin/invitations/<invitation id>/resend"
```

**Withdraw it:**

```sh
oxi -X POST "$OXI/admin/invitations/<invitation id>/revoke"
```

**Make them an administrator.** An invitation never grants that, not even to the
first account of an instance. Once `state` is `accepted`, `accepted_user_id` is
the id of the account. The request is the same for any other user id:

```sh
oxi -X PATCH -H 'Content-Type: application/json' \
  -d '{"is_admin": true}' "$OXI/users/<accepted_user_id>"
```

As soon as someone has accepted, `OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD` no longer
creates an account, because the instance has a user.

**States.** `pending`, `accepted`, `expired` (after 7 days) and `revoked`.
Resending starts a new 7 days, also for an expired invitation, and ends the
earlier link. An address has one account or one pending invitation: inviting it
again answers `409` with the id of the existing one. A new invitation revokes an
expired one of the same address. Invitations are deleted 90 days after they were
accepted, revoked or expired; the audit log keeps who joined. To remove an
address sooner, [erase it](#free-text-and-erasure).

**Delivery.** `delivery.status` is `queued`, `retrying`, `sent`, `failed` or
`skipped` (when its turn came, the invitation was no longer pending, or the
address had an account by then).
Temporary failures are repeated for about 26 hours, so that a daily quota
can reset. If the third attempt or a later one gets no answer (a timeout or a
broken connection), the sending ends, because the message may have arrived.
`error` says what to do. Fix the cause, then resend. `sent` means that the
provider accepted the message, not that it arrived.

**The link** is worth an account, so treat it like a password. It works once. Its
token follows a `#`, which browsers do not send to servers, so it is not in access
logs; the database has only its hash. A link that cannot be used gets the same
answer whatever the reason, also when the address got an account in the
meantime. During maintenance mode accepting answers `503` and the invitation
stays usable. Creating, resending and revoking are in the audit log as
`invitation.*`, accepting as `user.signup` with the `invitation_id`.

### Outgoing email

OxiDocket sends email through **SendGrid** or **Amazon SES**, over their HTTPS
APIs (outbound port 443; there is no SMTP). Email is optional and off until
an administrator sets it up through the API; there are no environment
variables for it. A change takes effect with the next message, on every pod.

| Request | Effect |
|---------|--------|
| `GET /admin/email` | The settings. Secrets are never returned; `secrets_set` names the ones that are stored. |
| `PATCH /admin/email` | Set up or change. Fields you leave out keep their value; `config` is replaced as a whole. |
| `POST /admin/email/test` | Send a test message to `{"to": "you@example.com"}`, also while email is turned off. |
| `DELETE /admin/email` | Remove the settings and the credentials. |

Common fields: `provider` (`sendgrid` or `ses`), `from_address`, and optionally
`from_name`, `reply_to` and `enabled` (default `true`; `false` pauses
email). In `secrets`, a string sets a value, `null` clears it, and a name you
leave out keeps it. Send the `ETag` back as `If-Match` to be told (`409`) if someone
else changed the settings in the meantime; load them again and repeat your edit.

The provider must have verified the from address or its domain. Set up the
SPF, DKIM and DMARC records it asks for, or messages end up in spam. Click and
open tracking are switched off for every message, so links are not rewritten.

For `oxi` and `$OXI` in the examples, see [The master admin API
key](#the-master-admin-api-key). Those that set up a provider read its secret
without showing it and send it on standard input, so that it gets neither into the
shell history nor into the process list. Run each `read` line on its own and paste
the secret.

#### SendGrid

1. Verify the sender: *Settings > Sender Authentication* (a domain, or a
   single sender for a trial).
2. Create a key that can only send: *Settings > API Keys > Create API Key*,
   choose the restricted (custom) access level and grant only **Mail Send**
   (scope `mail.send`). OxiDocket needs no other permission.
3. Store it:

```sh
read -rs SENDGRID_API_KEY
```

```sh
oxi -X PATCH -H 'Content-Type: application/json' -d @- "$OXI/admin/email" <<JSON
{
  "provider": "sendgrid",
  "from_address": "oxidocket@example.com",
  "from_name": "OxiDocket",
  "secrets": { "api_key": "$SENDGRID_API_KEY" }
}
JSON
unset SENDGRID_API_KEY
```

For **EU data residency** you need a SendGrid subuser created in the EU region,
with an EU dedicated IP address. Authenticate the sending domain **for that
subuser** with *Make domain EU-pinned* in the advanced settings, also if it is
already authenticated for global sending, and add the DNS records it shows. Then
add `"config": {"data_residency": "eu"}` and use an API key of that subuser (see
[SendGrid's guide](https://www.twilio.com/docs/sendgrid/data-residency) for
the plan it needs). A key works only in its own region, so changing
`data_residency` requires entering the key again.

#### Amazon SES

1. In the SES console, **in the region you will use**, verify the domain or
   address you send from.
2. New accounts are in the **sandbox**: they send only to verified addresses,
   200 messages a day. Request production access for the same region.
3. Create an IAM user for OxiDocket with this policy and no other, and create
   an access key for it:

```json
{
  "Version": "2012-10-17",
  "Statement": [{
    "Effect": "Allow",
    "Action": "ses:SendEmail",
    "Resource": [
      "arn:aws:ses:eu-west-1:111122223333:identity/example.com",
      "arn:aws:ses:eu-west-1:111122223333:configuration-set/oxidocket"
    ],
    "Condition": { "StringEquals": { "ses:FromAddress": "oxidocket@example.com" } }
  }]
}
```

   Leave out the `configuration-set` line if you do not use one. If you
   verified a single address and not its domain, the identity is that address:
   `identity/oxidocket@example.com`. In AWS GovCloud (US), ARNs start with
   `arn:aws-us-gov:` instead of `arn:aws:`. AWS
   [notes](https://docs.aws.amazon.com/ses/latest/dg/control-user-access.html)
   that the sandbox can get in the way of such policies: if a test is refused with
   `not_permitted` there, try again once you have production access.

4. Store the key:

```sh
read -rs SES_SECRET_KEY
```

```sh
oxi -X PATCH -H 'Content-Type: application/json' -d @- "$OXI/admin/email" <<JSON
{
  "provider": "ses",
  "from_address": "oxidocket@example.com",
  "config": { "region": "eu-west-1", "access_key_id": "AKIA...", "configuration_set": "oxidocket" },
  "secrets": { "secret_access_key": "$SES_SECRET_KEY" }
}
JSON
unset SES_SECRET_KEY
```

Replace `AKIA...` with your access key id, which is not secret.
`configuration_set` is optional. Temporary credentials (`ASIA...`) also need
the secret `session_token`, read in the same way; they expire, and OxiDocket does
not renew them.
Changing `access_key_id` requires entering its secrets again; a stored
`session_token` is dropped when the new key is a permanent one (`AKIA...`). Regions of the
AWS China and isolated partitions are not supported.

#### Testing the settings

```sh
oxi -X POST -H 'Content-Type: application/json' \
  -d '{"to": "you@example.com"}' "$OXI/admin/email/test"
```

`"ok": true` means that the provider accepted the message. Check that it arrives,
and not in spam. Before email is set up, the test answers `409`
(`email_not_configured`).

#### When a message is not sent

`POST /admin/email/test` answers 200 with `ok: false`, a `message` that says what
to do, a stable `code` and `retryable`. The codes you are most likely to see:

| `code` | Meaning |
|--------|---------|
| `bad_credentials`, `expired_credentials` | The provider refused the key, or the session token expired. |
| `ip_not_allowed` | SendGrid's IP Access Management does not list the server's outbound address. |
| `not_permitted` | The key is valid but may not send this: check Mail Send (SendGrid) or the IAM policy (SES). |
| `unverified_sender` | The provider has not verified the from address (SES: in this region). |
| `sandbox` | The SES account is in the sandbox and the recipient is not verified. |
| `throttled`, `quota_exceeded` | Sending too fast, or the account's quota is used up. |
| `unreachable` | No connection. Check egress on port 443, and the SES region. |
| `no_answer` | The provider did not answer in time, or the connection broke. The message may have been sent. |

The test sends once. [Invitations](#inviting-people), which are sent in the
background, repeat the temporary failures (`retryable: true`) with increasing
delays for about 26 hours. After `no_answer`, which can mean that the message was
accepted, they stop at the third attempt, so a person gets at most three copies.
Bounces show up only in the provider's console.

The addresses and credentials are encrypted ([Personal data at
rest](#personal-data-at-rest)). The audit log records which settings changed and the
outcome of tests, never an address or a secret, and the provider's own error
text is not logged, because it can quote addresses. Exports do not contain
the email settings.

## Troubleshooting

| Symptom | Check |
|---------|-------|
| Pods never become Ready | `kubectl logs deploy/oxidocket`. A `/readyz` 503 means the database is unreachable: check the `database-url` key, NetworkPolicy egress and `sslmode`. |
| Install stuck on the hook | `kubectl get jobs` / `kubectl logs job/<release>-oxidocket-migrate-<rev>`. The usual causes are a wrong database URL or missing privileges on the database. |
| `invalid configuration: …` at startup | The message names the variable; fix its value. |
| Logged out at random / cookies not sticking | `config.publicUrl` must match the URL users open, and must be `https://` behind TLS. |
| Live updates stall behind the Ingress | Raise the proxy read timeout (nginx: `proxy-read-timeout: "3600"`) and make sure response buffering is not enabled for `text/event-stream`. |
| Everyone gets "too many sign-on attempts" at once | All clients share one IP from the server's point of view. Set `OXIDOCKET_TRUSTED_PROXY_HOPS` to the number of proxies in front of the pods (chart: `config.trustedProxyHops`). |
| `too many connections` | See the connection budget in [Scaling](#scaling). |
| Metrics scrape gets 401 | The scraper must send `Authorization: Bearer <metrics-token>`. The ServiceMonitor wires this up automatically from the Secret. |
| One user gets "too many requests" even with the right password | Their account or address is locked out. See [Locked-out accounts](#locked-out-accounts). |

### Locked-out accounts

Failed sign-ons are counted in PostgreSQL, so the limits hold across all pods.
Every counted failure is written to the audit log as `auth.login_failed`, with
the client IP and a reason. A blocked attempt returns `429 Too Many Requests`.
A user can be blocked in two ways:

- **From one address.** After `OXIDOCKET_LOGIN_MAX_PER_USER` (10) failures
  from one client IP address, sign-ons to that account from that address are blocked for
  the window (15 minutes). IPv6 clients count per /64. Users elsewhere are not
  affected.
- **Everywhere (account lock).** After `OXIDOCKET_LOGIN_MAX_PER_ACCOUNT` (100)
  failures from all addresses together, every sign-on to the account is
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

Checking a password takes about 19 MiB of memory, so each pod checks at most 3 at a time for
people who sign on, sign up or accept an invitation, and 1 for those who are signed on. The
others wait. Whoever waits for 10 seconds gets `503` with `Retry-After`, and that does not count
as a failed attempt. The turns are fair: at most 2 passwords from a client IP address (IPv6: /64),
and 1 of them for the same account, are in the queue at a time, whether they are right or wrong, so
nobody can fill it alone. An attack from very many addresses can still make it long. If all clients
seem to have one address, because `OXIDOCKET_TRUSTED_PROXY_HOPS` is not set, they share those 2.

### Temporary passwords

A password an administrator hands out (generated by default, or chosen with
"choose a new password at next sign-on") must be replaced at the next
password sign-on: until then that session can only change the password.
The change step does not ask for the temporary password again, because the
person typed it seconds ago to sign on. That sign-on leaves a one-shot
marker on its session: a digest of the password hash it verified. A change
without the current password is accepted only when all of these are true:

- a forced change is pending;
- the session was created by that password sign-on, not by SSO;
- at most 5 minutes have passed;
- it is the first use of the marker;
- the marker still matches the current hash, so a reset in between makes it
  invalid.

A cookie without the marker (stolen, or created any other way) must give the
current password like any other change.

Accepted residual risk: someone who steals the session cookie within those
5 minutes can set the password before the person does, exactly as they could
by reading the temporary password over their shoulder. The change is audited
as `user.password_change` with `"current_password": "session"`; if that
happens, reset the password again and the account's sessions are revoked.

Sign-ons also re-check the password under a row lock when they create the
session. A sign-on with an old password that was already in flight when an
administrator reset it gets no session, and a password change only applies
if the password it verified is still the current one. An SSO session is not
forced to the change step. But it must give the current password to change
it, and it cannot create API tokens until the password is changed.
