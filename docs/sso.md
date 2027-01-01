# Single sign-on (LDAP, OpenID Connect, SAML 2.0)

OxiDocket signs users in with local accounts or with any number of
identity providers (IdPs). Administrators configure them at runtime through
the API, so changing them never needs a redeploy. Every flow ends the same
way: the external identity is mapped to an OxiDocket user (just-in-time
provisioning), then a normal session is created (`auth::session::create`).

| Kind | Flow | Library |
|------|------|---------|
| LDAP | service bind, search, then bind as the user; LDAPS or StartTLS | `ldap3` (rustls) |
| OIDC | authorization code + PKCE (S256), `state`, `nonce`, discovery, ID-token validation through JWKS | `openidconnect` 4 |
| SAML 2.0 | SP-initiated; HTTP-Redirect to the IdP, HTTP-POST back to the ACS | `samael` + libxmlsec1 |

## Server configuration

| Variable | Purpose |
|----------|---------|
| `OXIDOCKET_SECRET_KEY` | **Required (the server does not start without it).** 32 random bytes, base64: `openssl rand -base64 32`. Seals the LDAP bind password, OIDC client secret and SAML SP private key (XChaCha20-Poly1305, RustCrypto). See [The secret key](operations.md#the-secret-key). |
| `OXIDOCKET_PUBLIC_URL` | External base URL. It sets the OIDC redirect URI, the SAML ACS URL and entity ID, and the cookie `Secure` flag (https). |
| `OXIDOCKET_FORCE_LOCAL_LOGIN=1` | Emergency override. It re-enables username/password sign-on even after an administrator disabled it, for example when the IdP is down. |

Secrets are write-only. The API accepts them, stores only ciphertext bound
to the provider row, and returns only `secrets_set: ["bind_password"]`. They
never appear in responses, logs or the audit log.

* **Re-entry when the destination changes.** If a `PATCH` changes the server
  a stored secret is sent to, or the identity it is sent as, the same request
  must include that secret again. Otherwise the API returns 422. This covers the LDAP `url`, `starttls`,
  `ca_certificate` and `bind_dn`, the OIDC `issuer_url` and `client_id`
  (the token endpoint comes from the issuer's discovery document), and the
  SAML `idp_entity_id` and `idp_sso_url`. Without this, an administrator
  could point a provider at their own server and read the bind password or
  client secret through `/test` or a sign-on.
* **Lost or rotated key.** If `OXIDOCKET_SECRET_KEY` changes, stored secrets
  can no longer be decrypted. Sign-ons through that provider fail and `/test`
  reports it. Repair the provider with a `PATCH` that re-enters (or sets to
  `null`) every secret listed in `secrets_set`; do not delete it, because
  deleting a provider leaves all its users' links without a provider.

## Admin API

All endpoints are under `/api/v1` and require an administrator. A token
needs the `admin` scope; a browser session needs the CSRF header.

| Method and path | |
|---|---|
| `GET /admin/auth-providers` | list |
| `POST /admin/auth-providers` | create `{id?, kind, name, enabled?, position?, config, secrets?}` (see below) |
| `GET /admin/auth-providers/urls?kind=&id=&sp_entity_id=` | the redirect URI / ACS URL / SP metadata URL a provider created with `id` will have (nothing is stored) |
| `GET/PATCH/DELETE /admin/auth-providers/{id}` | `config` replaces the whole configuration. In `secrets`, a string sets a value, `null` clears it, and names you leave out keep their current value. |
| `POST /admin/auth-providers/{id}/test` | connectivity check → `{ok, message, detail?}`: on failure `message` is a short plain cause ("Couldn't reach … (connection refused).") and `detail` the technical error chain |
| `GET /admin/auth-providers/{id}/impact` | dry run for disabling/deleting: `{affected_users, affected_admins, locks_out_all_admins, linked_users}` (see below) |
| `GET/PATCH /admin/auth-settings` | `{local_login_enabled}` (+ read-only `local_login_forced`) |
| `GET /admin/auth-settings/impact?local_login_enabled=false` | dry run: `{affected_users, affected_admins, locks_out_all_admins}` |
| `GET /admin/users/{id}/identities` | the external identity linked to a user (`[{provider_id, provider_name, kind, subject}]`) |
| `POST /admin/users/{id}/identities` | link `{provider_id, subject}` to a local account (see below) |
| `DELETE /admin/users/{id}/identities/{provider_id}` | unlink → `{sign_in_method, message}`: `none` means the account has neither a password nor an identity (reset it with `POST /users/{id}/reset-password`). Refused (409) when it would leave no administrator who can sign on. |

Creating a provider:

* `id` (any UUID) lets you register the URLs at the IdP before saving.
* 409 if the `id` is taken, or if users are still linked to a deleted
  provider with that id (unlink them first). The nil and max UUIDs are
  refused.
* `enabled` defaults to **false**. A new provider is off (not on the sign-on
  page) until you turn it on. The admin UI offers that after a passing test.
* Config errors are per field (`config.issuer_url: is required`).

The impact dry run: `linked_users` is everyone linked to the provider. Their
identities stop matching if its issuer, entity ID or directory changes. A
`PATCH` that disables the provider returns `affected_users` too.

Linking an identity to a local account:

* 409 if the user or the identity is already linked.
* It **removes the local password and revokes all of the user's sessions and
  API tokens**. From then on, the user can sign on only through the IdP.
* It is refused for your own account (422: ask another administrator), and
  when it would leave no administrator who can sign on (409).

Each provider response includes `callback_url`, which you register at the
IdP (the OIDC redirect URI or the SAML ACS). SAML providers also include
`sp_entity_id` and `sp_metadata_url`.

Lockout protection: you cannot disable local sign-on unless an IdP is
enabled. You cannot disable or delete the last enabled IdP while local sign-on
is off. Both attempts return 409.

Administrators are protected too. An account *can sign on* when local sign-on
is enabled and it has a password, or when it is linked to an enabled
provider through a **proven** identity: one that has completed a sign-on
(`users.sso_proven_at`, set on every SSO sign-on and cleared when an
administrator links or unlinks an identity, so a mistyped subject never
counts as proven). `OXIDOCKET_FORCE_LOCAL_LOGIN` is an emergency override.
These checks ignore it. Turning local sign-on off, linking an identity (which
clears the password), unlinking one, and disabling or deleting a provider
are refused with 409 when afterwards no active administrator could sign on.
The `.../impact` endpoints show the same counts beforehand; their
`affected_users` also counts identities that are linked but not yet proven.

Administrators see how each user can sign on, in `GET /users/{id}` and in
`GET /users`: `sign_in_method` (`sso`, `password` or `none`, the same
vocabulary as unlink) and `sign_in_methods`
(`[{method: "password"}, {method: "saml", provider_id, provider_name, proven}]`).
Other callers never see these fields.

Public endpoints used by the sign-on screen:

* `GET /auth/providers` returns `[{id, kind, name, login_url}]`. `local` comes first while local sign-on is enabled.
* `POST /auth/ldap/{id}/login` takes `{username, password}` and behaves like `/auth/login`: it needs `X-Requested-With: oxidocket` and returns the same response and the same generic 401.
* `/auth/login` refuses with 403 while local sign-on is disabled (unless `OXIDOCKET_FORCE_LOCAL_LOGIN=1`).
* `GET /auth/oidc/{id}/login?return_to=/path` and `GET /auth/saml/{id}/login?return_to=/path` start a browser sign-on. Navigate to these URLs with a link; do not submit a form.
* `GET /auth/saml/{id}/metadata` returns the SP metadata XML for the IdP administrator.

A failed browser flow ends at `/login?sso_error=<code>`. The codes are
`idp_unavailable`, `idp_denied`, `idp_error`, `idp_misconfigured`,
`saml_rejected`, `saml_replayed`, `login_expired`, `login_wrong_browser`,
`email_conflict`, `not_provisioned` and `account_inactive`. The details are
written to the server log only.

## Attribute mapping and provisioning

Every provider has a `config.mapping`:

```json
{
  "username": "uid",          // attribute / claim names; kind defaults below
  "email": "mail",
  "display_name": "cn",
  "groups": "memberOf",        // optional
  "admin_groups": ["oxi-admins"],
  "auto_create": true           // default true, also when `mapping` is omitted
}
```

| Kind | username | email | display_name | groups |
|------|----------|-------|--------------|--------|
| LDAP | `uid` | `mail` | `cn` | from `group_base_dn` search and/or the `groups` attribute |
| OIDC | `preferred_username` | `email` | `name` | claim name; dotted paths work, for example `realm_access.roles` |
| SAML | `NameID` | `email` | `displayName` | attribute name (or friendly name) |

* **Linking.** Users are linked by `(auth_source, external_id)` with
  `external_id = "<provider id>:<subject>"`. Because the id is scoped to the
  provider, two IdPs can never merge different people. The subject is:
  * LDAP: the `entryUUID` attribute. Change it with `id_attribute`. Active
    Directory's binary `objectGUID` is shown in GUID form. If the entry lacks
    the attribute, the sign-on fails. OxiDocket never falls back to the DN,
    because the DN changes on renames.
  * OIDC: `sub`.
  * SAML: the `NameID`. Ask for `persistent` NameIDs if your IdP's usernames
    can change.
* **Email clashes.** A first sign-on whose email address already belongs to
  another account is refused with `email_conflict`. OxiDocket never links a
  sign-on to an existing account by email address. Local addresses are not
  verified (any user can set their own with `PATCH /me`), so with automatic
  linking, someone could set a colleague's address on their own account
  first and then receive that colleague's SSO sign-on. An administrator links the identity explicitly with
  `POST /admin/users/{id}/identities`. That removes the account's local
  password and revokes its sessions and API tokens, so nothing that the
  earlier user of the account created stays valid after the link.
* **New accounts.** Usernames are sanitized. On a clash a suffix is added
  (`alice-2`). Set `auto_create: false` to allow only accounts that are
  already linked.
* **Admin rights.** When `admin_groups` is non-empty, the IdP decides admin
  rights at every sign-on: members become administrators and everyone else
  loses the right. An administrator granted manually also loses it at their
  next sign-on. Leave the list empty to manage admin rights in OxiDocket only.
* Display name and email are synchronized on each sign-on. A new email is
  only applied when no other account uses it.
* Deactivated users cannot sign on (`account_inactive`).

## Provider setup

### LDAP / Active Directory

```json
{
  "kind": "ldap", "name": "Corporate directory",
  "config": {
    "url": "ldaps://ldap.example.org:636",        // or ldap://…:389 + "starttls": true
    "ca_certificate": "-----BEGIN CERTIFICATE-----…", // optional; default: system roots
    "bind_dn": "cn=oxidocket,ou=services,dc=example,dc=org",
    "user_base_dn": "ou=people,dc=example,dc=org",
    "user_filter": "(&(objectClass=person)(uid={username}))",
    "group_base_dn": "ou=groups,dc=example,dc=org",
    "group_filter": "(|(member={dn})(uniqueMember={dn})(memberUid={username}))",
    "mapping": { "admin_groups": ["oxi-admins"] }
  },
  "secrets": { "bind_password": "…" }
}
```

For Active Directory, use `"user_filter": "(&(objectClass=user)(sAMAccountName={username}))"`,
`"id_attribute": "objectGUID"`, and `mapping.username = "sAMAccountName"`.

* **Placeholders.** `{username}` and `{dn}` are escaped per RFC 4515 before
  substitution.
* **TLS.** TLS always verifies the server certificate. There is deliberately
  no "skip verification" option. Plain `ldap://` without StartTLS works but
  sends passwords as plaintext. Use it only on a trusted network.
* **Empty passwords** are rejected before any bind (an empty simple bind is
  an anonymous bind on most servers).
* **Failed sign-ons** are audited (`auth.login_failed`, with the client IP
  address). They use the same limiter (`api::auth::limiter`) and the same
  limits as local sign-on (`OXIDOCKET_LOGIN_MAX_*`, see
  [operations.md](operations.md#locked-out-accounts)), so
  `POST /users/{id}/unlock` also clears LDAP lockouts. The 401 body is the
  same generic one as `/auth/login`.

### OpenID Connect (Keycloak, Entra ID, Google, Okta, …)

1. At the IdP, create a confidential client with the authorization code flow.
   Register the redirect URI shown as `callback_url`:
   `https://oxidocket.example.com/api/v1/auth/oidc/<provider id>/callback`.
   Pick the provider id up front (send it as `id` when creating; the admin
   UI does this and shows the URI before saving), or create the provider
   first: it starts off, so register the URI, test it, then turn it on.
2. Create the provider:

```json
{
  "kind": "oidc", "name": "Keycloak",
  "config": {
    "issuer_url": "https://sso.example.com/realms/acme",
    "client_id": "oxidocket",
    "scopes": ["openid", "email", "profile"],
    "id_token_signing_algs": ["RS256", "ES256"],   // optional, see below
    "mapping": { "groups": "groups", "admin_groups": ["oxi-admins"] }
  },
  "secrets": { "client_secret": "…" }
}
```

The issuer must serve `/.well-known/openid-configuration`. The issuer in that
document must match `issuer_url` exactly. ID tokens are checked for
signature (JWKS), issuer, audience, expiry and nonce. Only asymmetric
signature algorithms are accepted by default (RS*, PS*, ES*, EdDSA);
`id_token_signing_algs` narrows the list or, as an explicit opt-in, adds an
HMAC algorithm such as `HS256`. `none` is never accepted. Groups must be in the
ID token. In Keycloak, add a *Group Membership* mapper with
"Add to ID token" on and "Full group path" off.

### SAML 2.0 (Keycloak, ADFS, Entra ID, Okta, Shibboleth, …)

```json
{
  "kind": "saml", "name": "Corporate SSO",
  "config": {
    "idp_entity_id": "https://sso.example.com/realms/acme",
    "idp_sso_url": "https://sso.example.com/realms/acme/protocol/saml",
    "idp_certificate": "-----BEGIN CERTIFICATE-----…",
    "sp_entity_id": "oxidocket",
    "mapping": { "email": "email", "display_name": "displayName",
                 "groups": "groups", "admin_groups": ["oxi-admins"] }
  }
}
```

* `idp_certificate` is the IdP's signing certificate. You can paste several
  certificates to cover a key rollover. It is pinned: certificates inside
  the message are ignored.
* If you leave out `sp_entity_id`, it defaults to the metadata URL. Give
  the IdP the `sp_metadata_url`, or the ACS URL (`callback_url`) and the
  entity ID.
* The IdP must sign the Response and/or the Assertion with RSA or ECDSA and
  SHA-256 or stronger. SHA-1 is refused. Unsigned responses are refused.
* Optional: `"sign_requests": true` with `sp_certificate` (PEM) and the
  secret `sp_private_key` (PEM) signs AuthnRequests.
* Checks: signature, Issuer, `Destination`/`Recipient` = our ACS,
  `InResponseTo` = the request we sent, Audience = our entity ID (required),
  `NotBefore`/`NotOnOrAfter` (2 minutes of skew allowed), and an assertion ID
  that has not been seen before (replay protection).
* Documents with a `DOCTYPE` are refused before parsing (SAML forbids DTDs),
  and so is any document whose root is not the single `Response` or that
  contains more than one `Assertion`. Every signature wrapping variant needs
  such a duplicate, so it is refused before signature checking even starts.
* IdP-initiated SSO is not supported (no `RelayState` → refused).
  Encrypted assertions are not supported yet.

Keycloak client settings: set Client ID = `sp_entity_id` and Valid redirect
URIs = `https://oxidocket.example.com/api/v1/auth/saml/*`. Turn on "Sign
documents" and/or "Sign assertions" with RSA_SHA256, and turn off "Client
signature required" unless you use `sign_requests`. Choose a Name ID format
(`username` or `persistent`). Add user property mappers for `email`, etc.,
and a Group list mapper `groups` with full path off.

## Browser security design

* **No server-side state until the IdP has answered.** Starting a sign-on is
  anonymous, so it writes nothing to the database: the flow state (OIDC
  `state`, `nonce` and PKCE verifier, the SAML RelayState, `return_to`,
  a 10-minute expiry) is sealed with `OXIDOCKET_SECRET_KEY`
  (XChaCha20-Poly1305) into a cookie in the browser that started the sign-on.
  Any pod can open it; the browser can neither read nor alter it. A flood
  of sign-on starts therefore costs the server nothing and cannot block
  anyone else's sign-on. (Rows are only written after an IdP-signed answer:
  SAML assertion IDs for replay protection and the SAML ticket below.)
* **Sign-on CSRF.** The callback must arrive in the browser holding the
  flow's cookie, `oxidocket_sso_<tag>` (HttpOnly, `SameSite=Lax`), whose
  sealed state must match the callback's `state`/RelayState and provider;
  otherwise it is refused (`login_wrong_browser`). The tag is derived from
  the public state, so sign-ons in parallel tabs do not interfere, and the
  cookie is cleared after use. Over https the cookie is named
  `__Host-oxidocket_sso_<tag>` (Secure, `Path=/`, no `Domain`), which
  neither a sibling subdomain nor a network attacker can set. The `__Host-`
  prefix requires `Path=/`, so the browser sends these cookies with every
  request to the origin. To limit that, starting a sign-on keeps at most four
  flow cookies per browser and removes the oldest (a fifth parallel sign-on in
  another tab invalidates the oldest one). Over plain http (development only) the
  cookie is scoped to `Path=/api/v1/auth`.
* **OIDC state is single-use.** After a successful token exchange the
  state's hash is recorded (`oidc_used_states`, kept for 10 minutes), so a
  replayed callback fails (`login_expired`) even with an IdP that redeems
  an authorization code twice.
  *Residual risk:* an attacker who can write cookies into the victim's
  browser for our origin (a cookie-injection bug on the same host, or plain
  http on a hostile network) could plant their own flow cookie and make the
  victim finish the attacker's sign-on. Serve OxiDocket over https only.
* **SAML ACS and `SameSite=Lax`.** A SAML sign-on takes these steps:
  1. The IdP returns the assertion in an auto-submitted, *cross-site* POST.
     Browsers do not send `SameSite=Lax` cookies with it, so the ACS cannot
     see the flow cookie.
  2. The ACS computes the AuthnRequest ID that `InResponseTo` must contain
     from the RelayState: `HMAC(instance key, provider id + RelayState)`.
     The RelayState carries its own expiry and stays under SAML's 80-byte
     limit. RelayStates from before this binding, without the `2.` prefix,
     are accepted until their embedded 10-minute expiry.
  3. It verifies the assertion, stores the user under a one-time ticket
     (valid for 2 minutes) and answers `303 See Other` to
     `/api/v1/auth/sso/complete?ticket=…&b=<tag>`.
  4. That top-level GET *does* carry the Lax cookie, which must hold the same
     RelayState. It shows a **"Continue as <name>?"** page naming the account
     the IdP signed on. Viewing the page does not use up the ticket.
  5. Only the page's same-origin form POST (the Origin is checked and the Lax
     cookie must be present) redeems the ticket and sets the session cookie,
     followed by a 303 into the UI.

  So nobody is signed on silently as an account they did not expect, for
  example by a leaked AuthnRequest or a planted flow cookie. The binding is
  checked *before* the ticket is used up, so a request from another browser
  can neither sign on nor use up the ticket. **Cancel**
  (`POST /auth/sso/cancel`) clears the flow cookie and, when the binding
  matches, deletes the ticket. No cookie is ever set on the cross-site POST
  response, and the session cookie stays `SameSite=Lax`. This works on plain
  http, too (no `SameSite=None` needed).

  The confirmation page follows `prefers-color-scheme` (the UI's dark and
  light tokens) and carries the OxiDocket mark inline, so it loads nothing
  else. Its own CSP (`confirm::CSP`) allows only its inline styles and its form.
* **CSP `form-action 'self'`.** Sign-ons start with a GET navigation (a link),
  never a form submitted from our pages, so `form-action` never governs the
  redirect to the IdP. The POST to our ACS is submitted by the IdP's page
  under the IdP's own CSP. Our 303 responses go to our own origin.
* **Open redirects.** `return_to` must be a same-origin path. Absolute URLs,
  `//host`, backslashes and control characters fall back to `/`.
* **SSRF.** The OIDC HTTP client never follows redirects and has a 10 s
  timeout.

## SAML library choice: samael + libxmlsec1

XML signature verification (canonicalization, reference resolution, and
defending against signature wrapping) is hard to implement correctly, so
OxiDocket does not implement it. Options evaluated (November 2026):

| Option | Age / adoption | Verdict |
|--------|----------------|---------|
| **`samael` 0.0.22** + `xmlsec` feature | since 2020, ≈1M downloads; verification is done by **libxmlsec1**, the reference XML-DSig implementation also used by python3-saml/xmlsec and many SPs | **chosen** |
| `saml-rs`, `risaml` (a fork of saml-rs), `saml` (pure Rust) | first published 2026-06-14, 2026-09-24 and 2026-05-28 respectively; months of history | too new to trust for security checks |
| `bergshamra` / `xml-sec` (pure-Rust XML-DSig) | first published 2026-02-22 / 2026; the current `xml-sec` 0.7.0 (2026-11-26) fails the 7-day age gate | promising, revisit later |

How we use samael safely:

* The IdP certificate is always required. Without one, samael would skip
  verification.
* Verification uses `ReduceMode::ValidateAndMarkNoAncestors`, so only the
  xmlsec-verified subtree is parsed. A test wraps a signed response inside
  an unsigned one and checks this.
* Only SHA-2 RSA/ECDSA signature and digest algorithms are allowed.
* samael checks the audience only when one is present, so we additionally
  require an AudienceRestriction. We replace its 32-bit AuthnRequest IDs
  with 128-bit ones and add replay protection.

The trade-off: libxml2 and libxmlsec1 are C libraries. They have had
memory-safety CVEs over the years, and they need system packages to build
and run. The build packages (and the macOS libxml2 setting) are listed under
[Development](../README.md#development); the release image installs the
runtime libraries (see [the container image](deploy.md#2-the-container-image)).

A fully static (musl/distroless-static) image is not possible with this
choice. Use a slim glibc base such as `debian:trixie-slim` or
`gcr.io/distroless/cc` plus those libraries.

Advisory check (OSV/RustSec, 2026-11-30): no advisories for `samael`, `libxml`,
`openidconnect`, `ldap3` or `chacha20poly1305`. libxml2/libxmlsec1 themselves
are patched through the base image; rebuild images regularly.

We judge this the most secure option available today: a mature, widely
deployed verifier behind a narrow, well-tested interface. Swapping in a
pure-Rust verifier later only touches `sso::saml::verify_response`.

## Local development and live verification

```sh
ruby scripts/sso_dev.rb up                  # OpenLDAP (11389 StartTLS, 11636 LDAPS) + Keycloak (127.0.0.1:18180)
eval "$(ruby scripts/sso_dev.rb serve)"     # in a second terminal: OxiDocket on :8104 (DB oxidocket_sso)
OXIDOCKET_ADMIN_TOKEN=$(ruby scripts/sso_dev.rb token) ruby scripts/sso_dev.rb configure
eval "$(ruby scripts/sso_dev.rb env)"
cargo test --test sso_live -- --include-ignored   # live LDAP (StartTLS, LDAPS, CA check) + OIDC discovery
ruby scripts/sso_dev.rb down
```

Browser check: test in Chromium and WebKit. Open
`http://localhost:8104/api/v1/auth/<kind>/<provider id>/login?return_to=/api/v1/admin/auth-settings`
in a fresh browser profile and sign on at Keycloak:

| Flow | Account | Expected |
|------|---------|----------|
| OIDC | carol / carol-pw | lands on `/api/v1/admin/auth-settings` with 200 JSON (carol provisioned, admin via `oxi-admins`) |
| SAML | dave / dave-pw | lands there with 403 (signed on, not admin); after adding dave to `oxi-admins` in Keycloak, 200 |
| SAML after an OIDC sign-on as carol (same Keycloak session) | — | `/login?sso_error=email_conflict` (carol already belongs to the OIDC provider) |

LDAP is checked with curl:
`curl -i -H 'content-type: application/json' -H 'x-requested-with: oxidocket' -d '{"username":"alice","password":"alice-pw"}' http://localhost:8104/api/v1/auth/ldap/<id>/login`
returns 200, `Set-Cookie: oxidocket_session=…`, and `is_admin: true`.

Keycloak runs on `127.0.0.1` and OxiDocket on `localhost`. These are
different sites, so a browser test really exercises the cross-site POST
and the `SameSite` cookie behavior.

Test accounts (password `<name>-pw`):

* LDAP: alice (oxi-admins), bob.
* Keycloak: carol (oxi-admins), dave, and alice. Keycloak's alice shares an
  email address with the LDAP alice, so she demonstrates the
  `email_conflict` refusal.

Tests that run without containers (`cargo test`):

* Unit tests: filter escaping, claim and attribute mapping, the sealing round trip and tamper cases, return-to validation, and SAML. The SAML tests cover valid responses, unsigned, tampered and foreign-signed ones, SHA-1, signature wrapping, InResponseTo, audience, destination, expiry and not-yet-valid.
* `tests/sso.rs`: admin API authorization and validation, write-only secrets, lockout protection, LDAP rate limiting, and the full SAML sign-on through the router against an in-process signing IdP. The SAML part covers provisioning, admin mapping, linking, conflicts, replay, the ticket and browser binding, and open redirects.

## Not yet implemented

* Periodic LDAP group/attribute sync. Today attributes and admin rights are
  synchronized at each sign-on, and no deprovisioning job exists.
* SAML single logout, encrypted assertions, IdP metadata URL import.
* OIDC UserInfo endpoint, so claims must be in the ID token.
* RP-initiated logout at the IdP.
