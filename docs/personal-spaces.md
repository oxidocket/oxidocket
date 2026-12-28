# Personal spaces

Everyone can have one personal space for [pages](pages.md), at `/u/<name>`. This page is
for the people who keep one, and for administrators.

You find yours in the sidebar as **My space** (or press `g` then `m`), and those shared with
you below it. **Spaces** (`/u`) also has those that everyone can read. The gear in your space
leads to its name, who can read it and whom you share it with.

## Who can read your space

It is private until you share it: with single people, who can read or also write,
or with everyone who is signed on, who can read it. Only you see whom you shared it
with. (The others see who wrote a page, and administrators see whom you added in the
audit log.)

**Administrators cannot open your space unnoticed with their own account.** One who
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

Do not keep anything in a personal space that nobody who runs this server may ever
see.

**API tokens and AI agents stay out unless you let them in.** An
[API token](mcp.md#1-create-an-api-token-with-grants) cannot even see that a space exists,
yours included, unless you create it with **Include personal spaces**. This holds for scripts
that use the REST API and for agents connected through MCP. With it, the token can do in your
space what you allow it elsewhere, and reaches the spaces of others that you can open. An
administrator's hour in your space is for that person, signed on in a browser: it never opens
the space to a token.

## When you leave

While your account is deactivated, the people your space is shared with can still
read it, and nobody can change it. If the account is activated again, everything is
as before.

After 7 days without a break, or at once if the account is deleted, an administrator
can give the space to someone else, who then owns it and everything in it. If you come
back, you find a notification that says who gave it away and when (without a name if it was
done with the master admin API key, or that administrator's account is deleted), together with
all earlier ones. You cannot read the space any more unless its new owner shares it with
you, but you can create a new one.

## Exporting your space

You can export your space as a file, under **Sharing and settings** in the space. While
personal spaces are switched off, choose **Export** next to your space under **Spaces**. It
holds everything you can read in it: the pages with all their versions and the trash,
the files that they use, and whom the space is shared with. Only you can start this
export and download the file.

The file is not encrypted. Only administrators can import, so **whoever imports it for
you can read it**. The imported space is private: share it again with the people you
choose, under **Sharing and settings** in the space. You get a notification that says who
imported it. See [Export, import and backup](data-ownership.md#your-personal-space).

## What a backup shows

Administrators can export the whole instance as a backup. Personal spaces are in it, but
encrypted with the secret key of the server.

| Someone with the file sees | but not |
|---|---|
| that a space exists, and whose it is | its name |
| how much it holds in total | how many pages or files it has, or how large each is |
| by comparing two backups, whether it changed, by how much it grew, and roughly where in the data the first change is | what changed |
| the accounts of everyone on the instance | whom the space is shared with, or whether everyone can read it (but see below) |

**Two backups together can show who reads a space.** The encrypted data also changes when
the owner or someone it is shared with changes their password, email address or username, or
is deactivated. Someone who knows of such a change, and has a backup from before and one from after it, can
conclude which spaces that person can read.

Someone who also has the secret key can decrypt it, just as they could read the database.

**When a backup is restored,** your space goes back to you and nobody else. It needs your
account with the same id: one that is on the instance, or that the same import restores.
If you have another account there, your space is left out. It is also left out if your
account there came with an earlier import and you sign on differently now, for example with
a new password: it could be someone else's. If your account was deactivated,
the 7 days start again. If it was deleted before the backup was made, the space has no
owner there, and an administrator can give it away as described above. An administrator
cannot give your space to someone else through an import, or by changing an account in the
file. The exception is a sign-on provider that they control: with it they can sign on as
you (see [Who can read your space](#who-can-read-your-space)). A backup in which someone
changed your password or email address is refused as a whole.
An older backup brings the space back as it was then, also for people whom you have removed
since: check **Sharing and settings** after a restore.
You get a notification that says who restored your space. It cannot be switched off.

A backup does not contain the notifications about who opened your space, nor names on
hold. On a new instance these start empty. The audit log is not in it either.

## In the API

`GET /spaces` lists the spaces of others that you can read. `shared_with=me` leaves out
those that you can read only because everyone can, and `own=true` adds your own. For its
pages, use the same endpoints as for a project, with the id of the space, `~<name>` or, for
your own, `~me` in place of the project key: `GET /projects/~me/pages`. An API token needs
the grant `spaces.include` for all of this. Without it, spaces are missing from the lists and
are "not found", as are their files, exports and the jobs that make these. Creating or
exporting one is refused (403).

## Names

Usernames and names of spaces share one namespace, ignoring case. A name that is given
up is held for 90 days: only the person who had it can take it back. One person can
have five names on hold. Some names (`admin`, `support`, `system` and others) are not
allowed for spaces. Accounts can use them, but then need another name for their space.

If someone else is just taking or giving up a name, or an import adds an account with
it, you get `409` (`name_busy`) after half a second. Try again in a few minutes.

`GET /me/space/name?name=...` says whether you could have a name, and nothing else.

**What others can find out.** Someone who tries a name learns whether it is taken, but
not by what. For a private space the answers are the same as for one that does not exist,
after the same number of database queries. A tiny difference in time remains (about 0.2 ms
when we measured it), which someone who is signed on can notice with some dozens of requests.

## For administrators

**Administration > Spaces** is the screen for all of this; the switch is in
**Administration > Settings**. In the API:

- `GET /admin/spaces` lists the spaces with their names and owners, not how they are
  shared. For an API token without `spaces.include` the list is empty, and entries about
  spaces are left out of the audit log: see [below](#api-tokens-of-administrators).
- `POST /admin/spaces/{id}/access` with a `reason` opens one for an hour. Only an
  administrator who is signed on can do this: no API token, and not the master admin API key.
- `POST /admin/spaces/{id}/owner` with a `user_id` gives away the space of someone who
  left (409 `owner_recently_active` before the 7 days are over; `can_reassign` in the
  list says whether it is possible). The new owner must not have a space. It stays
  shared as it was. If it was called like its former owner, it is renamed after the
  new one.

**Switching them off.** With the setting `personal_spaces_enabled` off, nobody can
create, change, give away or open a space, except that owners can still read their own.
Nothing is deleted, also not from the trash. Switch it on again, and everything is back.

**In the audit log** every entry about a space names its owner at that time
(`space_owner`). It shows

- that a space was created, renamed (not from what to what), or made readable for
  everyone or private again;
- whom it is shared with, and as what;
- that its owner exported it or downloaded the export, and that an import brought it back;
- who opened it and why (with email addresses removed), and who gave it to whom.

What happens to the pages in a space is not in it: not when one is written, moved within
the space, put in the trash or deleted. A page that moves between a space and a project
leaves an entry in the log of the project, which says that it went to or came from "a personal
space", but not whose.

**Finding an email address** (`POST /admin/pi/find`, see
[Personal data at rest](operations.md#personal-data-at-rest)) also searches the pages in
personal spaces, because an address must be erased everywhere. It gives the short id of
such a page, but not its title, or whose space it is in. The audit log does not
name the page either. The exception is a page that was ever in a project: the entries of
that project have its id.

### API tokens of administrators

A token without `spaces.include` is not shown that anyone has a space. So `GET /admin/audit`,
its export and its filter values leave out every entry about a space, also those of pages that
moved between a space and a project, and `POST /admin/pi/find` leaves out what is written in
spaces. Because something may be missing, these answers always say
`"personal_spaces_included": false` for such a token, whether there is anything or not. An export
says it in the file: as the first line of NDJSON, or as a column in CSV. Someone who is signed on, a
token with `spaces.include` and the master admin API key get everything, and `true`. What they
exported is not shown to other tokens, because a filter can name a space.

Exports of a space are left out of the list of jobs for such a token, and of every number about jobs
(`/admin/jobs/stats`, `/admin/system` and its health checks): how many there are, how long the oldest
waits, how many failed. A job of its own that waits only for such an export says nothing about what it
waits for, like one that waits for a free worker. So if a queue does not move and the numbers do not
say why, sign on, or look at the metrics, which count all jobs and have no names.

Why an import, or an export of the whole instance, failed is not shown to such a token at all, whatever
the reason was, because it could be about a space. If an archive cannot be imported because of a
space in it, the plan says only that there is an error that the token is not shown. Whoever has
the archive can guess what that means.

It can still export and
import an instance, with the spaces in the archive, but the plan and the result do not say
whether there are any: they have `"personal_spaces_included": false` instead. It cannot
import the archive of one space (403). In the job of someone else's export, nobody is told
which space it is.

The ids of the entries are consecutive, so a gap tells such a token that something is missing at
about that time: often an entry about a space, though a change that failed leaves a gap too. It is
not told what or whose.

**Do not rely on such a token to find all places of an address.** `POST /admin/pi/erase` erases an
address everywhere, also in personal spaces, whatever the token. For a token without
`spaces.include` its numbers leave spaces out. The answer always says
`"personal_spaces_erased": true`, and for such a token `"personal_spaces_counted": false`, whether
there was anything in a space or not. The audit log keeps all numbers: those of personal spaces are
under `in_personal_spaces` in the entry, which such a token is not shown.

**Resetting a password opens a space.** Any token with the scope `admin` can reset the password
of the owner. Whoever has the token can then sign on as the owner and read the space. The
owner is signed out by that and has to ask for a new password, and the audit log has an entry,
but no notice says that their space was opened.
