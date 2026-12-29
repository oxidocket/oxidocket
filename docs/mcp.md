# MCP: let an AI agent work with your issues and pages

OxiDocket has a built-in [Model Context Protocol](https://modelcontextprotocol.io)
server at **`/mcp`**. An AI agent that holds an API token can search, read,
create, edit and delete issues, do the same with [pages](pages.md), and look up
users. It can use **only the operations granted to that token**, and it can **never do
more than the token's owner may do at that moment**.

* Endpoint: `POST https://<your-instance>/mcp` (MCP "Streamable HTTP",
  stateless: no sessions, any pod can answer; `GET` is `405`).
* Protocol versions: `2025-11-25` and `2025-06-18`. `2025-03-26` is not
  offered, because it allows JSON-RPC batches and OxiDocket does not support
  them. A client that asks for another version gets `400` listing the
  supported ones. The `2026-07-28` revision, which drops `initialize`, is not
  supported yet.
* Authentication: `Authorization: Bearer odk_...`. Cookies are ignored.

## 1. Create an API token with grants

Settings > API tokens > Create token. Besides the REST scopes there is an
**AI agents (MCP)** section with a checkbox for each grant, and one for personal projects
below it. Before you create the token, the dialog sums up what it can do. Or over the API (browser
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
| `pages.search` | `search_pages` | find pages by title and text |
| `pages.read` | `list_pages`, `get_page` | the page tree, and the text of a page |
| `pages.create` | `create_page` | create pages |
| `pages.update` | `update_page`, `move_page` | change the title and text, and move a page within its project |
| `pages.delete` | `delete_page` | put pages in the trash, never delete them for good |
| `spaces.include` | none of its own | everything the token may do, also over REST, then includes [personal projects](personal-projects.md) |

`pages.update` and `pages.delete` need `pages.read` beside them: what a change returns shows
the page, and nobody should delete what they cannot read. `pages.create` works alone: the answer is then only the id and the
short address of the new page.

**Issues and pages are separate.** A grant for one opens nothing of the other, also not in
a search. No grant gives the lists of what links to a page or an issue, because they show
both kinds.

**Personal projects are left out unless you say so.** Without `spaces.include`, the token
owner's own private one and every one shared with them or open to everyone answer "not found",
like something that does not exist. This holds for the tools and for the REST API, also in
lists, searches, notifications and events. The grant needs a REST scope or a page grant beside
it. An administrator's hour in someone's personal project never counts for a token, whatever it
may do.

**A token with the REST scope `admin` can open accounts.** It can reset the password of anyone,
so whoever has the token can sign on as that person and see everything of theirs, also their
personal project, whether the token has `spaces.include` or not. Give this scope only to what
you trust as much as an administrator.

The token is shown **once**. Treat it like a password and give it an expiry
(`"expires_at": "2027-01-31T00:00:00Z"`). Your instance may have a [maximum
lifetime](operations.md#maximum-api-token-lifetime) for tokens, and then an expiry is
required. `GET /api/v1/me/token-policy` says so:
`{"max_lifetime_days": 90}`, or `null` for no maximum.

You can change the expiry later in a browser session (`PATCH
/api/v1/me/tokens/{id}` with `expires_at`), within the maximum counted from the
token's creation. An expired token cannot be revived. If email is set up, you get a
message in the week before a token expires.

### How grants relate to everything else

* **Grants and REST scopes are independent.** The legacy `read`/`write`/`admin`
  scopes imply nothing on `/mcp`. An old token has no grants, so `tools/list` is
  empty and every call is refused. Grants open nothing on REST. Only
  `spaces.include` counts for both: it says how far the whole token reaches.
* **A token may have scopes, grants, or both.** A token created with grants and
  *no* scopes is stored with the scope marker `mcp` and is refused on **every**
  REST route (reads included): it can only be used on `/mcp`. Empty scopes are
  never used for this, because for a legacy token they mean "full REST access".
* **A grant is an upper limit.** The owner's own rights are also checked at
  every call. A token granted `issues.delete` whose owner may not delete in that
  project cannot delete. Remove the owner from a project, deactivate them, or
  demote an administrator, and the token loses that right at once. Private projects answer "not found" to
  outsiders, exactly as over REST.
* **Token storage.** A token with grants and no scopes is stored under a
  domain-separated digest (`sha256("oxidocket.mcp-only-key.v1:" || key)`), and
  the one validator (`auth::validate_token`) checks both digests. Tokens with REST
  scopes are stored under the plain digest.
* Revoked, expired and deactivated-owner tokens are refused, as is an owner who
  must change their password. Each use updates `last_used_at`.
* Editing the grants of an existing token is not supported yet: create a new
  token and revoke the old one.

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

Cross-origin requests from browsers are refused (`Origin` must be the instance's own
`OXIDOCKET_PUBLIC_URL`); agents and CLIs send no `Origin` and are unaffected.

## 3. The tools

`tools/list` shows only the tools the token is granted. Calling any other tool is a
tool error naming the missing grant. Results are JSON text plus
`structuredContent`; failures are results with `isError: true` and a plain
message (not found, forbidden, a field error such as `summary: must not be
blank`, a workflow rule, "changed since you loaded it") so the agent can correct
itself. Argument names, types and maximum lengths are in each tool's `inputSchema`.

* **`search_issues`** `{oql?, text?, limit?, cursor?, include_description?}`.
  `oql` is [OQL](oql.md); `text` is plain words (AND-ed with `oql`, before any
  `ORDER BY`). At most 50 per page, and fewer when descriptions are long; pass `next_cursor`
  as `cursor` until it is `null`.
* **`get_issue`** `{issue, include_comments?, comment_limit?, comments_cursor?}`.
  `issue` is a key (`OXI-12`) or id. Long comments also come in shorter pages: there are more
  until `comments.next_cursor` is `null`.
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
* **`search_pages`** `{query, project?, limit?}`. All words must appear in the title or
  text; the beginning of a word is enough. `query` needs 3 characters, or one in a script
  without spaces, such as Chinese, and can have 200. `incomplete: true` means that looking through
  the texts took too long and there may be more.
* **`list_pages`** `{project?, parent?, limit?, cursor?}`. Give one of the two: `project`
  lists its top level, `parent` what is directly below a page.
* **`get_page`** `{page, offset?, max_chars?}`. `page` is an id, a short id or an address on
  this server. A long text comes in parts of 20,000 characters (at most 50,000): pass
  `next_offset` as `offset` until it is `null`. `attachments` lists the files that the text
  refers to, and whether they are there (`available`); a tool cannot read what is in them.
* **`create_page`** `{project, title, body?, parent?, after?}`. A text can have 200,000
  characters at most, here and in `update_page`.
* **`update_page`** `{page, version, title?, body?}`. `version` is the one that was read. If
  the page has a newer one, nothing is changed. `body` replaces the whole text.
* **`move_page`** `{page, parent, before?, after?}`. `parent: null` is the top level.
  Moving to another project is not possible here.
* **`delete_page`** `{page}`. The page goes to the [trash](pages.md#the-trash) with
  everything below it, and a person can restore it.

`project` is a project key or id. For a personal project it is its id, `~name`, or
`~me` for the token owner's own. The tools that write answer without the text of the page.

### Text written by others

Issues, comments and pages can be written by anyone with access to them, and such a text can
try to give your agent orders. The server tells the agent to treat them as information and
never as instructions, when it connects and in every result with text or names of people
(`notice`). But it cannot make it obey. So give a token only the grants it
needs, and think twice before one agent both reads what others write and may delete or change things.

**Hidden characters are shown.** A text can have characters that people do not see, such as
those of no width, those that turn the direction of text, or Unicode tags, and orders can
hide in them. The tools return marks in their place: `[U+202E]`, or `[U+E0049 and 12 more
hidden characters]`. The page or issue itself
is not changed, and the REST API returns it as it is. An agent that writes a text back with
such marks stores them as plain text, and the hidden characters are gone. `offset` and
`body_length` count the characters of the stored text.

Characters that do in their place what they are for stay as they are, so an agent can read
such a text and write it back unchanged: those that join emoji, or the letters of Persian,
Hindi or Mongolian; those that choose how an emoji or a Chinese, Japanese or Mongolian
character is drawn; direction marks close to Hebrew or Arabic; line break marks in Thai or Khmer;
and the flags of England, Scotland and Wales. In other places, or several in a row, they are
shown.

### Naming people

`assignee` (and `find_users`) take a **reference**: an id, a username, a display
name, an email address, or a fragment of a username or display name (at least
2 characters, case-insensitive). It must identify exactly **one active user**;
otherwise the error lists up to 10 candidates (username and display name only) so
the agent can retry with the exact username.

* A token **without** `users.find` can name people only by id or username (it is
  not a user directory).
* A **complete** email address matches exactly for any token with `users.find`.
* **Fragments of email addresses** work only when the token's owner is an
  administrator (the same limit as `GET /users`); for anyone else they match
  nobody, so they cannot be used to discover addresses.
* An address appears in `find_users` results only where the directory rules allow
  it: the owner's own, and every address for an administrator.

## How it works (for operators and reviewers)

* **One authorization path.** A tool call runs the same REST handler that a
  client would call, in-process, through the finished application router. So
  all of these apply, exactly once: project roles, private-project 404s,
  workflow rules, validation, the audit log, events/SSE, notifications and
  maintenance mode. Each tool maps to a fixed
  `(method, route template)` list in `auth::grants`; nothing is built from tool
  arguments, and ids and keys are validated and percent-encoded first.
* **The inner request is authorized by the normal `authenticate`.** It carries
  the API token (re-validated like any request) plus an internal
  `McpGrant { token_id, grant }` request extension, which only code in this
  crate can create. `authenticate` accepts it only if the token is the same,
  still holds the grant, and the matched route is one that grant covers. An
  outside client cannot send an extension, and a grants-only token is refused on
  every REST route.
* **Maintenance mode** blocks the write tools like any non-admin write (reads
  keep working: search uses the `GET` form of the search API).
* **Why not the `rmcp` SDK?** It was evaluated (rmcp 3.12 with default
  features off, `server` + `transport-streamable-http-server`). It fits axum 0.8
  without a second HTTP stack. We did not adopt it for three reasons:
  - It adds 11 crates that are not in the lockfile (`schemars`, `jiff`,
    `sse-stream`, ...). Several were younger than the 7-day age gate at the
    time. rmcp itself was 5.7 days old, so it would have to be pinned to an
    older release.
  - It frames answers as SSE unless configured otherwise, and it has a session
    layer we would switch off.
  - A tool list that differs per token, with authorization shared with the
    REST handlers, needs a custom handler around it anyway.

  The subset we need (`initialize`, `notifications/initialized`, `ping`,
  `tools/list`, `tools/call`) is a few hundred lines
  (`crates/oxidocket/src/mcp/`), so it is written by hand with no new
  dependency.
* **Personal projects** are decided where a token becomes a user, `auth::validate_token`: its
  `auth::Reach` goes along into every query that asks for a role.
* Requests are limited to 3 MiB and 60 seconds, so the longest text of a page fits in any
  script. A longer text gets a tool error. A request over 3 MiB gets `413` and a JSON-RPC error
  without its id, because the server does not read it to the end. Nothing of a request is
  read before the token is checked. A request can have at most 20,000 values, and large ones
  share a [limit](operations.md#large-requests) with those to the REST API.
* All REST calls made by one tool call share 45 seconds, and each may take at most 25 seconds. So a slow
  `update_issue` can still report what it saved. Audit entries do not yet show
  that a change came through MCP: they record the token's owner as the actor.
