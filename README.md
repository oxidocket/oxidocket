<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/oxidocket-wordmark-on-dark.svg">
    <img src="docs/brand/oxidocket-wordmark-on-light.svg" alt="OxiDocket" width="420">
  </picture>
</p>

<p align="center">
  <strong>Open-source, API-first project management, built in Rust.</strong><br>
  Issues, workflows, boards, sprints, pages and search.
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
  uses only this public API.
- **Fast, joyful UI.** It is keyboard-first with live updates, dark by
  default, and a light theme is one click away. The
  command palette (`Ctrl/⌘-K`) reaches every action, project, issue and page,
  and every API endpoint you may call; `?` lists every shortcut.
- **Issues and documents together.** A project has issues, [pages](docs/pages.md)
  or both, and they link to each other. Everyone can have a
  [personal project](docs/personal-projects.md) for pages of their own.
- **You own your data.** Export a project or the whole instance to a
  documented, versioned archive ([format](docs/export-format.md)) and import
  it back without loss, on the same instance or another one. Jira imports
  are supported too ([guide](docs/data-ownership.md)).
- **Easy to run.** It is one small, stateless container (UI, API and workers)
  plus PostgreSQL. It scales by adding pods on Kubernetes. A Helm chart,
  health probes, Prometheus metrics and rolling upgrades are included.
- **Secure by default.** It runs as non-root with a read-only filesystem.
  Passwords are hashed with Argon2id, only token hashes are stored, a strict
  CSP applies, and privileged changes are audit-logged. Sign-on supports
  local accounts, LDAP, OIDC and SAML.

## Status

OxiDocket is under active development; nothing is released yet.

| Area | Status |
|------|--------|
| Platform: API framework, background jobs, deployment (image, Helm, Compose, metrics) | ready |
| Local accounts, sessions, API tokens, user management | ready |
| LDAP, OIDC and SAML sign-on (stateless flows, admin-only identity linking, lockout guards) | ready |
| Projects, workflows, issues, comments, links, history, live updates | ready |
| Boards, sprints, backlog and reports (soft/hard WIP limits) | ready |
| Search: OQL with autocomplete, saved filters, quick search | ready |
| Pages, files and personal projects, one editor for pages and issues | ready |
| Administration: live settings, maintenance mode, audit log, jobs, health checks | ready |
| Web UI: issues, boards, search, admin console, settings, API explorer | ready |
| Import and export (projects, whole instance, Jira) | ready |

"Ready" means merged after independent validation.

## Quick start

### Try it locally (Podman or Docker)

```sh
git clone https://github.com/oxidocket/oxidocket && cd oxidocket
# Generate the secret key once; Compose reads it from deploy/.env on every start.
[ -f deploy/.env ] ||
  (umask 077; echo "OXIDOCKET_SECRET_KEY=$(openssl rand -base64 32)" > deploy/.env)
podman compose -f deploy/compose.yaml up -d --build     # or: docker compose -f deploy/compose.yaml up -d --build
```

Open **<http://localhost:8080>** and sign on as `admin` / `change-me-please`.
Change that password right away. Keep `deploy/.env`: the key encrypts the
data, and a new key cannot read it. Stop with
`podman compose -f deploy/compose.yaml down`. More options are in
[docs/deploy.md](docs/deploy.md#1-local-evaluation-with-compose).

### Kubernetes (Helm)

```sh
# Evaluation: bundles a throwaway PostgreSQL
helm install oxidocket deploy/helm/oxidocket -n oxidocket --create-namespace \
  --set postgresql.enabled=true --set secrets.bootstrapAdminPassword='change-me-please'
kubectl -n oxidocket port-forward svc/oxidocket 8080:80
```

> **No release image is published yet.** Until then, build and push your own
> image and pass `--set image.repository=… --set image.tag=…`; see
> [The image](docs/deploy.md#the-image).

For production (your own PostgreSQL 17, a Secret, Ingress and autoscaling),
follow [Production](docs/deploy.md#production). Without Helm, use the plain
manifests: [Kubernetes without Helm](docs/deploy.md#4-kubernetes-without-helm).

## Documentation

| Guide | What's inside |
|-------|---------------|
| [Deploy](docs/deploy.md) | Compose, the container image, the Helm chart, plain manifests and production checklist |
| [Operate](docs/operations.md) | Every `OXIDOCKET_*` setting, metrics and alerts, scaling, backup and restore, upgrades, troubleshooting |
| [Pages](docs/pages.md) | Documents in a project: roles, links, versions, trash, limits, turning issues or pages off |
| [Personal projects](docs/personal-projects.md) | Who can read a private one, names, what administrators can do |
| [Access without signing on](docs/public-access.md) | Making the issues or pages of a project public, and what people see then |
| [Architecture](docs/ARCHITECTURE.md) | Design principles, layout, conventions and how to contribute code |
| [Export and import](docs/data-ownership.md) | Export projects or the whole instance, backups, moving to another instance, importing from Jira, sizing |
| [Archive format](docs/export-format.md) | The `.tar.zst` export archive, file by file, and the import rules |
| [OQL](docs/oql.md) | The query language for search, saved filters and boards: fields, functions, limits |
| [Single sign-on](docs/sso.md) | LDAP, OpenID Connect and SAML: configuration, the admin API and the security design |
| [MCP](docs/mcp.md) | Let an AI agent work with issues and pages through `/mcp`: API tokens with grants, client configuration, the tools |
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

**Keep the secret key.** The server refuses to start with a key other than
the one the database was first started with
([why](docs/operations.md#the-secret-key)). Keep the key in a file as above,
or recreate the database (`dropdb oxidocket && createdb -O oxidocket
oxidocket`) if you want to start over.

If port 8080 is taken, set `OXIDOCKET_LISTEN=127.0.0.1:8088`. Then point the
UI dev server at it with `OXIDOCKET_API=http://localhost:8088`, and the seed
script with `--url http://127.0.0.1:8088`.

Without `OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD`, create the first account with
`printf '%s' "$PW" | cargo run -- create-admin admin`; see
[The first administrator](docs/operations.md#the-first-administrator).

The project follows TDD and accepts only dependencies that are at least 7
days old. See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) before sending
changes.

## License

[MPL-2.0](LICENSE)

The web interface contains [PDF.js](https://github.com/mozilla/pdf.js)
(Apache-2.0), changed in three places (`ui/vite-pdfjs.js`), with its fonts,
character maps and image decoders. Their licenses are next to them in a build, in `assets/pdfjs-<version>/`.
Those of the other bundled packages and of the fonts are in `licenses.md` and `licenses-fonts.txt`.
