# Access without signing on

A project can let anyone read its issues, its pages or both, without an account. This is
off at first, and it takes two decisions:

1. An administrator allows it, under **Access without signing on** in the instance settings
   (`public_access_enabled` in the API).
2. An admin of the project chooses what is public, under **Access without signing on** in the
   project settings (`tickets_public` and `pages_public` in the API).

What is public can be read by everyone who can reach the server, search engines included.
The addresses are the usual ones: send someone the link of an issue, a page or the project.
There is no public list of projects.

## What people see

| | Public | Not public |
|---|---|---|
| Issues | Key, summary, description, type, status, priority, labels, dates, parent, comments | Who reported, has or watches it, its history, links to other issues, boards, sprints, story points |
| Pages | The tree, and each page as it is now | Earlier versions, the trash, what mentions a page |
| Files | Those that a public issue, comment or page shows now, and previews that are there already | All others, also those that only an earlier version of a page has |
| Project | Key, name, description, color | Members, lead, settings |

- **People have no names.** A comment is by a "Team member". Names that someone typed in a
  text, mentions (`@ada`) included, stay as they are.
- **Email addresses are hidden**, also those typed in a text: it says `[email]` there. That
  is so for texts, names and titles. The content of a file is sent as it is.
- Links to something that is not public still show their words. Whoever follows one is asked
  to sign on.
- People can only read. Search, exports and live updates need an account.
- Someone who is signed on but has no access to the project sees the same as everyone.

## Switching it off

Either switch takes effect with the next request. If the administrator switches it off,
nothing is public any more, whatever the projects have set. Their choices are kept, so they
are public again at once if it is switched on again. What others copied, or a search engine
has kept, stays with them.

An area that is turned off in a project is not public. An archived project stays public, if
it was. Personal projects cannot be public, only [shared](personal-projects.md).

The audit log has an entry when an admin changes what is public (`project.update`, with
`public`) or an administrator changes the setting.

## Archives

An [export](export-format.md) says what is public in a project, and an import keeps that. The
review of an import warns about it (`project_public`, `public_access_on`).

## For scripts and agents

The endpoints are in the API document (`/api/v1/openapi.json`) under `public`. They need no
credentials, and give the same answer with and without. What is not public answers `404`,
like what does not exist. People who are not signed on share a small part of the server: if
that is taken, they get `429` and can try again.
