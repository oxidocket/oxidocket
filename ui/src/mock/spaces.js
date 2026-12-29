// SPDX-License-Identifier: MPL-2.0

// The personal spaces of the mock API. For the pages in it, a space is one more project.
import { suggestions } from '../spaces/words.js';
import { id as newId, userRef } from './db.js';

const HOUR = 36e5;
const DAY = 24 * HOUR;
const RESERVED = ['admin', 'support', 'system'];

const roleIn = (s, user) => (s.owner?.id === user ? 'admin' : (s.members.find((m) => m.user_id === user)?.role ?? null));
const openedUntil = (s, user) => (Date.parse(s.opened?.[user]) > Date.now() ? s.opened[user] : null);

/** A space as the pages see it: a project with the caller's role in it. */
export function spaceAsProject(db, id) {
  const s = db.spaces.find((x) => x.id === id);
  const role = s && (roleIn(s, db.currentUser) ?? (s.visibility === 'internal' || openedUntil(s, db.currentUser) ? 'viewer' : null));
  return role ? { id: s.id, key: null, name: s.name, kind: 'personal', pages_enabled: true, my_role: db.settings.personal_spaces_enabled ? role : 'viewer', space: s } : null;
}

/** The first spaces: one of grace, shared with ada, and one of linus that everyone can read. */
export function seedSpaces([ada, grace, linus], at) {
  const space = (owner, more) => ({ id: newId(), name: owner.username, owner, visibility: 'private', members: [], opened: {}, created_at: at, updated_at: at, ...more });
  return [space(grace, { members: [{ user_id: ada.id, role: 'member' }] }), space(linus, { visibility: 'internal' })];
}

/** @param {{ Problem: any, invalid: (errors: any) => Error, notFound: () => Error, adminOnly: (user: any) => void, publish: (topic: string, kind: string, data: any) => void }} server */
export function spaceRoutes({ Problem, invalid, notFound, adminOnly, publish }) {
  const conflict = (type, detail) => new Problem(409, 'Conflict', detail, undefined, { type });
  const ownOf = (db, user) => db.spaces.find((s) => s.owner?.id === user.id);
  const mustBeOn = (db) => {
    if (!db.settings.personal_spaces_enabled) throw conflict('personal_spaces_off', 'personal projects are switched off');
  };
  const view = (db, user, s) => {
    const { id, name, owner, visibility, created_at, updated_at } = s;
    const opened = roleIn(s, user.id) || visibility === 'internal' ? null : openedUntil(s, user.id);
    return {
      id, name, owner, visibility, created_at, updated_at,
      my_role: spaceAsProject(db, id)?.my_role ?? null,
      shared_with_me: s.members.some((m) => m.user_id === user.id),
      read_only: db.settings.personal_spaces_enabled ? (owner ? null : 'no_owner') : 'switched_off',
      access_expires_at: opened,
    };
  };
  const listed = (db, user, s) => {
    const account = db.users.find((u) => u.id === s.owner?.id);
    const since = account?.is_active === false ? account.deactivated_at : null;
    const { id, name, owner, created_at } = s;
    return {
      id, name, owner, created_at, owner_is_active: account?.is_active ?? false, owner_deactivated_at: since,
      can_reassign: !account || (!!since && Date.parse(since) < Date.now() - 7 * DAY),
      my_role: spaceAsProject(db, id)?.my_role ?? null, access_expires_at: openedUntil(s, user.id),
    };
  };
  const matches = (s, q = '') => [s.name, s.owner?.username, s.owner?.display_name].some((t) => t?.toLowerCase().includes(q.trim().toLowerCase()));
  const page = (items) => ({ items, next_cursor: null });

  const wellFormed = (name) => {
    if (!/^[\w.-]{2,64}$/.test(name)) throw invalid({ name: ['must be 2 to 64 letters, digits, dots, dashes or underscores'] });
    return name.toLowerCase();
  };
  const available = (db, user, name) => {
    const wanted = wellFormed(name);
    const elsewhere = [...db.spaces.filter((s) => s.owner?.id !== user.id).map((s) => s.name), ...db.users.filter((u) => u.id !== user.id).map((u) => u.username)];
    return !RESERVED.includes(wanted) && !elsewhere.some((n) => n.toLowerCase() === wanted);
  };
  const named = (db, user, name) => {
    if (!available(db, user, name)) throw invalid({ name: ['is already taken'] });
    return name;
  };
  const tell = (s) => [s.owner?.id, ...s.members.map((m) => m.user_id)].forEach((to) => to && publish(`user:${to}`, 'space.updated', { space_id: s.id }));

  /** A space whose member list this is about: only its owner has one. */
  const shared = (db, user, id) => {
    const s = db.spaces.find((x) => x.id === id);
    if (s && s.owner?.id !== user.id) throw new Problem(403, 'Forbidden', 'only the owner sees whom a personal project is shared with');
    return s;
  };
  const memberOf = (db, m) => ({ user: userRef(db.users.find((u) => u.id === m.user_id)), role: m.role });
  const byId = (db, id) => db.spaces.find((s) => s.id === id) ?? (() => { throw notFound(); })();
  const route = (method, path, op, summary, handler, more = {}) => ({ method, path, tag: path.startsWith('/admin') ? 'admin' : 'personal-projects', op, summary, handler, ...more });

  return {
    /** The member list of a space, or nothing if this is a project. */
    membersOf: (db, user, id) => shared(db, user, id)?.members.map((m) => memberOf(db, m)),
    routes: [
      route('GET', '/me/space', 'getMySpace', 'Your personal project.', ({ db, user }) => view(db, user, ownOf(db, user) ?? (() => { throw notFound(); })())),
      route('POST', '/me/space', 'createMySpace', 'Create your personal project.', ({ db, user, body }) => {
        mustBeOn(db);
        if (ownOf(db, user)) throw conflict('space_exists', 'you have a personal project already');
        const at = new Date().toISOString();
        const s = { id: newId(), name: named(db, user, body.name ?? user.username), owner: userRef(user), visibility: body.visibility ?? 'private', members: [], opened: {}, created_at: at, updated_at: at };
        db.spaces.push(s);
        return view(db, user, s);
      }, { status: 201 }),
      route('PATCH', '/me/space', 'updateMySpace', 'Rename your personal project, or change who can read it.', ({ db, user, body }) => {
        mustBeOn(db);
        const s = ownOf(db, user);
        if (!s) throw notFound();
        if (body.name !== undefined) s.name = named(db, user, body.name);
        if (body.visibility) s.visibility = body.visibility;
        tell(s);
        return view(db, user, s);
      }),
      route('GET', '/me/space/name', 'checkSpaceName', 'Whether a name is available for your personal project.', ({ db, user, query }) => ({ available: available(db, user, query.name ?? '') }), { query: ['name'] }),
      route('GET', '/spaces', 'listSpaces', 'The personal projects you can read.', ({ db, user, query }) =>
        page(db.spaces.filter((s) => {
          if (!matches(s, query.q)) return false;
          if (s.owner?.id === user.id) return query.own === 'true';
          return s.members.some((m) => m.user_id === user.id) || (query.shared_with !== 'me' && s.visibility === 'internal');
        }).map((s) => view(db, user, s))), { query: ['q', 'shared_with', 'own', 'limit', 'cursor'] }),
      route('GET', '/spaces/{name}', 'getSpace', 'A personal project by its name.', ({ db, user, params }) => {
        const s = db.spaces.find((x) => x.name.toLowerCase() === params.name.toLowerCase());
        if (!s || !spaceAsProject(db, s.id)) throw notFound();
        return view(db, user, s);
      }),
      route('POST', '/projects/{key}/members', 'addProjectMember', 'Share your personal project with someone. (The mock does this only for these.)', ({ db, user, params, body }) => {
        const s = shared(db, user, params.key) ?? (() => { throw notFound(); })();
        const m = { user_id: body.user_id, role: body.role };
        s.members = [...s.members.filter((x) => x.user_id !== m.user_id), m];
        tell(s);
        return memberOf(db, m);
      }, { status: 201 }),
      route('PATCH', '/projects/{key}/members/{user}', 'updateProjectMember', 'Change what someone can do in your personal project.', ({ db, user, params, body }) => {
        const m = shared(db, user, params.key)?.members.find((x) => x.user_id === params.user);
        if (!m) throw notFound();
        m.role = body.role;
        tell(byId(db, params.key));
        return memberOf(db, m);
      }),
      route('DELETE', '/projects/{key}/members/{user}', 'removeProjectMember', 'Stop sharing your personal project with someone, or leave one.', ({ db, user, params }) => {
        const s = params.user === user.id ? byId(db, params.key) : shared(db, user, params.key);
        if (!s?.members.some((m) => m.user_id === params.user)) throw notFound();
        tell(s);
        s.members = s.members.filter((m) => m.user_id !== params.user);
      }, { status: 204 }),
      route('GET', '/admin/spaces', 'listAllSpaces', 'Every personal project. Administrators only.', ({ db, user, query }) => (adminOnly(user), page(db.spaces.filter((s) => matches(s, query.q)).map((s) => listed(db, user, s)))), { query: ['q', 'limit', 'cursor'] }),
      route('POST', '/admin/spaces/{id}/access', 'openSpace', 'Read a personal project for an hour. Its owner is told.', ({ db, user, params, body }) => {
        adminOnly(user);
        mustBeOn(db);
        const s = byId(db, params.id);
        if (!body.reason?.trim()) throw invalid({ reason: ['is required'] });
        if (spaceAsProject(db, s.id)) throw conflict('space_open', 'you can read this personal project already');
        s.opened = { ...s.opened, [user.id]: new Date(Date.now() + HOUR).toISOString() };
        return view(db, user, s);
      }, { status: 201 }),
      route('POST', '/admin/spaces/{id}/owner', 'reassignSpace', 'Give the personal project of someone who left to someone else.', ({ db, user, params, body }) => {
        adminOnly(user);
        mustBeOn(db);
        const s = byId(db, params.id);
        if (!listed(db, user, s).can_reassign) throw conflict('owner_recently_active', 'the owner is active, or was within the last 7 days');
        const heir = db.users.find((u) => u.id === body.user_id && u.is_active);
        if (!heir) throw invalid({ user_id: ['is not an active user'] });
        if (ownOf(db, heir)) throw invalid({ user_id: ['has a personal project already'] });
        const name = suggestions(heir.username).find((n) => available(db, heir, n)) ?? s.name;
        Object.assign(s, { owner: userRef(heir), name, members: s.members.filter((m) => m.user_id !== heir.id), opened: {} });
        return listed(db, user, s);
      }),
    ],
  };
}
