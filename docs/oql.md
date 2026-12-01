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
| `POST /search/issues` `{oql, limit, cursor, include}` | Run a query; returns `{items, next_cursor}` with issues in the list shape of `GET /projects/{key}/issues`. |
| `GET /search/issues?oql=&limit=&cursor=&include=` | The same, for clients that can only `GET` (e.g. read-only tokens). |
| `GET /search/validate?oql=` | `{valid, error: {message, position, length, hint}}` without running the query. |
| `GET /search/suggest?oql=&cursor_pos=` | Autocomplete for the token at the cursor. |
| `GET /search?q=` | Quick search (command palette): issues and projects. |
| `/filters` | Saved filters; see below. |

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
| `created`, `updated` | dates and times | `= != > >= < <=` |
| `resolved` | when the issue entered a done status | `= != > >= < <= IS EMPTY` |
| `due` (`duedate`) | due date | `= != > >= < <= IS EMPTY` |
| `estimate` (`points`) | number | `= != IN > >= < <= IS EMPTY` |
| `rank` | backlog order; only in `ORDER BY` | |

Text search (`text`, `summary`, `description`, and quoted text on its own)
finds issues containing **every** word, anywhere, ignoring case:
`text ~ "login timeout"` matches "Timeout on the login page". `%` and `_` are
ordinary characters.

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

### Functions

| Function | Use with | Meaning |
|---|---|---|
| `me()`, `currentUser()` | assignee, reporter, watcher | whoever runs the query |
| date functions above | created, updated, resolved, due | |
| `currentSprint()` | (reserved) | the active sprint, once the agile module provides a `sprint` field |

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

Invalid queries are a 422 from the search endpoints (field `oql`), and
`GET /search/validate` returns the details:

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

`position` and `length` count characters (Unicode code points) from 0. Errors
depend only on the query text: an unknown status or project is not an error
(it simply matches nothing), so errors cannot reveal what exists.

Limits: 4000 characters, nesting 32 levels deep, 100 conditions, 200 values
per list, 5 sort keys. Queries running longer than 5 seconds are cancelled.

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
first. An issue key (`OXI-12`) or number (`12`) matches exactly and ranks
first; then issues containing every word, with summary matches above
description-only matches. Each issue hit has `matched` (`key`, `summary` or
`description`) and a `score`. Text matching needs at least 3 characters.

## Saved filters

| Endpoint | |
|---|---|
| `GET /filters?scope=all\|mine\|starred\|shared&q=` | filters you can see, by name |
| `POST /filters` `{name, description, oql, visibility, project}` | save one (the OQL must be valid) |
| `GET /filters/{id}`, `PATCH /filters/{id}`, `DELETE /filters/{id}` | read; change or delete (owner; administrators may also delete) |
| `PUT /filters/{id}/star`, `DELETE /filters/{id}/star` | star / unstar (favourites, per user) |
| `GET /filters/{id}/issues?limit=&cursor=&include=` | run it, as you |

`visibility` is `private` (default; only you), `project` (everyone who can see
`project`, a key or id) or `public` (every signed-in user). A filter shares a
query, never issues: running it applies the runner's access, and `me()` is the
runner. Each filter reports `validation: {valid, error, validated_at}`,
checked when it is saved and whenever it runs.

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
estimate >= 5 AND status = "In Progress"
priority >= high AND (assignee ~ ali OR assignee IS EMPTY)
```
