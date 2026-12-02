# MCP: let an AI agent work with your issues

OxiDocket has a built-in [Model Context Protocol](https://modelcontextprotocol.io)
server at **`/mcp`**. An AI agent that holds an API key can search, read,
create, edit and delete issues and look up users, but **only for the operations
that key was explicitly granted**, and **never beyond what the key's owner may do
right now**.

* Endpoint: `POST https://<your-instance>/mcp` (MCP "Streamable HTTP",
  stateless: no sessions, any pod can answer; `GET` is `405`).
* Protocol versions: `2025-11-25`, `2025-06-18` (`2025-03-26` allowed JSON-RPC
  batches, which are not supported, so it is not offered). A client that asks
  for another version gets `400` listing the supported ones. (The
  `2026-07-28` revision, which drops `initialize`, is a follow-up.)
* Authentication: `Authorization: Bearer odk_...`. Cookies are ignored.

## 1. Create a key with grants

Settings > API tokens > Create token. Besides the REST scopes there is an
**AI agents (MCP)** section with one checkbox per grant. Or over the API (browser
session only: a token can never create another token):

```sh
curl -X POST https://oxi.example.com/api/v1/me/tokens \
  -H 'Content-Type: application/json' -H 'X-Requested-With: oxidocket' \
  -b 'oxidocket_session=...' \
  -d '{"name": "triage agent",
       "mcp_grants": ["issues.search", "issues.read", "issues.update", "users.find"],
       "expires_at": "2027-03-01T00:00:00Z"}'
```

| Grant | Tool | What it allows |
|---|---|---|
| `issues.search` | `search_issues` | OQL or text search, paginated |
| `issues.read` | `get_issue` | one issue with its comments |
| `issues.create` | `create_issue` | create issues |
| `issues.update` | `update_issue` | fields, status transitions, assignee, comments |
| `issues.delete` | `delete_issue` | delete issues |
| `users.find` | `find_users` | find users by name or email (and name them in assignee fields) |

The key is shown **once**. Treat it like a password and give it an expiry.

### How grants relate to everything else

* **Grants and REST scopes are independent.** The legacy `read`/`write`/`admin`
  scopes imply nothing on `/mcp` (an old key has no grants: `tools/list` is empty
  and every call is refused). Grants imply nothing on REST.
* **A key may have scopes, grants, or both.** A key created with grants and *no*
  scopes is stored with the scope marker `mcp` and is refused on **every** REST
  route (reads included): it can only be used on `/mcp`. (Empty scopes would
  mean "full REST access" for a legacy key, so they are never used for this.)
* **A grant is a ceiling, checked at every call.** A key granted
  `issues.delete` whose owner may not delete in that project cannot delete.
  Remove the owner from a project, deactivate them, or demote an administrator,
  and the key loses that right at once. Private projects answer "not found" to
  outsiders, exactly as over REST.
* **Upgrades and rollbacks.** A key with grants and no scopes is stored under a
  domain-separated digest (`sha256("oxidocket.mcp-only-key.v1:" || key)`), and
  the one validator (`auth::validate_token`) checks both digests. A pod from
  before this feature cannot find such a key, so it answers `401` instead of
  treating the key as having REST read access. Keys with REST scopes are stored
  as before. After a rollback, MCP-only keys stop working until you roll
  forward again.
* Revoked, expired and deactivated-owner keys are refused, as is an owner who
  must change their password. Each use updates `last_used_at`.
* Editing the grants of an existing key is not supported yet: create a new key
  and revoke the old one.

## 2. Connect an agent

**Claude Code:**

```sh
export OXIDOCKET_TOKEN=odk_...
claude mcp add --transport http oxidocket https://oxi.example.com/mcp \
  --header "Authorization: Bearer $OXIDOCKET_TOKEN"
```

**A JSON configuration** (Claude Desktop through a remote connector, Cursor,
and most others):

```json
{
  "mcpServers": {
    "oxidocket": {
      "type": "http",
      "url": "https://oxi.example.com/mcp",
      "headers": { "Authorization": "Bearer odk_..." }
    }
  }
}
```

**By hand, with curl:**

```sh
H='Authorization: Bearer odk_...'
curl -s https://oxi.example.com/mcp -H "$H" -H 'Content-Type: application/json' \
  -H 'Accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"curl","version":"0"}}}'
curl -s https://oxi.example.com/mcp -H "$H" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/list"}'
curl -s https://oxi.example.com/mcp -H "$H" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"search_issues","arguments":{"text":"login timeout"}}}'
```

Browsers' cross-origin requests are refused (`Origin` must be the instance's own
`OXIDOCKET_PUBLIC_URL`); agents and CLIs send no `Origin` and are unaffected.

## 3. The tools

`tools/list` shows only the tools the key is granted. Calling any other tool is a
tool error naming the missing grant. Results are JSON text plus
`structuredContent`; failures are results with `isError: true` and a plain
message (not found, forbidden, a field error such as `summary: must not be
blank`, a workflow rule, "changed since you loaded it") so the agent can correct
itself. Argument names and types are in each tool's `inputSchema`.

* **`search_issues`** `{oql?, text?, limit?, cursor?, include_description?}`.
  `oql` is [OQL](oql.md); `text` is plain words (AND-ed with `oql`, before any
  `ORDER BY`). At most 50 per page; pass `next_cursor` as `cursor` for more.
* **`get_issue`** `{issue, include_comments?, comment_limit?, comments_cursor?}`.
  `issue` is a key (`OXI-12`) or id.
* **`create_issue`** `{project, summary, description?, type?, status?, priority?,
  assignee?, labels?, due_date?, estimate?, parent?}`. `type` and `status` are
  names (an unknown one lists the valid ones).
* **`update_issue`** `{issue, summary?, description?, status?, type?, priority?,
  assignee?, labels?, add_labels?, remove_labels?, due_date?, estimate?, parent?,
  comment?, expected_updated_at?}`. `null` clears `description`, `assignee`,
  `due_date`, `estimate` and `parent`. The comment is added after the changes
  are saved; if only the comment fails the error says the changes were saved.
* **`delete_issue`** `{issue}`. Only the reporter or a project admin (REST rule).
* **`find_users`** `{query, limit?}`.

### Naming people

`assignee` (and `find_users`) take a **reference**: an id, a username, a display
name, an email address, or a fragment of a username or display name (at least
2 characters, case-insensitive). It must identify exactly **one active user**;
otherwise the error lists up to 10 candidates (username and display name only) so
the agent can retry with the exact username.

* A key **without** `users.find` can name people only by id or username (it is
  not a user directory).
* A **complete** email address matches exactly for any key with `users.find`.
* **Fragments of email addresses** work only when the key's owner is an
  administrator (the same ceiling as `GET /users`); for anyone else they match
  nobody, so they cannot be used to discover addresses.
* An address appears in `find_users` results only where the directory rules allow
  it: the owner's own, and every address for an administrator.

## How it works (for operators and reviewers)

* **One authorization path.** A tool call runs the same REST handler a client
  would call, in-process, through the finished application router (so project
  roles, private-project 404s, workflow rules, validation, audit log,
  events/SSE, notifications and maintenance mode all apply, once). Each tool maps to a fixed
  `(method, route template)` list in `auth::grants`; nothing is built from tool
  arguments, and ids and keys are validated and percent-encoded first.
* **The inner request is authorized by the normal `authenticate`.** It carries
  the key's bearer token (re-validated like any request) plus an internal
  `McpGrant { token_id, grant }` request extension, which only code in this
  crate can create. `authenticate` accepts it only if the token is the same,
  still holds the grant, and the matched route is one that grant covers. An
  outside client cannot send an extension, and a grants-only key is refused on
  every REST route.
* **Maintenance mode** blocks the write tools like any non-admin write (reads
  keep working: search uses the `GET` form of the search API).
* **Why not the `rmcp` SDK?** It was evaluated (rmcp 3.12 with default
  features off, `server` + `transport-streamable-http-server`). It fits axum 0.8
  without a second HTTP stack, but: it adds 11 crates that are not in the
  lockfile (`schemars`, `jiff`, `sse-stream`, ...), several of which were
  younger than the 7-day age gate at the time (rmcp itself was 5.7 days old, so
  it would have to be pinned to an older release); it frames answers as SSE
  unless configured otherwise and has a session abstraction we would switch
  off; and a tool list that differs per key, with authorization shared with the
  REST handlers, means writing a custom handler around it anyway. The subset
  needed (`initialize`, `notifications/initialized`, `ping`, `tools/list`,
  `tools/call`) is a few hundred lines (`crates/oxidocket/src/mcp/`), so it is
  hand-written, with no new dependency.
* Requests are limited to 256 KiB and 60 seconds; the REST calls of one tool
  call share 45 seconds (each at most 25), so a slow `update_issue` still
  reports what it saved. Audit entries do not (yet) say a change came through MCP: they
  record the key's owner as the actor.
