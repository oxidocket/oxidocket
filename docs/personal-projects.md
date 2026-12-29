# Personal projects

Everyone can have one personal project, at `/u/<name>`. It holds only [pages](pages.md), no
issues. This page is for the people who keep one, and for administrators.

You find yours in the sidebar, below your other projects, as **My personal project** (or press
`g` then `m`). Those shared with you follow it and are marked **Personal**. The **Projects**
screen also lists those that everyone can read. The gear in your personal project leads to its
name, who can read it and whom you share it with.

## Who can read your project

It is private until you share it: with single people, who can read or also write,
or with everyone who is signed on, who can read it. Only you see whom you shared it
with. (The others see who wrote a page, and administrators see whom you added in the
audit log.)

**Administrators cannot open your project unnoticed with their own account.** One who
needs to see it has to give a reason and can then read it for one hour. You get a
notification with their name and the reason. You cannot switch these notifications
off, and nothing that an administrator can do in OxiDocket deletes them or marks them
as read, except as described next.

**An administrator can still get in as you.** They can

- reset your password and sign on with the new one;
- link your account to a sign-on identity that they control;
- change your account in the directory or identity provider you sign on with, if they
  run that too;
- change the settings of the sign-on provider that you use, here or with an import, so
  that a server they control says who you are;
- read the database, if they run the server and have its secret key.

OxiDocket cannot prevent this, and **sends you no notification of it**. In your
account, they can also read your notifications and mark them as read. Password resets,
linked identities and changed providers are in the audit log, which only administrators
read. If your password stops working
and you did not change it, or you are signed out everywhere, ask who reset it.

Do not keep anything in a personal project that nobody who runs this server may ever
see.

**API tokens and AI agents stay out unless you let them in.** An
[API token](mcp.md#1-create-an-api-token-with-grants) cannot even see that a personal project
exists, yours included, unless you create it with **Include personal projects**. This holds for
scripts that use the REST API and for agents connected through MCP. With it, the token can do in
your personal project what you allow it elsewhere, and reaches those of others that you can open.
An administrator's hour in your project is for that person, signed on in a browser: it never
opens the project to a token.

## When you leave

While your account is deactivated, the people your project is shared with can still
read it, and nobody can change it. If the account is activated again, everything is
as before.

After 7 days without a break, or at once if the account is deleted, an administrator
can give it to someone else, who then owns it and everything in it. If you come
back, you find a notification that says who gave it away and when (without a name if it was
done with the master admin API key, or that administrator's account is deleted), together with
all earlier ones. You cannot read the project any more unless its new owner shares it with
you, but you can create a new one.

## Exporting your project

You can export your personal project as a file, under **Sharing and settings** in it. While
personal projects are switched off, choose **Export…** next to it on the **Projects** screen.
The file holds everything you can read in it: the pages with all their versions and the trash,
the files that they use, and whom the project is shared with. Only you can start this
export and download the file.

The file is not encrypted. Only administrators can import, so **whoever imports it for
you can read it**. The imported project is private: share it again with the people you
choose, under **Sharing and settings**. You get a notification that says who
imported it. See [Export, import and backup](data-ownership.md#your-personal-project).

## What a backup shows

Administrators can export the whole instance as a backup. Personal projects are in it, but
encrypted with the secret key of the server.

| Someone with the file sees | but not |
|---|---|
| that a personal project exists, and whose it is | its name |
| how much it holds in total | how many pages or files it has, or how large each is |
| by comparing two backups, whether it changed, by how much it grew, and roughly where in the data the first change is | what changed |
| the accounts of everyone on the instance | whom the project is shared with, or whether everyone can read it (but see below) |

**Two backups together can show who reads a personal project.** The encrypted data also changes
when the owner or someone it is shared with changes their password, email address or username,
or is deactivated. Someone who knows of such a change, and has a backup from before and one from
after it, can conclude which personal projects that person can read.

Someone who also has the secret key can decrypt it, just as they could read the database.

**When a backup is restored,** your project goes back to you and nobody else. It needs your
account with the same id: one that is on the instance, or that the same import restores.
If you have another account there, your project is left out. It is also left out if your
account there came with an earlier import and you sign on differently now, for example with
a new password: it could be someone else's. If your account was deactivated,
the 7 days start again. If it was deleted before the backup was made, the project has no
owner there, and an administrator can give it away as described above. An administrator
cannot give your project to someone else through an import, or by changing an account in the
file. The exception is a sign-on provider that they control: with it they can sign on as
you (see [Who can read your project](#who-can-read-your-project)). A backup in which someone
changed your password or email address is refused as a whole.
An older backup brings the project back as it was then, also for people whom you have removed
since: check **Sharing and settings** after a restore.
You get a notification that says who restored your project. It cannot be switched off.

A backup does not contain the notifications about who opened your project, nor names on
hold. On a new instance these start empty. The audit log is not in it either.

## In the API

The API calls personal projects `spaces`. `GET /spaces` lists those of others that you can read.
`shared_with=me` leaves out those that you can read only because everyone can, and `own=true`
adds your own. For its pages, use the same endpoints as for any project, with its id, `~<name>`
or, for your own, `~me` in place of the project key: `GET /projects/~me/pages`. An API token
needs the grant `spaces.include` for all of this. Without it, personal projects are missing from
the lists and are "not found", as are their files, exports and the jobs that make these.
Creating or exporting one is refused (403).

## Names

Usernames and names of personal projects share one namespace, ignoring case. A name that is given
up is held for 90 days: only the person who had it can take it back. One person can
have five names on hold. Some names (`admin`, `support`, `system` and others) are not
allowed for personal projects. Accounts can use them, but then need another name for theirs.

If someone else is just taking or giving up a name, or an import adds an account with
it, you get `409` (`name_busy`) after half a second. Try again in a few minutes.

`GET /me/space/name?name=...` says whether you could have a name, and nothing else.

**What others can find out.** Someone who tries a name learns whether it is taken, but not by
what. For a private personal project the answers are the same as for one that does not exist,
after the same number of database queries. A tiny difference in time remains (about 0.2 ms when
we measured it), which someone who is signed on can notice with some dozens of requests.

## For administrators

**Administration > Personal projects** is the screen for all of this; the switch is in
**Administration > Settings**. In the API:

- `GET /admin/spaces` lists them with their names and owners, not how they are
  shared. For an API token without `spaces.include` the list is empty, and entries about
  personal projects are left out of the audit log: see [below](#api-tokens-of-administrators).
- `POST /admin/spaces/{id}/access` with a `reason` opens one for an hour. Only an
  administrator who is signed on can do this: no API token, and not the master admin API key.
- `POST /admin/spaces/{id}/owner` with a `user_id` gives away the one of someone who
  left (409 `owner_recently_active` before the 7 days are over; `can_reassign` in the
  list says whether it is possible). The new owner must not have one. It stays
  shared as it was. If it was called like its former owner, it is renamed after the
  new one.

**Switching them off.** With the setting `personal_spaces_enabled` off, nobody can create,
change, give away or open a personal project, except that owners can still read their own.
Nothing is deleted, also not from the trash. Switch it on again, and everything is back.

**In the audit log** every entry about a personal project names its owner at that time
(`space_owner`). It shows

- that it was created, renamed (not from what to what), or made readable for
  everyone or private again;
- whom it is shared with, and as what;
- that its owner exported it or downloaded the export, and that an import brought it back;
- who opened it and why (with email addresses removed), and who gave it to whom.

What happens to the pages in a personal project is not in it: not when one is written, moved
within it, put in the trash or deleted. A page that moves between a personal project and another
project leaves an entry in the log of the other project, which says that it went to or came from
"a personal project", but not whose.

**Finding an email address** (`POST /admin/pi/find`, see
[Personal data at rest](operations.md#personal-data-at-rest)) also searches the pages in
personal projects, because an address must be erased everywhere. It gives the short id of
such a page, but not its title, or whose personal project it is in. The audit log does not
name the page either. The exception is a page that was ever in another project: the entries of
that project have its id.

### API tokens of administrators

A token without `spaces.include` is not shown that anyone has a personal project. So `GET
/admin/audit`, its export and its filter values leave out every entry about a personal project,
also those of pages that moved in or out of one, and `POST /admin/pi/find` leaves out what is
written in them. Because something may be missing, these answers always say
`"personal_spaces_included": false` for such a token, whether there is anything or not. An
export says it in the file: as the first line of NDJSON, or as a column in CSV. Someone who is
signed on, a token with `spaces.include` and the master admin API key get everything, and
`true`. What they exported is not shown to other tokens, because a filter can name a personal
project.

Exports of a personal project are left out of the list of jobs for such a token, and of every
number about jobs (`/admin/jobs/stats`, `/admin/system` and its health checks): how many there
are, how long the oldest waits, how many failed. A job of its own that waits only for such an
export says nothing about what it waits for, like one that waits for a free worker. So if a
queue does not move and the numbers do not say why, sign on, or look at the metrics, which count
all jobs and have no names.

Why an import, or an export of the whole instance, failed is not shown to such a token at all,
whatever the reason was, because it could be about a personal project. If an archive cannot be
imported because of one in it, the plan says only that there is an error that the token is not
shown. Whoever has the archive can guess what that means.

It can still export and import an instance, with the personal projects in the archive, but the
plan and the result do not say whether there are any: they have `"personal_spaces_included":
false` instead. It cannot import the archive of one personal project (403). In the job of
someone else's export, nobody is told whose it is.

The ids of the entries are consecutive, so a gap tells such a token that something is missing at
about that time: often an entry about a personal project, though a change that failed leaves a
gap too. It is not told what or whose.

**Do not rely on such a token to find all places of an address.** `POST /admin/pi/erase` erases
an address everywhere, also in personal projects, whatever the token. For a token without
`spaces.include` its numbers leave them out. The answer always says `"personal_spaces_erased":
true`, and for such a token `"personal_spaces_counted": false`, whether there was anything in
one or not. The audit log keeps all numbers: those of personal projects are under
`in_personal_spaces` in the entry, which such a token is not shown.

**Resetting a password opens a personal project.** Any token with the scope `admin` can reset
the password of the owner. Whoever has the token can then sign on as the owner and read it. The
owner is signed out by that and has to ask for a new password, and the audit log has an entry,
but no notice says that their project was opened.