# OxiDocket Query Language (OQL)

OQL finds issues. It looks like JQL:

```
project = OXI AND status != Done AND assignee = me() ORDER BY priority DESC, created
```

A query only ever sees issues in projects you can see. Nothing in a query can
widen that, and an error never reveals whether a project, status or user
exists. Saved filters run the same way: with the access of whoever runs them,
and `me()` means that person.

The web UI and API clients use the same endpoints (all under `/api/v1`):

| Endpoint | Purpose |
|---|---|
| `POST /search/issues` `{oql, limit, cursor, include}` | Run a query; returns `{items, next_cursor, warnings, total}` with issues in the list shape of `GET /projects/{key}/issues`. `warnings` lists parts of the query that may not do what you meant (e.g. an ignored `*`). `total` (first page only) is `{count, exact}`: exact up to 10,000, otherwise `{count: 10000, exact: false}` ("10,000+"); null if counting took too long. Only issues you can see are counted. |
| `GET /search/issues?oql=&limit=&cursor=&include=` | The same, for clients that can only `GET` (e.g. read-only tokens). |
| `GET /search/validate?oql=` | `{valid, error: {message, position, length, hint}}` without running the query. |
| `GET /search/suggest?oql=&cursor_pos=` | Autocomplete for the token at the cursor. |
| `GET /search?q=` | Quick search (command palette): issues and projects. |
| `/filters` | Saved filters; see below. |
| `GET /search/facets?by=status&oql=` | `{items: [{name, category, color, count}], total}`: matches per status, most first (statuses with the same name and category in different projects count together). Only issues you can see count. |
| `GET /search/recent?limit=`, `POST /search/recent` `{issue}` | Issues you viewed recently (most recent first, up to 20 kept per user, only those you can still see); the issue screens record a view as you open one. Recording an issue you cannot see is a 404. |

`include` accepts `description` (left out of results by default). `limit` is
1 to 200 (default 50). Pass a page's `next_cursor` to get the next page of the
*same* query; a cursor from a query with another `ORDER BY` is rejected (422).

## Conditions

A condition is `field operator value`. Combine conditions with `AND`, `OR`,
`NOT` and parentheses. `AND` binds tighter than `OR`. Keywords and field names
are case-insensitive. An empty query matches every issue you can see.

```
status = Done
assignee IN (alice, bob) OR assignee IS EMPTY
NOT (label = ui OR label = docs)
(priority >= high AND due < endOfWeek()) OR label = regression
```

Text in quotes on its own searches the summary and description:

```
"login timeout"          same as   text ~ "login timeout"
```

### Values

* Words need no quotes: `status = Done`, `key = OXI-12`, `due < 2026-03-01`.
* Quote values with spaces or symbols: `status = "In Progress"`. Use `"` or
  `'`, with `\` to escape the quote character.
* Quote keywords used as values: `label = "and"`.
* `EMPTY` (or `NULL`) means no value: `assignee = EMPTY` is `assignee IS EMPTY`.
* Names (statuses, types, projects, users) match case-insensitively. Ids
  (UUIDs) work too.

### Operators

| Operator | Meaning |
|---|---|
| `=` `!=` | is / is not (`==` and `<>` are accepted too) |
| `~` `!~` | contains / does not contain |
| `>` `>=` `<` `<=` | ordering (priorities, keys, dates, numbers) |
| `IN (a, b)` `NOT IN (a, b)` | any of / none of |
| `IS EMPTY` `IS NOT EMPTY` | has no value / has a value |

Negations include issues without a value: `assignee != alice` also finds
unassigned issues, exactly like `NOT assignee = alice`.

### Fields

| Field | Values | Operators |
|---|---|---|
| `project` | key or name | `= != IN ~` |
| `key` (`issue`, `id`) | `OXI-12`; `>`/`<` compare numbers within a project | `= != IN > >= < <=` |
| `status` | status name, e.g. `"In Progress"` | `= != IN ~` |
| `category` (`statusCategory`) | `todo`, `in_progress` (or `"in progress"`), `done` | `= != IN` |
| `type` (`issuetype`) | issue type name, e.g. `Bug` | `= != IN ~` |
| `priority` | `lowest` `low` `medium` `high` `highest` | `= != IN > >= < <=` |
| `assignee` | username, display name, id or `me()`; `~` matches part of a name | `= != IN ~ IS EMPTY` |
| `reporter` (`creator`) | same as assignee | `= != IN ~ IS EMPTY` |
| `watcher` | same as assignee | `= != IN IS EMPTY` |
| `label` (`labels`) | label (exact); `~` matches part of a label | `= != IN ~ IS EMPTY` |
| `parent` (`epic`) | parent issue key or id | `= != IN IS EMPTY` |
| `text` | words in the summary or description | `~ !~` |
| `summary` (`title`) | words in the summary | `~ !~` |
| `description` | words in the description | `~ !~ IS EMPTY` |
| `comment` (`comments`) | words in one of the issue's comments | `~ !~` |
| `created`, `updated` | dates and times | `= != > >= < <=` |
| `resolved` | when the issue entered a done status | `= != > >= < <= IS EMPTY` |
| `due` (`duedate`) | due date | `= != > >= < <= IS EMPTY` |
| `estimate` (`points`) | number | `= != IN > >= < <= IS EMPTY` |
| `sprint` | sprint name or id, or `currentSprint()`, `openSprints()`, `futureSprints()`, `closedSprints()`; a closed sprint matches the issues it had when completed; `IS EMPTY`: in no *open* sprint (unlike Jira, where it means never in any sprint) | `= != IN IS EMPTY` |
| `rank` | backlog order; only in `ORDER BY` | |

Text search (`text`, `summary`, `description`, and quoted text on its own)
finds issues containing **every** word, anywhere, ignoring case:
`text ~ "login timeout"` matches "Timeout on the login page". `%` and `_` are
ordinary characters. A trailing `*` (`summary ~ log*`, a JQL habit) is
ignored, since `~` already matches anywhere; validation reports a warning.

An **email address** in a search (`text ~ "ada@example.com"`, `comment ~`, quick
search, the `q` of an issue list) is found whole, in any case, wherever an
issue's summary, description or comment mentions it. A fragment of an address
(`ada@exam`, `example.com`) finds nothing: addresses are stored sealed, so only
the exact address can be looked up. Other words around it still match as above.

Matching ignores case (as the database's locale defines upper and lower
case) but not accents: `cafe` does not find "café", and `ß` does not match
`ss`. Sorting by text (`summary`, names) follows the database's collation.

### Dates and times

All dates are in UTC.

| Value | Meaning |
|---|---|
| `2026-01-15` | that whole day |
| `"2026-01-15 14:30"`, `2026-01-15T14:30:00+02:00` | an instant |
| `-7d`, `+2w`, `-3h`, `-30m`, `-1M`, `-1y` | relative to now: minutes `m`, hours `h`, days `d`, weeks `w`, months `M`, years `y` |
| `now()` | now |
| `today()` | today (a whole day) |
| `startOfDay()`, `startOfWeek()`, `startOfMonth()`, `startOfYear()` | the start of the current period (weeks start on Monday) |
| `endOfDay()`, `endOfWeek()`, `endOfMonth()`, `endOfYear()` | the last moment of the current period |

The period functions take an optional offset: `startOfWeek(-1w)` is the start
of last week, `endOfMonth(+1M)` the end of next month.

A whole day compares as a day: `created = 2026-01-15` is any time that day,
`created > 2026-01-15` starts the day after, `created <= 2026-01-15` includes it.

`due` is a date. Compared with a moment, it uses the moment's day: `due = now()`
is today, `due >= now()` today or later, `due > now()` from tomorrow and
`due <= now()` up to today. `<` reads a due date as its day's first moment, as
in JQL, so `due < endOfWeek()` includes Sunday.

Dates must be between the years 1 and 9999.

### Functions

| Function | Use with | Meaning |
|---|---|---|
| `me()`, `currentUser()` | assignee, reporter, watcher | whoever runs the query |
| date functions above | created, updated, resolved, due | |
| `currentSprint()` | sprint | the active sprint of the issue's project |
| `openSprints()` | sprint | active and future sprints |
| `futureSprints()` | sprint | sprints not started yet |
| `closedSprints()` | sprint | completed sprints (the issues they had when completed) |

JQL functions that OxiDocket does not support yet (`standardIssueTypes()`, `linkedIssues()`, `membersOf()`, ...) give an error
saying so, often with an alternative. So do JQL fields such as `resolution`
(use `resolved IS EMPTY`), `fixVersion` and `component`.

## Sorting

```
ORDER BY priority DESC, due, key
```

Up to five fields, each `ASC` (default) or `DESC`. Sortable fields: `project`,
`key`, `status` (by workflow category, then name), `category`, `type`,
`priority` (lowest to highest), `assignee` and `reporter` (by display name),
`summary`, `created`, `updated`, `resolved`, `due`, `estimate`, `rank`.
Issues without a value sort last ascending and first descending. Without
`ORDER BY`, results are newest first (`created DESC`). Ties are broken by
issue id, so paging is stable.

## Errors

`GET /search/validate` returns `{valid, error, warnings}`:

```json
{
  "valid": false,
  "error": {
    "message": "unknown field `stauts`",
    "position": 18,
    "length": 6,
    "hint": "did you mean `status`?"
  }
}
```

Warnings have the same shape. Besides things like an ignored `*`, a query
that names a project, status or issue type that none of **your** projects
has gets a warning at that name ("no status named `Reveiw` in the projects
you can see, so this never matches it"): the query is valid and runs, but
that condition cannot match, which would otherwise look like an honest "no
results" (a typo, or a status renamed since a filter was saved). Names are
compared only with projects you can see, so a name used only in a project
hidden from you reads exactly like one that does not exist. `/search/validate`
and the first page of `/search/issues` report them.

Invalid queries are a 422 (`validation_failed`) from `/search/issues`,
`POST`/`PATCH /filters` and `/filters/{id}/issues`. The problem body has the
message as a string in `errors.oql` and, as an extension, the same structure
in `oql_error`:

```json
{ "type": "validation_failed", "status": 422, "errors": { "oql": ["unknown field `stauts` (at position 18); did you mean `status`?"] },
  "oql_error": { "message": "unknown field `stauts`", "position": 18, "length": 6, "hint": "did you mean `status`?" } }
```

`position` and `length` count characters (Unicode code points) from 0. Errors
depend only on the query text: an unknown status or project is not an error
(it simply matches nothing), so errors cannot reveal what exists.

## Limits

A query has at most 4000 characters, 32 levels of nesting (parentheses,
`NOT`, function calls), 100 conditions, 200 values per list and 5 sort keys.

**Cost.** Each condition has a cost, roughly the milliseconds it takes on
50,000 issues: each word of a text search costs 12 in summaries, 36 in
descriptions (so 48 for `text`) and 26 in comments, and further words of the
same search a quarter of that; `label ~` 50; user, watcher and parent
matches 2; `~` on names 2; anything else 1. A query may cost at most 250; more
is a 422 "too expensive". The most expensive accepted query runs in about a
third of a second on 50,000 issues.

The cost does not depend on other conditions: `project = X AND ...` makes a
query return fewer issues, but the text of every visible issue is still
matched, so it costs the same. Use fewer `~` conditions instead.

**Time.** Search statements are cancelled after 2 seconds (422, "took too
long"); operators can change this with `OXIDOCKET_SEARCH_TIMEOUT_MS`.

**Concurrency** (all per server pod; with N pods behind a load balancer,
multiply by N):
* Each user may run 2 full searches (issue search, filter runs) and,
  separately, 2 interactive lookups (quick search, autocomplete) at once
  (`OXIDOCKET_SEARCH_CONCURRENCY`), so a UI running both never collides.
* At most half of the database connection pool (at least 2;
  `OXIDOCKET_SEARCH_GLOBAL_CONCURRENCY`) runs searches at once, so logins
  and every other request always find a connection.
* A request waits briefly for a slot, then gets `429` with `Retry-After: 1`.
* A slot is held until the query has finished, even if the client
  disconnects first.

## Confidentiality

A search only ever returns issues from projects you can see, and errors
never depend on what exists. Timing is designed not to reveal what hidden
projects contain either: for anyone who cannot see every project, searches
run without the trigram and label indexes (whose cost depends on all
issues' content) and with plans that do not depend on the searched values,
and every content condition (text, labels, comments, names) is evaluated
only for issues of projects you can see: hidden issues are skipped by
project before any of their content is looked at. Their statements are prepared separately from
those of people who see everything, so a plan cached for an administrator
is never reused for them. Measured on 50,000 issues (200 interleaved runs each, right after an
administrator ran the same searches), searching for a word, comment word or
label that occurs 5000 times in a hidden project and one that occurs nowhere
give overlapping timing distributions (the middle halves overlap, and the
medians differ by less than 0.3 ms) for `text ~`, `summary ~`, `comment ~`,
`label =` and quick search; `label ~` and autocomplete (40 runs each) show
the same within 0.3 ms.

What remains observable is coarse: the number of issues in hidden projects,
and of rows related to them (such as sprint memberships), affects how long
some searches take (those rows are visited and skipped by project), as with
any shared database; their content (text, labels, names, which sprint an
issue is in) does not. Contributed fields such as `sprint` get the same
guards: the search generates their SQL (see `oql::ext`). People who can see every project (administrators, members of
every project) get index-accelerated text search; for everyone else,
text searches over many issues are somewhat slower (tens of milliseconds
at 50,000 issues).

## Autocomplete

`GET /search/suggest?oql=status%20%3D%20in&cursor_pos=11` returns what can be
typed at the cursor (default: the end):

```json
{
  "context": "value",
  "field": "status",
  "prefix": "in",
  "replace": { "start": 9, "end": 11 },
  "suggestions": [
    { "label": "In Progress", "insert": "\"In Progress\"", "kind": "value", "detail": "in OXI, WEB" }
  ]
}
```

`context` is `field`, `operator`, `value`, `keyword`, `sort_field` or `none`.
Replace the characters `replace.start..replace.end` with a suggestion's
`insert` (quoted when needed). Values come from projects you can see: status
and type names, labels in use, project keys, issue keys, and active users.

## Quick search

`GET /search?q=...&limit=10` returns `{query, issues, projects}`, each best
first. Each issue hit has `matched` (`key`, `summary` or `description`) and a
`score`. Candidates are gathered in tiers, so a strong match is never crowded
out by many weak ones:

1. an issue key (`OXI-12`) or number (`12`) matches exactly and ranks first
   (a key is looked up, not searched as text);
2. summaries containing every word (at least 3 characters): those starting
   with the query first, then those containing it as a phrase, then the
   rest, most recently updated first;
3. summaries or descriptions containing every word, among the 5,000 most
   recently updated issues.

Quick search is for jumping to things; OQL (`text ~ "..."`) searches every
description.

## Saved filters

| Endpoint | |
|---|---|
| `GET /filters?scope=all\|mine\|starred\|shared&q=` | filters you can see, by name |
| `POST /filters` `{name, description, oql, visibility, project}` | save one (the OQL must be valid) |
| `GET /filters/{id}`, `PATCH /filters/{id}`, `DELETE /filters/{id}` | read; change (owner); delete (owner, system administrators, and admins of the project it is shared with) |
| `PUT /filters/{id}/star`, `DELETE /filters/{id}/star` | star / unstar (favourites, per user) |
| `GET /filters/{id}/issues?limit=&cursor=&include=` | run it, as you |

`visibility` is `private` (default; only you), `project` (everyone who can see
`project`, a key or id) or `public` (every signed-in user). A filter shares a
query, never issues: running it applies the runner's access, and `me()` is the
runner.

A `project` filter stays shared only while its owner can see the project.
If the owner loses access (removed from the project, deactivated, project
deleted), the filter behaves as `private`: only the owner sees it, its stars
from others no longer count, and the owner must make it private or share it
with another project before changing it.

Each filter reports `validation: {valid, error, warnings, validated_at}`,
checked when it is read (validity depends only on the OQL text, not on who
runs it; `warnings` include names none of the reader's projects has).
Running a filter whose OQL is no longer valid is a 422 with `oql_error`.

Each filter also reports `run_count` and `last_run_at` (every run of
`GET /filters/{id}/issues` counts once, on its first page, whoever runs it)
and `can_delete`, whether you may delete it.

## Boards

An agile board may be scoped by OQL (`filter_oql`). The board then shows the
issues of its project that match, evaluated for whoever looks at it: their
access, `me()` is them, and the same cost budget, timeout and limits as a
search (in its own allowance per user and its own share of the server's
search capacity, so boards never make searches wait, nor the reverse). OQL never reaches beyond the board's project. A board scope
holds at most 10,000 issues, the first in project rank order; the view then
says `truncated: true`. OQL is checked when a board is saved: invalid or too
expensive OQL is a 422 on `filter_oql` with `oql_error`.

Hard WIP limits count the board's cards for everyone alike: the board's OQL
is evaluated for no particular viewer, on the board's project. Every change to
an issue of a project with such a board (any field, on create, update, bulk
update, board moves, status replacement and sprint changes) is judged on the
issue exactly as written, inside the change's transaction: if it would
overfill a column the change is refused (409) and nothing is saved.

Because that check runs on every change while the project is locked, a board
with hard limits only accepts OQL that:

* does not depend on who looks (no `me()`, `currentUser()`);
* does not use fields whose values live outside the issue: `comment`,
  `watcher`, `sprint`, and any contributed field backed by another table.
  Adding a comment, a watcher or a sprint does not change the issue, so no
  check would see the issue enter the board;
* costs at most a quarter of the search budget (62); each check may take at
  most 300 ms.

Otherwise saving is refused (422 when setting the OQL, 409 when making a
column hard). Soft limits accept any valid OQL. If a filter cannot be
checked in time, changes are refused with a 409 of type
`wip_check_unavailable` naming the board; a project admin should simplify
its filter.

Two limits of hard WIP on OQL boards:

* Configuration changes are not checked. Renaming a status, a type or a
  user, or moving a status to another category, can change which issues an
  OQL filter matches (`status = Review`, `category = done`) and so overfill a
  column without any refusal; the column then shows `over`. These are admin
  actions, like the board configuration itself.
* Every change to an issue in a project with a hard-limited OQL board is
  checked, whatever field it touches (any field may affect the match), so
  those changes take the project lock one at a time. Measured with ten
  concurrent writers: about 470 changes/s at p95 26 ms, against about
  2,550/s without such a board. That is far above human editing rates, but
  bulk imports into such a project are slower.

## Examples

```
assignee = me() AND category != done ORDER BY priority DESC, due
project = OXI AND type = Bug AND created >= startOfWeek()
label IN (security, regression) AND resolved IS EMPTY
due < now() AND category != done ORDER BY due
"export csv" AND updated >= -14d
parent = OXI-1 ORDER BY rank
watcher = me() AND updated >= -1d ORDER BY updated DESC
reporter = me() AND assignee IS EMPTY
sprint = currentSprint() AND category != done ORDER BY rank
estimate >= 5 AND status = "In Progress"
priority >= high AND (assignee ~ ali OR assignee IS EMPTY)
```
