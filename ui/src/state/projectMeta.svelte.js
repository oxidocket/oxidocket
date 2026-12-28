// SPDX-License-Identifier: MPL-2.0

// Everything about a project that issue screens need besides the issues:
// the project itself, its statuses and transitions, issue types and members.
// One instance per project key, shared and kept fresh over SSE while any
// screen follows it.
import { untrack } from 'svelte';
import { api } from '../lib/api.js';
import { onForget } from '../lib/forget.js';
import { makeShared } from '../lib/shared.svelte.js';
import { live } from './live.svelte.js';
import { session } from './session.svelte.js';
import { loadProjects, projects } from './projects.svelte.js';
import { hasPages, hasTickets } from '../lib/projects.js';
import { writesPaused } from './instance.svelte.js';

const ROLE_RANK = { viewer: 1, member: 2, admin: 3 };

const NO_WORKFLOW = { statuses: [], transitions: [], restricted: false };

/** What a ticket request answers, or null when the project's tickets are off. */
const orNothing = (request) =>
  request.catch((e) => {
    if (e?.problem?.type === 'tickets_disabled') return null;
    throw e;
  });

class ProjectMeta {
  key = '';
  project = $state.raw(null);
  statuses = $state.raw([]);
  transitions = $state.raw([]);
  restricted = $state(false);
  /** The workflow version (send as If-Match when saving transitions). */
  workflowVersion = $state(null);
  types = $state.raw([]);
  members = $state.raw([]);
  /** The project's boards (`loadBoards`); null until loaded. */
  boards = $state.raw(null);
  /** @type {'idle'|'loading'|'ready'|'missing'|'error'} */
  status = $state('idle');
  error = $state('');

  // Getters, not $derived: instances are cached across screens, and a
  // $derived would belong to whichever component first created the instance
  // (going inert, and retaining that screen, once it unmounts).
  get role() {
    return this.project?.my_role ?? null;
  }
  /** Members and admins edit issues; nobody edits an archived project, or while writes are paused. */
  get canEdit() {
    return !!this.project && !this.project.is_archived && (ROLE_RANK[this.role] ?? 0) >= ROLE_RANK.member && !writesPaused();
  }
  /** Allowed to contribute (members, admins; not archived), even while writes are paused. */
  get canContribute() {
    return !!this.project && !this.project.is_archived && (ROLE_RANK[this.role] ?? 0) >= ROLE_RANK.member;
  }
  /**
   * Whether the project has tickets. Before it is loaded, the project list
   * says; unknown counts as yes, and a request that turns out to be refused
   * with `tickets_disabled` counts as nothing there.
   */
  get ticketsOn() {
    return hasTickets(this.project ?? projects.items.find((p) => p.key === this.key));
  }
  /** Whether `ticketsOn` may change in a moment: the project list is on its way, and it is asked for before any screen is there. */
  get isUnsure() {
    return !this.project && projects.status === 'loading' && !projects.items.some((p) => p.key === this.key);
  }
  /** Whether the project has pages; unknown counts as yes, as with tickets. */
  get pagesOn() {
    return hasPages(this.project ?? projects.items.find((p) => p.key === this.key));
  }
  get isAdmin() {
    return this.role === 'admin';
  }
  /** At least this project role (viewer < member < admin). */
  hasRole(role) {
    return (ROLE_RANK[this.role] ?? 0) >= (ROLE_RANK[role] ?? 99);
  }
  /** Assignees must be active members or admins of the project. */
  get assignable() {
    const users = this.members.filter((m) => m.role !== 'viewer').map((m) => m.user);
    // Instance admins edit every project without being members.
    const me = session.user;
    if (me && (ROLE_RANK[this.role] ?? 0) >= ROLE_RANK.member && !users.some((u) => u.id === me.id)) users.push(me);
    return users;
  }

  #loading = null;
  #followers = 0;
  #unsubscribe = null;
  #unsubscribeOwn = null;

  constructor(key) {
    this.key = key;
  }

  /** `quiet`: what is shown stays until there is an answer. */
  load({ force = false, quiet = false } = {}) {
    if (this.#loading) return this.#loading;
    if (this.status === 'ready' && !force) return Promise.resolve();
    const missing = this.status === 'missing';
    if (this.status !== 'ready' && !quiet) this.status = 'loading';
    const k = encodeURIComponent(this.key);
    const tickets = () => orNothing(Promise.all([api.get(`/projects/${k}/workflow`), api.get(`/projects/${k}/issue-types`)]));
    const own = api.get(`/projects/${k}`);
    // Whichever says first whether there are any.
    const early = async () => {
      const known = this.isUnsure ? await Promise.race([own, loadProjects()]) : null;
      return (known ? hasTickets(known) : this.ticketsOn) ? tickets() : null;
    };
    this.#loading = Promise.all([own, api.get(`/projects/${k}/members`), early()])
      .then(async ([project, members, early]) => {
        const [workflow, types] = (hasTickets(project) && (early ?? (await tickets()))) || [NO_WORKFLOW, []];
        // Switched on or off since: what we know of the boards is out of date.
        if (hasTickets(this.project) !== hasTickets(project)) this.boards = null;
        this.project = project;
        this.#adoptWorkflow(workflow);
        this.types = types;
        this.members = members;
        this.status = 'ready';
        this.error = '';
        this.ensureSubscribed();
        // Your access came back: the sidebar should know it again.
        if (missing) loadProjects({ force: true });
      })
      .catch((e) => {
        // Signed out underneath us: keep showing what we have while the user
        // signs in again (shell/ReauthDialog); a resync reloads afterwards.
        if (e?.status === 401 && this.status === 'ready') return;
        this.status = e?.status === 404 ? 'missing' : 'error';
        // Gone or no longer visible: the sidebar should forget it too.
        if (e?.status === 404) {
          this.project = null;
          this.#unsubscribe?.();
          this.#unsubscribe = null;
          loadProjects({ force: true });
        }
        this.error = e?.message ?? '';
      })
      .finally(() => (this.#loading = null));
    return this.#loading;
  }

  #adoptWorkflow(w) {
    this.statuses = [...w.statuses].sort((a, b) => a.position - b.position);
    this.transitions = w.transitions;
    this.restricted = w.restricted;
    this.workflowVersion = w.version ?? null;
  }

  async reloadWorkflow() {
    this.#adoptWorkflow(await api.get(`/projects/${encodeURIComponent(this.key)}/workflow`));
  }
  async reloadTypes() {
    this.types = await api.get(`/projects/${encodeURIComponent(this.key)}/issue-types`);
  }
  async reloadMembers() {
    this.members = await api.get(`/projects/${encodeURIComponent(this.key)}/members`);
  }
  async reloadProject() {
    const project = await api.get(`/projects/${encodeURIComponent(this.key)}`);
    if (hasTickets(project) === hasTickets(this.project)) {
      const switched = hasPages(project) !== hasPages(this.project);
      this.project = project;
      // The sidebar and the palette offer pages by the project list.
      if (switched) await loadProjects({ force: true });
      return;
    }
    // Tickets were switched on or off, and with them the workflow, the boards
    // and what the sidebar and the palette offer.
    await Promise.all([this.load({ force: true }), loadProjects({ force: true })]);
  }

  #boardsLoading = null;
  /** Load the project's boards (concurrent calls share one request); none while its tickets are off. */
  loadBoards({ force = false } = {}) {
    if (this.boards && !(force && this.ticketsOn)) return Promise.resolve(this.boards);
    if (!this.isUnsure && !this.ticketsOn) return Promise.resolve((this.boards = []));
    const boards = () => orNothing(api.get(`/projects/${encodeURIComponent(this.key)}/boards`));
    this.#boardsLoading ??= (this.isUnsure ? loadProjects().then(() => (this.ticketsOn ? boards() : null)) : boards())
      .then((b) => (this.boards = b ?? []))
      .finally(() => (this.#boardsLoading = null));
    return this.#boardsLoading;
  }

  /** Statuses an issue in `fromId` may move to (itself included). */
  targets(fromId) {
    if (!this.restricted) return this.statuses;
    const ok = new Set(this.transitions.filter((t) => t.from_status_id === fromId).map((t) => t.to_status_id));
    return this.statuses.filter((s) => s.id === fromId || ok.has(s.id));
  }

  /** A user reference by id: a member, or yourself. */
  user(id) {
    if (!id) return null;
    if (session.user?.id === id) return session.user;
    return this.members.find((m) => m.user.id === id)?.user ?? null;
  }

  /** Whoever is told that they are a member again, returns to the tab or asks, finds out whether access came back. */
  recheck = () => {
    if (this.status !== 'missing') return;
    // What is on its way may be from before.
    if (this.#loading) this.#loading.then(this.recheck);
    else this.load({ quiet: true });
  };

  /** Keep this project's settings fresh while at least one screen follows it. */
  follow() {
    if (this.#followers++ === 0) {
      globalThis.addEventListener?.('focus', this.recheck);
      // Which project it is about does not matter: without access we know no id.
      const me = untrack(() => session.user?.id);
      if (me) this.#unsubscribeOwn = live.subscribe([`user:${me}`], (ev) => ['member.added', 'resync'].includes(ev.kind) && this.recheck());
      if (this.project) this.#subscribe();
    }
    return () => {
      if (--this.#followers === 0) {
        globalThis.removeEventListener?.('focus', this.recheck);
        this.#unsubscribeOwn?.();
        this.#unsubscribeOwn = null;
        this.#unsubscribe?.();
        this.#unsubscribe = null;
      }
    };
  }

  #subscribe() {
    this.#unsubscribe = live.subscribe([`project:${this.project.id}`], (ev) => {
      const kind = ev.kind;
      if (kind === 'resync' || kind === 'revoked') this.load({ force: true });
      else if (kind.startsWith('status.') || kind === 'workflow.updated') this.reloadWorkflow().catch(() => {});
      else if (kind.startsWith('member.')) this.reloadMembers().then(() => this.reloadProject()).catch(() => {});
      else if (kind.startsWith('issue_type.') || kind.startsWith('type.')) this.reloadTypes().catch(() => {});
      else if (kind === 'project.updated') this.reloadProject().catch(() => {});
      // Board names and kinds show in the sidebar, palette and switcher.
      if (this.boards && this.ticketsOn && ['resync', 'board.created', 'board.updated', 'board.deleted'].includes(kind)) this.loadBoards({ force: true }).catch(() => {});
    });
  }

  /** Call once `project` is known (after load) if follow() came first. */
  ensureSubscribed() {
    if (this.#followers > 0 && !this.#unsubscribe && this.project) this.#subscribe();
  }
}

const cache = new Map();
onForget(() => cache.clear());

/** The shared metadata for a project key (case-insensitive). Call `.load()`. */
export function projectMeta(key) {
  const k = String(key).toUpperCase();
  if (!cache.has(k)) cache.set(k, makeShared(() => new ProjectMeta(k)));
  return cache.get(k);
}
