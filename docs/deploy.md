# Deploying OxiDocket

OxiDocket ships as **one stateless container image**: the HTTP API, the web
UI and the background workers all run in it. PostgreSQL 17 is its only
required dependency. You can run any number of identical pods behind a load
balancer.

| Goal                                 | Command or section                                    |
|--------------------------------------|-------------------------------------------------------|
| Try it on a laptop in one command    | [Compose](#1-local-evaluation-with-compose)           |
| Run it on Kubernetes (recommended)   | [Helm chart](#3-kubernetes-with-helm)                 |
| Run it on Kubernetes without Helm    | [Plain manifests / kustomize](#4-kubernetes-without-helm) |
| Build or customize the image         | [The container image](#2-the-container-image)         |

For running OxiDocket after installation (configuration, metrics, scaling,
backups and upgrades), see [operations.md](operations.md).

---

## 1. Local evaluation with Compose

Requires Podman (with `podman compose`) or Docker. From the repository root:

```sh
# Generate the secret key once; Compose reads it from deploy/.env on every start.
[ -f deploy/.env ] ||
  (umask 077; echo "OXIDOCKET_SECRET_KEY=$(openssl rand -base64 32)" > deploy/.env)
podman compose -f deploy/compose.yaml up -d --build     # or: docker compose -f deploy/compose.yaml up -d --build
```

Keep `deploy/.env` (Git ignores it). With a different key, OxiDocket cannot
read the data in the volume; see [The secret key](operations.md#the-secret-key).

Open <http://localhost:8080> and sign on as **admin** with the password
**change-me-please**. Change it right away.

| Goal                        | Command or section                                                      |
|-----------------------------|-------------------------------------------------------------------------|
| Use another port            | `OXIDOCKET_PORT=9000 podman compose -f deploy/compose.yaml up -d`       |
| Set the first admin password| `OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD='…' podman compose … up -d` (first start only) |
| Create another administrator| `printf '%s' "$PW" \| podman compose -f deploy/compose.yaml exec -T oxidocket oxidocket create-admin <name>` |
| Add Redis                   | `OXIDOCKET_REDIS_URL=redis://redis:6379 podman compose -f deploy/compose.yaml --profile redis up -d` |
| Show office documents       | Read [Office previews](operations.md#office-previews), then `OXIDOCKET_CONVERTER_URL=http://converter:3000 podman compose -f deploy/compose.yaml --profile converter up -d` |
| See logs                    | `podman compose -f deploy/compose.yaml logs -f oxidocket`               |
| Stop / delete everything    | `podman compose -f deploy/compose.yaml down` (add `-v` to delete the data) |
| Run a published image       | `OXIDOCKET_IMAGE=ghcr.io/oxidocket/oxidocket:0.1.0 podman compose -f deploy/compose.yaml up -d` |

Ports are bound to `127.0.0.1` only. Prometheus metrics are at
<http://localhost:9090/metrics>. The container runs with the same hardening as
in Kubernetes: read-only root filesystem, no capabilities and a non-root user.

> If `podman compose` fails with `docker-credential-desktop: executable file
> not found`, your `~/.docker/config.json` names a credential helper that is
> not installed. Remove its `credsStore` line, or run with
> `DOCKER_CONFIG=$(mktemp -d)`.

## 2. The container image

`deploy/Containerfile` is a three-stage build:

1. **ui**: Node builds `ui/dist`. This happens once on the build host's
   architecture because the bundle is platform independent.
2. **build**: Rust builds the release binary. A separate layer compiles only
   the dependencies, so it is rebuilt only when `Cargo.toml` or `Cargo.lock`
   change. `BUILD_PACKAGES` adds what SAML needs to compile: `pkg-config`,
   `libssl-dev`, `libxml2-dev`, `libxmlsec1-dev`, and `libclang-dev`/`clang`
   for the generated bindings.
3. **runtime**: a digest-pinned `debian:trixie-slim` image containing the
   binary, the UI (`OXIDOCKET_UI_DIR=/usr/share/oxidocket/ui`) and
   `RUNTIME_PACKAGES`: `ca-certificates` plus the libraries SAML signature
   checking links at run time (`libxmlsec1t64`, `libxmlsec1t64-openssl`,
   `libxml2`, `libssl3t64`). That is about 127 MB (about 115 MB before
   SAML).

```sh
podman build --format docker -f deploy/Containerfile -t oxidocket:dev .
docker build -f deploy/Containerfile -t oxidocket:dev .
```

`--format docker` keeps the `HEALTHCHECK`. The OCI image format has no field
for it, so Podman would drop it. Kubernetes ignores `HEALTHCHECK` either way
and uses the chart's probes.

**Image properties**

- It runs as the numeric UID:GID `10001:10001` with no root. It also works
  with an arbitrary UID, as on OpenShift.
- It writes nothing to disk, so it runs with `--read-only` and
  `--cap-drop=ALL`. A `/tmp` tmpfs or emptyDir is still mounted in case a
  library needs scratch space.
- Ports: `8080` serves the app (UI, API, `/healthz` and `/readyz`); `9090`
  serves Prometheus `/metrics`.
- `HEALTHCHECK` runs `oxidocket healthcheck`, a built-in HTTP probe, so the
  image needs no curl.
- The `ENTRYPOINT` is `oxidocket`. Subcommands: `serve` (the default),
  `migrate`, `openapi` and `healthcheck`.
- It carries the OCI labels `org.opencontainers.image.*`. Set `VERSION`,
  `REVISION` and `CREATED` as build arguments.

**Adding runtime libraries** is a one-line change, the `RUNTIME_PACKAGES`
build argument (this is how the SAML libraries are added):

```dockerfile
ARG RUNTIME_PACKAGES="ca-certificates libssl3t64 libxml2 libxmlsec1t64 libxmlsec1t64-openssl"
```

The binary links these dynamically, so an image without them does not
start. A fully static (musl, distroless-static) image is not possible while
SAML uses libxmlsec1; see [sso.md](sso.md#saml-library-choice-samael--libxmlsec1).

Pass compile-time `-dev` packages through `BUILD_PACKAGES` in the same way.
You can also set both without editing the file:
`--build-arg RUNTIME_PACKAGES="…"`.

**Base image updates**: every base image is pinned by multi-arch index
digest. `ruby deploy/scripts/pin_images.rb` re-resolves the digests in the
Containerfile, `compose.yaml`, the chart values, the CI workflow and
`scripts/test_db.rb`. Add `--check` to
report outdated digests without changing files. Review the result and let CI rebuild it. Use this script to
update the Containerfile. Its `FROM` lines read the image from `ARG`s, and
Dependabot cannot update those. Dependabot covers only `compose.yaml` and the GitHub
Actions. Do not adopt a digest younger than 7 days: the dependency age gate
refuses it. The age comes from the SBOM that the build attaches. Gotenberg
attaches none, so for that image the gate takes the date in its configuration,
which is only the publisher's word.

**Building from source (developers)**: outside the container you need the
same libraries; see [Development](../README.md#development). CI installs the
Debian packages before `scripts/check.rb`.

## 3. Kubernetes with Helm

The chart lives at `deploy/helm/oxidocket`. It needs Kubernetes 1.27 or
newer. With 1.30 or newer, the `preStop` hook uses the native sleep action.

### The image

The chart defaults to `ghcr.io/oxidocket/oxidocket:<appVersion>`, which CI
publishes from `main` and from `v*` tags (linux/amd64). Until a release is
published, or for other architectures, build and push the image to a registry
your cluster can pull from:

```sh
podman build --format docker -f deploy/Containerfile -t registry.example.com/oxidocket:0.1.0 .
podman push registry.example.com/oxidocket:0.1.0
# then add: --set image.repository=registry.example.com/oxidocket --set image.tag=0.1.0
```

### Quick evaluation (everything bundled)

```sh
helm install oxidocket deploy/helm/oxidocket -n oxidocket --create-namespace \
  --set postgresql.enabled=true \
  --set secrets.bootstrapAdminPassword='change-me-please'
kubectl -n oxidocket port-forward svc/oxidocket 8080:80
```

> **The bundled PostgreSQL is for evaluation only.** It is a single pod with
> no backups, no replication and no tuning. The same goes for
> `redis.enabled`.
>
> `helm uninstall` keeps both the database volume and the chart Secret that
> holds its generated password, so a reinstall reuses the old data. To
> start fresh, also run
> `kubectl -n oxidocket delete pvc,secret -l app.kubernetes.io/instance=oxidocket`.

### Production

1. **Provide PostgreSQL 17**: a managed service (RDS, Cloud SQL, Azure) or an
   operator (CloudNativePG, Crunchy). The database role needs to own its
   database. It does not need `CREATEDB`.
2. **Create the Secret** yourself, or sync it from Vault or a cloud secret
   manager with External Secrets:

   ```sh
   kubectl -n oxidocket create secret generic oxidocket-secrets \
     --from-literal=database-url='postgres://oxidocket:…@db.internal:5432/oxidocket?sslmode=require' \
     --from-literal=secret-key="$(openssl rand -base64 32)" \
     --from-literal=bootstrap-admin-password='…'          # optional, first start only
   ```

   | Key                        | Required | Becomes                              |
   |----------------------------|----------|--------------------------------------|
   | `database-url`             | yes      | `OXIDOCKET_DATABASE_URL`             |
   | `secret-key`               | **yes**  | `OXIDOCKET_SECRET_KEY`               |
   | `bootstrap-admin-password` | no       | `OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD` |
   | `admin-api-key-hash`       | no       | `OXIDOCKET_ADMIN_API_KEY_HASH`       |
   | `redis-url`                | no       | `OXIDOCKET_REDIS_URL`                |
   | `metrics-token`            | no       | `OXIDOCKET_METRICS_TOKEN`            |

   Rename the keys with `secrets.keys.*` if your secret store uses other names.

   Without `bootstrap-admin-password`, nobody can sign on until you create the
   first administrator with `oxidocket create-admin` once the pods are
   running; see [The first administrator](operations.md#the-first-administrator). To
   do it all through the API instead, add `admin-api-key-hash` and follow [Setting up
   a new instance with only the
   API](operations.md#setting-up-a-new-instance-with-only-the-api).
3. **Write a values file**:

   ```yaml
   # oxidocket-values.yaml
   image:
     tag: "0.1.0"            # or digest: sha256:… for immutable deploys
   config:
     publicUrl: https://oxidocket.example.com
     # Proxies that append X-Forwarded-For. Defaults to 1 with the chart's
     # Ingress; use 2 if a cloud load balancer sits in front of the controller.
     # trustedProxyHops: 2
   secrets:
     existingSecret: oxidocket-secrets
   ingress:
     enabled: true
     className: nginx
     annotations:
       cert-manager.io/cluster-issuer: letsencrypt
       nginx.ingress.kubernetes.io/proxy-read-timeout: "3600"   # live updates (SSE)
     hosts:
       - host: oxidocket.example.com
         paths: [{path: /, pathType: Prefix}]
     tls:
       - secretName: oxidocket-tls
         hosts: [oxidocket.example.com]
   autoscaling:
     enabled: true
     minReplicas: 3
     maxReplicas: 6          # x (dbMaxConnections + 1 + 3 x portability jobs) must fit max_connections; see operations.md
   metrics:
     serviceMonitor:
       enabled: true          # needs prometheus-operator
   ```

4. **Install**:

   ```sh
   helm upgrade --install oxidocket deploy/helm/oxidocket -n oxidocket -f oxidocket-values.yaml --wait
   ```

   Upgrade the same way, with your values file. Do not use `--reuse-values`: it
   leaves out the defaults of new settings (such as `converter`), and the chart
   then fails. `--reset-then-reuse-values` works.

`deploy/helm/oxidocket/ci/*.yaml` contains complete example values files for
production, evaluation and an external database with a chart-managed Secret.

### What the chart creates

| Resource | Notes |
|----------|-------|
| Deployment | N replicas, or an HPA. Probes: startup and liveness on `/healthz`, readiness on `/readyz`, which checks the database. Rolling updates use `maxUnavailable: 0`. The `preStop` sleep plus `terminationGracePeriodSeconds` drains pods gracefully. Pods spread across zones and nodes. The pod runs as a non-root UID with a read-only root filesystem, all capabilities dropped, the `RuntimeDefault` seccomp profile and no service account token. |
| Migration Job | A `pre-install`/`pre-upgrade` hook that runs `oxidocket migrate`. App pods then start with `OXIDOCKET_SKIP_MIGRATIONS=1`. A failed Job is kept for `kubectl logs`; a successful one is deleted. |
| Secret | Only created without `existingSecret`. It is always a pre-install/pre-upgrade hook (see below). If you leave `secret-key` empty, the chart generates one and keeps it across upgrades. With `existingSecret`, the Secret must contain the key: the chart fails if it can read the Secret and the key is missing. Back the key up with the database ([The secret key](operations.md#the-secret-key)). |
| Service | Two Services: `http` (port 80) for the app, and a separate `-metrics` Service on 9090 that the Ingress never exposes. |
| Ingress | Optional. |
| HorizontalPodAutoscaler | Optional. Scales on CPU, and optionally on memory. |
| PodDisruptionBudget | Uses `maxUnavailable: 1`, so it never blocks node drains. |
| NetworkPolicy | Ingress is limited to the app and metrics ports; set `networkPolicy.ingress.from` to allow only your ingress controller. Egress is open by default; restrict it with `networkPolicy.egress.restrict=true`. That allows DNS, the bundled services and the ports for PostgreSQL, Redis, HTTPS, LDAP and LDAPS. |
| ServiceAccount | Has no API access and no mounted token. |
| ServiceMonitor | Optional, for prometheus-operator. |
| PostgreSQL / Redis | Optional and evaluation-only. Each is a single pod and is locked down by a NetworkPolicy. |
| Converter | Optional (`converter.enabled`), for [office previews](operations.md#office-previews). Only the server can reach it, and it can reach nothing. Needs `networkPolicy.enabled` and a network plugin that enforces policies. With `converter.url` instead, the chart runs none. |

**Migrations mode.** `migrations.mode=job` is the default. Use
`migrations.mode=app` to make every pod migrate on start instead. Concurrent
pods are serialized by a PostgreSQL advisory lock. The chart forces `app`
mode when the bundled PostgreSQL is enabled, because hooks run before the
chart's own database exists.

**The chart Secret is always a Helm hook.** Without `existingSecret`, the
chart-managed Secret must exist before the migration hook runs. It is a
`pre-install`/`pre-upgrade` hook in every mode. So changing
`migrations.mode`, `postgresql.enabled` or `existingSecret` never changes who
owns it. A change of owner would delete the Secret or cause a conflict on
upgrade. It also carries `helm.sh/resource-policy: keep`,
so an upgrade from a chart version that listed it as an ordinary release
resource (0.1.0 in app mode) does not delete it. `helm uninstall` therefore
leaves it behind, together with the generated `secret-key`, and a reinstall
reuses it. To remove it, delete it by hand:
`kubectl delete secret <release>-oxidocket`.

Hook resources are not part of the release manifest. The Secret therefore does
not appear in `helm get manifest` or `helm diff`, and `helm rollback` does not
restore an earlier version of it. The pre-upgrade hook rewrites it from the
current values on every upgrade, keeping generated values. Inspect it with
`kubectl get secret <release>-oxidocket -o yaml`, and use `existingSecret` if
you need the Secret under your own version control.

**GitOps and `helm template`.** Generated values (`secret-key`, the bundled
database password) are kept across upgrades with Helm `lookup`, which only
works with `helm install/upgrade` against a live cluster. Argo CD, Flux
post-renderers and `helm template` render without it and would regenerate
them on every sync. Use `secrets.existingSecret` (or set the values
explicitly) with those tools.

**Values are validated** by `values.schema.json`. A typo such as `replicas:`
instead of `replicaCount:`, an invalid enum, or `runAsNonRoot: false` fails
before anything reaches the cluster.

## 4. Kubernetes without Helm

`deploy/k8s/oxidocket.yaml` holds plain manifests rendered from the chart.
They use migrations in `app` mode, an existing Secret named `oxidocket`, no
Ingress and no HPA. Customize them with kustomize:

```sh
kubectl create namespace oxidocket
kubectl -n oxidocket create secret generic oxidocket \
  --from-literal=database-url='postgres://…' \
  --from-literal=secret-key="$(openssl rand -base64 32)"
# edit deploy/k8s/kustomization.yaml: image tag, OXIDOCKET_PUBLIC_URL, OXIDOCKET_TRUSTED_PROXY_HOPS, namespace
kubectl apply -k deploy/k8s -n oxidocket
```

Do not edit `oxidocket.yaml` by hand. Regenerate it with
`ruby deploy/scripts/chart.rb render`; CI fails when it is stale.

## 5. Validating changes to the deployment files

```sh
ruby deploy/scripts/chart.rb validate   # helm lint --strict + kubeconform for every ci/*.yaml scenario,
                                        # and proves the schema rejects bad values
ruby deploy/scripts/chart.rb check      # deploy/k8s is up to date
ruby deploy/scripts/pin_images.rb --check
```

`validate` downloads the Kubernetes schemas once and keeps them in
`target/kube-schemas`. Delete that folder to download them again.

CI (`.github/workflows/ci.yml`) runs the quality gate, divided over three jobs. It
also runs the dependency age gate, builds the image with Podman, smoke-tests
it with a read-only filesystem, no capabilities and a random UID, and
validates the chart. Images are pushed to GHCR from `main` and from `v*`
tags.
