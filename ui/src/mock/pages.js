// SPDX-License-Identifier: MPL-2.0

// The pages of the mock API. Everybody has the caller's role in a project
// (`my_role`), as in the rest of the mock.
import { plainText } from '../lib/markdownText.js';
import { baseOf, buildPath, freeSlug, MAX_DEPTH, shortIdIn, slugify } from '../lib/pages/paths.js';
import { buildTree, lineOf, subtreeOf, tooDeep } from '../lib/pages/tree.js';
import { id as newId, userRef } from './db.js';

const LETTERS = '23456789abcdefghjkmnpqrstuvwxyz';
const DAY = 864e5;

function shortId() {
  const pick = (from) => from[Math.floor(Math.random() * from.length)];
  // At least one digit, so it can never be taken for a word.
  return Array.from({ length: 7 }, () => pick(LETTERS)).join('') + pick(LETTERS.slice(0, 8));
}

/** A new page, last below its parent. `pages` is the list it is added to. */
export function addPage(pages, { project, parent = null, title, body = '', author, at = new Date().toISOString() }) {
  const siblings = pages.filter((p) => p.project_id === project.id && p.parent_id === parent && !p.deleted_at);
  let short = shortId();
  while (pages.some((p) => p.short_id === short)) short = shortId();
  const page = {
    id: newId(), short_id: short, project_id: project.id, parent_id: parent, title, slug: freeSlug(slugify(title), new Set(siblings.map((p) => p.slug))), rank: '',
    body, version: 1, created_by: author, updated_by: author, created_at: at, updated_at: at, deleted_at: null, deleted_by: null, trashed_with: null,
    versions: [{ version: 1, title, body, author, created_at: at }],
  };
  pages.push(page);
  rankAll([...siblings.sort(byRank), page]);
  return page;
}
const byRank = (a, b) => (a.rank < b.rank ? -1 : 1);
const rankAll = (list) => list.forEach((p, i) => (p.rank = `i${String(i).padStart(6, '0')}`));

/** The first pages of a project of documentation. */
export function seedPages(project, [ada, grace], at) {
  const pages = [];
  const add = (title, body, parent, author = ada) => addPage(pages, { project, parent: parent?.id, title, body, author, at });
  const guide = add('Getting started', 'Everything a new teammate needs in the first week.\n\n## Accounts\n\nSign on with your company account. Ask in the team channel if something is missing.\n\n## Tools\n\n- An editor you like\n- A container runtime\n- A second pair of eyes\n\n## First change\n\nPick a small issue, open a branch, and ask for a review early.');
  add('Set up your machine', '## Before you start\n\nYou need a container runtime and about ten minutes.\n\n```sh\ngit clone <repository>\ncargo run\n```\n\n## Check that it works\n\nOpen the address it prints and sign on.', guide);
  add('How we review', 'Be kind, be specific, and say what you would do instead.', guide, grace);
  const handbook = add('Handbook', '', null, grace);
  add('Meetings', '| Meeting | When | Who |\n| --- | --- | --- |\n| Planning | Monday | Everyone |\n| Demo | Friday | Everyone |', handbook);
  add('Glossary', '**Page**: a text that belongs to a project.\n\n**Trash**: where deleted pages wait for 30 days.');
  return pages;
}

/** @param {{ Problem: any, invalid: (errors: any) => Error, notFound: () => Error, findProject: (db: any, key: string) => any, publish: (topic: string, kind: string, data: any) => void }} server */
export function pageRoutes({ Problem, invalid, notFound, findProject, publish }) {
  const ROLES = ['viewer', 'member', 'admin'];
  const allow = (project, role) => {
    if (!project.pages_enabled) throw new Problem(404, 'Not Found', 'pages are switched off in this project', undefined, { type: 'pages_disabled' });
    if (ROLES.indexOf(project.my_role) < ROLES.indexOf(role)) throw new Problem(403, 'Forbidden', `this action requires the ${role} role in the project`);
    return project;
  };
  const live = (db, project) => db.pages.filter((p) => p.project_id === project.id && !p.deleted_at);
  const treeOf = (db, project) => buildTree(live(db, project));
  const projectOf = (db, page) => findProject(db, page.project_id);

  /** The page of a request, if the caller has this role. A trashed one is only there for members. */
  function open(db, ident, role = 'viewer', { trashed = false } = {}) {
    const page = db.pages.find((p) => p.id === ident || p.short_id === ident);
    if (!page) throw notFound();
    const project = allow(projectOf(db, page), role);
    if (page.deleted_at && project.my_role === 'viewer') throw notFound();
    if (page.deleted_at && !trashed) throw new Problem(409, 'Conflict', 'the page is in the trash', undefined, { type: 'conflict' });
    return page;
  }

  function view(db, page) {
    const { body, version, parent_id, slug, created_by, updated_by, created_at, updated_at, deleted_at } = page;
    return { ...card(db, page), parent_id, slug, body, version, created_by, updated_by, created_at, updated_at, deleted_at, my_role: projectOf(db, page).my_role };
  }

  /** A page as other screens show it (the server's PageCard). */
  function card(db, page) {
    const project = projectOf(db, page);
    const ancestors = [];
    for (let up = page.parent_id; up; ) {
      const p = db.pages.find((x) => x.id === up);
      if (!p) break;
      ancestors.unshift({ id: p.id, short_id: p.short_id, title: p.title, slug: p.slug });
      up = p.parent_id;
    }
    const { id, short_id, title, slug } = page;
    const home = { project: { id: project.id, key: project.key, name: project.name, kind: project.kind ?? 'team' }, space: project.space ? { name: project.name, owner: project.space.owner } : null };
    const path = buildPath(baseOf(home), [...ancestors.map((a) => a.slug), slug], short_id);
    return { id, short_id, title, path, ...home, ancestors };
  }

  const tell = (user, page, kind, data, project_id = page.project_id) => publish(`project:${project_id}`, kind, { page_id: page.id, project_id, actor_id: user.id, ...data });

  const cleanTitle = (title) => {
    const clean = String(title ?? '').trim();
    if (!clean) throw invalid({ title: ['is required'] });
    if ([...clean].length > 255) throw invalid({ title: ['must be at most 255 characters'] });
    return clean;
  };
  const siblingsOf = (db, page) => live(db, projectOf(db, page)).filter((p) => p.parent_id === page.parent_id && p.id !== page.id);
  const nameIn = (db, page) => (page.slug = freeSlug(slugify(page.title), new Set(siblingsOf(db, page).map((p) => p.slug))));

  /** Put a page before or after a sibling, or last. */
  function place(db, user, page, { before_id, after_id }) {
    const list = siblingsOf(db, page).sort(byRank);
    const next = before_id ?? after_id;
    const at = list.findIndex((p) => p.id === next);
    if (next && at < 0) throw invalid({ [before_id ? 'before_id' : 'after_id']: ['is not a page in that place'] });
    list.splice(!next ? list.length : before_id ? at : at + 1, 0, page);
    rankAll(list);
    tell(user, page, 'page.reranked', { parent_id: page.parent_id, ranks: list.map(({ id, rank }) => ({ id, rank })) });
  }

  function change(db, user, page, { title = page.title, body = page.body }) {
    const fields = [title !== page.title && 'title', body !== page.body && 'body'].filter(Boolean);
    if (fields.length) {
      const at = new Date().toISOString();
      Object.assign(page, { title, body, version: page.version + 1, updated_by: userRef(user), updated_at: at });
      page.versions.push({ version: page.version, title, body, author: page.updated_by, created_at: at });
      if (fields.includes('title')) nameIn(db, page);
      tell(user, page, 'page.updated', { version: page.version, fields });
    }
    return view(db, page);
  }
  const versionOf = (page, version) => page.versions.find((v) => v.version === Number(version)) ?? (() => { throw notFound(); })();
  const listed = ({ body: _b, ...v }) => v;
  /** Every page the caller can open, last changed first. */
  const readable = (db) => db.pages.filter((p) => !p.deleted_at && projectOf(db, p).pages_enabled).sort((a, b) => (a.updated_at < b.updated_at ? 1 : -1));
  const mentions = (page, link) => page.body.split(/[^\w/-]+/).some((word) => word === link);
  const onePage = (items) => ({ items, next_cursor: null });

  /** The pages with every word of `q`: in the title, or beginning a word of the title or the text. */
  function find(db, q) {
    if (q.length < 3) return [];
    const words = q.toLowerCase().split(/\s+/);
    const inside = (text) => words.every((w) => text.toLowerCase().includes(w));
    const begins = (text) => words.every((w) => ` ${text.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, ' ')}`.includes(` ${w.replace(/[^\p{L}\p{N}]+/gu, ' ').trim()}`));
    const hit = (p, matched, score) => ({ page: card(db, p), matched, snippet: matched === 'body' ? excerpt(p.body, words[0]) : null, score });
    return readable(db)
      .map((p) => (p.short_id === q ? hit(p, 'id', 100) : inside(p.title) ? hit(p, 'title', 4) : begins(`${p.title} ${p.body}`) ? hit(p, 'body', 0.5) : null))
      .filter(Boolean)
      .sort((a, b) => b.score - a.score);
  }
  /** Plain text, as the server gives it (which reads the marks better). */
  function excerpt(body, word) {
    const line = plainText(body.replace(/^[\t ]*(?:#{1,6}|[-*+]|\d{1,9}[.)]|>)[\t ]+/gm, ''));
    const at = Math.max(0, line.toLowerCase().indexOf(word) - 60);
    return `${at ? '…' : ''}${line.slice(at, at + 240)}${at + 240 < line.length ? '…' : ''}`;
  }
  const route = (method, path, op, summary, handler, more = {}) => ({ method, path, tag: 'pages', op, summary, handler, ...more });

  return [
    route('GET', '/projects/{key}/pages', 'listPages', 'The page tree of a project, without the texts.', ({ db, params }) =>
      live(db, allow(findProject(db, params.key), 'viewer')).map(({ id, short_id, parent_id, title, slug, rank, updated_at }) => ({ id, short_id, parent_id, title, slug, rank, updated_at }))),
    route('POST', '/projects/{key}/pages', 'createPage', 'Write a new page. Members only.', ({ db, user, params, body }) => {
      const project = allow(findProject(db, params.key), 'member');
      const title = cleanTitle(body.title);
      const parent = body.parent_id ?? null;
      const tree = treeOf(db, project);
      if (parent && !tree.byId.has(parent)) throw invalid({ parent_id: ['no such page'] });
      if (parent && lineOf(tree, parent).length + 1 >= MAX_DEPTH) throw invalid({ parent_id: ['is too deep'] });
      const page = addPage(db.pages, { project, parent, title, body: body.body ?? '', author: userRef(user) });
      tell(user, page, 'page.created', { parent_id: parent, rank: page.rank, version: 1 });
      if (body.before_id || body.after_id) place(db, user, page, body);
      return view(db, page);
    }, { status: 201 }),
    route('GET', '/projects/{key}/pages/trash', 'listTrashedPages', 'Pages in the trash. Members only.', ({ db, params }) => {
      const project = allow(findProject(db, params.key), 'member');
      const items = db.pages.filter((p) => p.project_id === project.id && p.trashed_with === p.id).sort((a, b) => (a.deleted_at < b.deleted_at ? 1 : -1));
      return {
        items: items.map(({ id, short_id, title, parent_id, deleted_at, deleted_by }) => ({
          id, short_id, title, parent_id, deleted_at, deleted_by,
          pages: db.pages.filter((p) => p.trashed_with === id).length,
          purge_at: new Date(Date.parse(deleted_at) + 30 * DAY).toISOString(),
        })),
        next_cursor: null,
      };
    }),
    // Before `/pages/{page}`, which would match it as well.
    route('GET', '/pages/resolve', 'resolvePage', 'The page at an address, also an old one.', ({ db, query }) => view(db, open(db, shortIdIn(query.path ?? ''), 'viewer', { trashed: true })), { query: ['path'] }),
    route('GET', '/pages/{page}', 'getPage', 'A page by id or short id.', ({ db, params }) => view(db, open(db, params.page, 'viewer', { trashed: true }))),
    route('PATCH', '/pages/{page}', 'updatePage', 'Change the title or the text. Members only.', ({ db, user, params, body }) => {
      const page = open(db, params.page, 'member');
      if (body.version !== page.version) throw new Problem(409, 'Conflict', 'the page was changed since you opened it', undefined, { type: 'conflict', current: view(db, page) });
      return change(db, user, page, { ...(body.title === undefined ? {} : { title: cleanTitle(body.title) }), ...(body.body === undefined ? {} : { body: body.body }) });
    }),
    route('POST', '/pages/{page}/move', 'movePage', 'Move a page with everything below it.', ({ db, user, params, body }) => {
      const page = open(db, params.page, 'member');
      const from = projectOf(db, page);
      if (body.project) allow(from, 'admin');
      const to = body.project ? allow(findProject(db, body.project), 'member') : from;
      const parent = body.parent_id === undefined ? (to === from ? page.parent_id : null) : body.parent_id;
      const tree = treeOf(db, from);
      const moving = subtreeOf(tree, page.id);
      if (moving.has(parent)) throw invalid({ parent_id: ['a page cannot be below itself'] });
      const target = treeOf(db, to);
      if (parent && !target.byId.has(parent)) throw invalid({ parent_id: ['no such page'] });
      if (to === from && tooDeep(tree, page.id, parent)) throw invalid({ parent_id: ['is too deep'] });
      const fields = [to !== from && 'project', parent !== page.parent_id && 'parent_id', 'rank'].filter(Boolean);
      db.pages.forEach((p) => moving.has(p.id) && (p.project_id = to.id));
      page.parent_id = parent;
      nameIn(db, page);
      place(db, user, page, body);
      if (to !== from) tell(user, page, 'page.moved', { fields: ['project'] }, from.id);
      tell(user, page, 'page.moved', { parent_id: parent, rank: page.rank, fields });
      return view(db, page);
    }),
    route('DELETE', '/pages/{page}', 'deletePage', 'Move a page to the trash, or delete a trashed one for good.', ({ db, user, params, query }) => {
      if (query.permanent === 'true') {
        const page = open(db, params.page, 'admin', { trashed: true });
        if (!page.deleted_at) throw new Problem(409, 'Conflict', 'the page is not in the trash', undefined, { type: 'conflict' });
        const gone = db.pages.filter((p) => p.trashed_with === page.id).length;
        db.pages = db.pages.filter((p) => p.trashed_with !== page.id);
        tell(user, page, 'page.deleted', { pages: gone, permanent: true });
        return;
      }
      const page = open(db, params.page, 'member');
      const below = subtreeOf(treeOf(db, projectOf(db, page)), page.id);
      const at = new Date().toISOString();
      db.pages.forEach((p) => below.has(p.id) && Object.assign(p, { deleted_at: at, deleted_by: userRef(user), trashed_with: page.id }));
      tell(user, page, 'page.deleted', { pages: below.size, permanent: false });
    }, { status: 204, query: ['permanent'] }),
    route('POST', '/pages/{page}/restore', 'restorePage', 'Take a page out of the trash.', ({ db, user, params }) => {
      const page = open(db, params.page, 'member', { trashed: true });
      const back = db.pages.filter((p) => page.deleted_at && p.trashed_with === page.id);
      back.forEach((p) => Object.assign(p, { deleted_at: null, deleted_by: null, trashed_with: null }));
      // Its old place may be gone: then it comes back at the top level.
      if (page.parent_id && !treeOf(db, projectOf(db, page)).byId.has(page.parent_id)) page.parent_id = null;
      nameIn(db, page);
      if (back.length) tell(user, page, 'page.restored', { parent_id: page.parent_id, pages: back.length });
      return view(db, page);
    }),
    // The mock has no tickets: only pages mention pages, and no ticket is found.
    route('GET', '/pages/{page}/backlinks', 'listPageBacklinks', 'What mentions a page.', ({ db, params }) => {
      const target = open(db, params.page, 'viewer', { trashed: true });
      const from = readable(db).filter((p) => p.id !== target.id && mentions(p, `/p/${target.short_id}`));
      return onePage(from.map((p) => ({ kind: 'page', page: card(db, p), updated_at: p.updated_at })));
    }, { query: ['limit', 'cursor'] }),
    route('GET', '/issues/{issue_key}/pages', 'listIssuePages', 'The pages that mention an issue.', ({ db, params }) =>
      onePage(readable(db).filter((p) => mentions(p, params.issue_key)).map((p) => card(db, p))), { tag: 'issues', query: ['limit', 'cursor'] }),
    route('GET', '/references', 'resolveReferences', 'Look up many issue keys and page ids at once.', ({ db, query }) => {
      const ids = (query.pages ?? '').split(',');
      return { issues: [], pages: readable(db).filter((p) => ids.includes(p.short_id)).map((p) => card(db, p)) };
    }, { tag: 'search', query: ['issues', 'pages'] }),
    route('GET', '/search', 'quickSearch', 'Quick search: issues, projects and, if asked for, pages.', ({ db, query }) => {
      const q = (query.q ?? '').trim();
      const kinds = (query.kinds ?? 'issues,projects').split(',');
      const pages = kinds.includes('pages') ? find(db, q).slice(0, Number(query.limit) || 10) : [];
      return { query: q, issues: [], projects: [], pages, pages_incomplete: false };
    }, { tag: 'search', query: ['q', 'limit', 'kinds'] }),
    route('GET', '/search/recent', 'recentIssues', 'Issues and pages you viewed recently.', ({ db, user }) => {
      const pages = (db.recentPages?.[user.id] ?? []).map((id) => readable(db).find((p) => p.id === id)).filter(Boolean);
      return { items: [], pages: pages.map((p) => card(db, p)), order: pages.map((p) => p.id) };
    }, { tag: 'search', query: ['limit'] }),
    route('POST', '/search/recent', 'recordRecentIssue', 'Record that you viewed an issue or a page.', ({ db, user, body }) => {
      if (!body.issue === !body.page) throw invalid({ issue: ['give either issue or page'] });
      if (!body.page) throw notFound();
      const page = open(db, body.page);
      const mine = db.recentPages?.[user.id] ?? [];
      db.recentPages = { ...db.recentPages, [user.id]: [page.id, ...mine.filter((id) => id !== page.id)].slice(0, 20) };
    }, { status: 204, tag: 'search' }),
    route('GET', '/pages/{page}/versions', 'listPageVersions', 'The versions of a page, newest first.', ({ db, params }) => ({ items: open(db, params.page, 'viewer', { trashed: true }).versions.map(listed).reverse(), next_cursor: null }), { query: ['limit', 'cursor'] }),
    route('GET', '/pages/{page}/versions/{version}', 'getPageVersion', 'One version with its text.', ({ db, params }) => versionOf(open(db, params.page, 'viewer', { trashed: true }), params.version)),
    route('POST', '/pages/{page}/versions/{version}/restore', 'restorePageVersion', 'Make an old version the current one, as a new version.', ({ db, user, params }) => {
      const page = open(db, params.page, 'member');
      const { title, body } = versionOf(page, params.version);
      return change(db, user, page, { title, body });
    }),
  ];
}
