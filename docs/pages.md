# Pages

Pages are the documents of a project: guides, decisions, meeting notes. They form a
tree, are written in Markdown, and keep every version. This page is for everyone who
writes or reads them, and for administrators who want to know what is kept. A person can
also have pages of their own, in a [personal project](personal-projects.md), where all of
this works in the same way.

## Who can do what

| Role in the project | Pages |
|---|---|
| Viewer | read pages and their history |
| Member | also write, move, put in the trash and restore |
| Admin | also delete for good, move to another project, and [turn pages off](#issues-pages-or-both) |

Someone who cannot see a project cannot see its pages either: a link to one looks like a
link to nothing. An archived project can only be read.

## Addresses and links

A page has an address with its name, such as
`/projects/OXI/pages/guides/install-k7m2qx9a`. The last part is its short id, which never
changes, so an old link still works after the page was renamed or moved. **Copy permanent
link** gives the short form, `/p/k7m2qx9a`.

In the text of a page, an issue or a comment, `[Install](/p/k7m2qx9a)` links to a page, and
an issue key such as `OXI-42` links to that issue. The page or issue at the other end lists
what links to it, but only as far as the reader may see it.

People you `@mention` in a page are notified the first time they are mentioned there, if
they can read it.

## Finding a page

The command palette (`Ctrl/⌘-K`) finds pages by the beginning of the words in their title
and text, in every project you can see, also personal ones. If looking through the texts takes too long, it
shows what it found by title and says so. An email address is found only by typing all of
it. [OQL](oql.md) searches issues, not pages.

## Versions

Each save of a title or text is a version. **History** shows them, compares them, and
restores one by saving it again as the newest. All versions of the last 30 days are kept,
and the newest 1,000 of a page however old they are.

If someone else saved the page while you were editing, nothing is overwritten: you see
both texts and decide.

## Images and files

Members add files with **Add images or files** in the editor, or by dropping or pasting them
there. The text then has a link to the file. An image is shown in the page, anything else as a
card with its name and size that downloads it.

- **Who can open a file:** everyone who can read a page, issue or comment that links to it, also
  one in an old version of a page. A link in a text does not give anyone access to a file that
  the writer cannot open. Whoever cannot open it sees **Not available** in its place, as for a file
  that was deleted.
- **How long it is kept:** as long as a text or a version of a page links to it, and 30 days more.
  Until then its uploader finds it under **Files** in their personal settings.
- **How much fits:** 25 MiB for a file and 5 GiB for all files of a project, unless your
  administrator [set other limits](operations.md#attachments). One person can upload 4 files at a
  time; the others wait.
- **Many people opening files at once** take turns. A connection that takes a file very slowly can
  be cut off while others wait. Browsers and download programs can go on where it stopped.

**Previews.** To show a file in the page and not only its card, select the card in the editor and press
**Preview** in the bar that appears at it. Press it again to go back to the card.

PDF files, and Word and PowerPoint files (`.docx`, `.pptx`) and OpenDocument texts and
presentations if your administrator [set up a converter](operations.md#office-previews), have a
preview as PDF, for exactly those who can open the file. Spreadsheets and older formats such as
`.doc` need [another setting](operations.md#office-previews) as well. Programs get the preview from
`GET /attachments/{id}/preview`, which says whether there is one and where. An office document is
converted when somebody asks for that the first time (`POST` to the same address), which takes a few
seconds. The preview says if something of the document is missing in it.

## The trash

A page goes to the trash together with the pages below it. Members can restore it for 30
days; then it is deleted for good, with its history. Viewers do not see the trash.

## Issues, pages or both

A project has issues, pages or both, and at least one of them. A project admin turns them
on and off under **Issues and pages** in the project settings (`tickets_enabled` and
`pages_enabled` in the API). What is off is hidden from everyone, in lists, searches and
notifications too, and kept as it is: turn it on again and everything is back.

Pages can also be [public](public-access.md): then people read them without signing on.

## Limits

| What | Limit |
|---|---|
| Title | 255 characters |
| Text of one page | 200,000 characters |
| Levels in the tree | 20 |
| Pages in a project | 10,000, trash included |
| Texts of a project's pages | 2 GiB, versions and trash included |

## Export

The [export of a project](data-ownership.md#one-project-or-several-together) contains its
pages with all versions, the trash, and the files they use, also while pages are turned off.
An import keeps the links between pages, also when the pages get new ids.

## For scripts and agents

The endpoints are in the API document (`/api/v1/openapi.json`) under `pages`. An edit sends
the `version` it started from, and gets `409` with the page as it is now if there is a newer
one. AI agents work with pages through [MCP](mcp.md).
