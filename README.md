<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/oxidocket-wordmark-on-dark.svg">
    <img src="docs/brand/oxidocket-wordmark-on-light.svg" alt="OxiDocket" width="420">
  </picture>
</p>

<p align="center">
  <strong>Open-source, API-first project management, built in Rust.</strong><br>
  Issues, workflows, boards, sprints and search, in active development.
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="docs/deploy.md">Deploy</a> ·
  <a href="docs/operations.md">Operate</a> ·
  <a href="docs/ARCHITECTURE.md">Architecture</a>
</p>

---

## Why OxiDocket

- **Everything is API.** Every feature is a documented `/api/v1` endpoint,
  described by the OpenAPI document at `/api/v1/openapi.json`. The web UI
  uses the same public API, with no private back doors.
- **Fast, joyful UI.** It is keyboard-first with live updates, dark by
  default (light attracts bugs), with a light theme one click away. The
  command palette (`Ctrl/⌘-K`) reaches every action, project and issue, and
  every API endpoint you may call; `?` lists every shortcut.
- **You own your data.** Export a project or the whole instance to a
  documented, versioned archive ([format](docs/export-format.md)) and import
  it back without loss, on the same instance or another one. Jira imports
  are supported too ([guide](docs/data-ownership.md)).
- **Easy to run.** It is one small, stateless container (UI, API and workers)
  plus PostgreSQL. It scales horizontally on Kubernetes, with a Helm chart,
  probes, Prometheus metrics and rolling upgrades with pre-upgrade migrations
  included.
- **Secure by default.** It runs as non-root with a read-only filesystem.
  Passwords are hashed with Argon2id, only token hashes are stored, a strict
  CSP applies, and privileged changes are audit-logged. Sign-in supports
  local accounts, LDAP, OIDC and SAML.

## Status

OxiDocket is under active development; nothing is released yet.

| Area | Status |
|------|--------|
| Platform: API framework, background jobs, deployment (image, Helm, Compose, metrics) | ready |
| Local accounts, sessions, API tokens, user management | ready |
| LDAP, OIDC and SAML sign-in (stateless flows, admin-only identity linking, lock-out guards) | ready |
| Projects, workflows, issues, comments, links, history, live updates | ready |
| Boards, sprints, backlog and reports (soft/hard WIP limits) | ready |
| Search: OQL with autocomplete, saved filters, quick search | ready |
| Administration: live settings, maintenance mode, audit log, jobs, health checks | ready |
| Web UI: issues, boards, search, admin console, settings, API explorer | ready |
| Import and export (projects, whole instance, Jira) | ready |

"Ready" means merged after independent validation; "in review" means built
and going through validation rounds.

## Quick start

### Try it locally (Podman or Docker)

```sh
git clone https://github.com/oxidocket/oxidocket && cd oxidocket
podman compose -f deploy/compose.yaml up -d --build     # or: docker compose -f deploy/compose.yaml up -d --build
```

Open **<http://localhost:8080>** and sign in as `admin` / `change-me-please`.
Change that password right away. Stop with
`podman compose -f deploy/compose.yaml down`.

### Kubernetes (Helm)

```sh
# Evaluation: bundles a throwaway PostgreSQL
helm install oxidocket deploy/helm/oxidocket -n oxidocket --create-namespace \
  --set postgresql.enabled=true --set secrets.bootstrapAdminPassword='change-me-please'
kubectl -n oxidocket port-forward svc/oxidocket 8080:80
```

> **The image is not published yet.** The chart defaults to
> `ghcr.io/oxidocket/oxidocket`, which CI will publish from `main` and from
> release tags. Until then, build and push your own image and pass
> `--set image.repository=… --set image.tag=…`; see
> [docs/deploy.md](docs/deploy.md#the-image).

For production, point the chart at your own PostgreSQL 17 through a Secret,
and enable the Ingress and autoscaling:

```sh
kubectl -n oxidocket create secret generic oxidocket-secrets \
  --from-literal=database-url='postgres://…' --from-literal=secret-key="$(openssl rand -base64 32)"
helm upgrade --install oxidocket deploy/helm/oxidocket -n oxidocket \
  --set secrets.existingSecret=oxidocket-secrets \
  --set config.publicUrl=https://oxidocket.example.com \
  --set ingress.enabled=true --set 'ingress.hosts[0].host=oxidocket.example.com' \
  --set 'ingress.hosts[0].paths[0].path=/' --set 'ingress.hosts[0].paths[0].pathType=Prefix' \
  --set autoscaling.enabled=true
```

No Helm? Use the plain manifests: `kubectl apply -k deploy/k8s`. See
[docs/deploy.md](docs/deploy.md).

## Documentation

| Guide | What's inside |
|-------|---------------|
| [Deploy](docs/deploy.md) | Compose, the container image, the Helm chart, plain manifests and production checklist |
| [Operate](docs/operations.md) | Every `OXIDOCKET_*` setting, metrics and alerts, scaling, backup and restore, upgrades, troubleshooting |
| [Architecture](docs/ARCHITECTURE.md) | Design principles, layout, conventions and how to contribute code |
| [MCP](docs/mcp.md) | Let an AI agent search and edit issues through `/mcp`: keys with grants, client configuration, the tools |
| API | `GET /api/v1/openapi.json` on any running instance |

## Development

**Prerequisites:** Rust (see `rust-version` in `Cargo.toml`), Node 24, Ruby
3.4, PostgreSQL 17, and the C libraries that SAML signature checking uses
(libxmlsec1 and libxml2, plus libclang for the generated bindings):

```sh
# Debian / Ubuntu
sudo apt-get install pkg-config libssl-dev libxml2-dev libxmlsec1-dev libclang-dev clang
# macOS (Homebrew)
brew install libxmlsec1      # pulls in Homebrew's libxml2
```

On macOS, `.cargo/config.toml` puts Homebrew's libxml2 ahead of the SDK's
older `/usr/lib/libxml2` on the link path. Keep that setting: linking the SDK
copy next to the one libxmlsec1 uses crashes at the first SAML signature
check. Release images install the runtime libraries themselves (see
[docs/deploy.md](docs/deploy.md#2-the-container-image)).

```sh
# Generate the secret key once and keep it; every later start reads the same file.
mkdir -p ~/.config/oxidocket
[ -f ~/.config/oxidocket/dev-secret-key ] ||
  (umask 077; openssl rand -base64 32 > ~/.config/oxidocket/dev-secret-key)

export OXIDOCKET_DATABASE_URL=postgres://oxidocket:oxidocket@localhost/oxidocket
export OXIDOCKET_SECRET_KEY="$(cat ~/.config/oxidocket/dev-secret-key)"   # required
export OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD='change-me-please' OXIDOCKET_LOG_FORMAT=pretty
cargo run -- serve                 # API on :8080
npm --prefix ui ci && npm --prefix ui run dev   # UI with hot reload on :5173
ruby scripts/seed_demo.rb          # optional: demo people, projects, boards and sprints
ruby scripts/check.rb              # the quality gate: fmt, clippy, tests, UI build, dependency age gate
```

**Keep the secret key.** Personal data in the database (email addresses,
names, sessions, audit entries, addresses in issue text) is encrypted with
`OXIDOCKET_SECRET_KEY`. On first start the server records which key the
database uses. After that it refuses to start with any other key. If the key
is lost, the data can't be decrypted. A fresh `openssl rand` on each start
therefore cuts you off from your dev database. Keep the key in a file as
above, or recreate the database (`dropdb oxidocket && createdb -O oxidocket
oxidocket`) if you want to start over.

If port 8080 is taken, set `OXIDOCKET_LISTEN=127.0.0.1:8088`. Then point the
UI dev server at it with `OXIDOCKET_API=http://localhost:8088`, and the seed
script with `--url http://127.0.0.1:8088`.

Without `OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD`, create the first account with
`printf '%s' "$PW" | cargo run -- create-admin admin`. The password is read
from standard input or `OXIDOCKET_ADMIN_PASSWORD`, never from the command line.

The project follows TDD and accepts only dependencies that are at least 7
days old. See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) before sending
changes.

## License

[AGPL-3.0-or-later](LICENSE)
