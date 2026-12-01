<p align="center">
  <img src="ui/public/logo.svg" alt="OxiDocket" width="420">
</p>

<p align="center">
  <strong>Open-source, API-first project management, built in Rust.</strong><br>
  Issues, workflows, boards, sprints and search, with a fast keyboard-first UI.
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
- **Fast, joyful UI.** It is keyboard-first, with a command palette
  (`Ctrl/⌘-K`) and live updates. It is dark by default (light attracts
  bugs), with a light theme one click away.
- **You own your data.** Projects or the whole instance export to a
  documented archive and import back losslessly.
- **Easy to run.** It is one small, stateless container (UI, API and workers)
  plus PostgreSQL. It scales horizontally on Kubernetes, with a Helm chart,
  probes, Prometheus metrics and rolling upgrades with pre-upgrade migrations
  included.
- **Secure by default.** It runs as non-root with a read-only filesystem.
  Passwords are hashed with Argon2id, only token hashes are stored, a strict
  CSP applies, and privileged changes are audit-logged. Sign-in is designed
  for local accounts, LDAP, OIDC and SAML.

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

The chart pulls `ghcr.io/oxidocket/oxidocket`, which CI publishes from `main`
and release tags. To use your own build, see
[docs/deploy.md](docs/deploy.md#the-image).

For production, point the chart at your own PostgreSQL 17 through a Secret,
and enable the Ingress and autoscaling:

```sh
kubectl -n oxidocket create secret generic oxidocket-secrets \
  --from-literal=database-url='postgres://…' --from-literal=secret-key="$(openssl rand -hex 32)"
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
| API | `GET /api/v1/openapi.json` on any running instance |

## Development

```sh
export OXIDOCKET_DATABASE_URL=postgres://oxidocket:oxidocket@localhost/oxidocket
export OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD='change-me-please' OXIDOCKET_LOG_FORMAT=pretty
cargo run -- serve                 # API on :8080
npm --prefix ui ci && npm --prefix ui run dev   # UI with hot reload on :5173
ruby scripts/check.rb              # the quality gate: fmt, clippy, tests, UI build, dependency age gate
```

The project follows TDD and accepts only dependencies that are at least 7
days old. See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) before sending
changes.

## License

[AGPL-3.0-or-later](https://www.gnu.org/licenses/agpl-3.0.html)
