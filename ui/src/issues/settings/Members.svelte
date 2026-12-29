<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Who is in the project and what they can do, or whom a personal space is
  // shared with: then its owner is no member, and nobody else manages it.
  import Avatar from '../../components/Avatar.svelte';
  import Button from '../../components/Button.svelte';
  import IconButton from '../../components/IconButton.svelte';
  import Icon from '../../components/Icon.svelte';
  import PickButton from '../PickButton.svelte';
  import { api } from '../../lib/api.js';
  import { ROLE_LABEL } from '../../lib/projects.js';
  import { SPACE_ROLE } from '../../spaces/words.js';
  import { errorText, failToast } from '../../state/issues.svelte.js';
  import { loadPeople, people } from '../../state/people.svelte.js';
  import { session } from '../../state/session.svelte.js';
  import { toast } from '../../state/toasts.svelte.js';
  import { confirmAction } from '../../state/confirm.svelte.js';

  /** @type {{ meta: any }} */
  let { meta } = $props();

  const space = $derived(meta.space ?? null);
  const LABEL = $derived(space ? SPACE_ROLE : ROLE_LABEL);
  const ROLES = $derived(
    space
      ? [
          { id: 'viewer', hint: 'Read only' },
          { id: 'member', hint: 'Write, move and delete pages' },
        ]
      : [
          { id: 'admin', hint: 'Settings, members and everything members can do' },
          { id: 'member', hint: 'Create, edit and comment on issues' },
          { id: 'viewer', hint: 'Read only' },
        ],
  );
  const base = $derived(`/projects/${encodeURIComponent(meta.key)}/members`);
  const members = $derived([...meta.members].sort((a, b) => (a.user.display_name || a.user.username).localeCompare(b.user.display_name || b.user.username)));
  let newUser = $state(null);
  // svelte-ignore state_referenced_locally (a screen is about one or the other)
  let newRole = $state(space ? 'viewer' : 'member');
  let busy = $state(false);

  const CAN = { viewer: 'can read', member: 'can write in' };

  $effect(() => {
    loadPeople();
  });

  const candidates = $derived(
    people.users
      .filter((u) => u.id !== space?.owner?.id && !meta.members.some((m) => m.user.id === u.id))
      .map((u) => ({ id: u.id, label: u.display_name || u.username, hint: u.username, user: u, keywords: `${u.username} ${u.email ?? ''}` })),
  );
  const chosen = $derived(people.users.find((u) => u.id === newUser));

  async function run(fn, success) {
    busy = true;
    try {
      await fn();
      await meta.reloadMembers();
      if (success) toast.success(success);
      return true;
    } catch (e) {
      failToast('', e);
      return false;
    } finally {
      busy = false;
    }
  }

  async function add() {
    if (!newUser) return;
    const name = chosen?.display_name || chosen?.username;
    if (await run(() => api.post(base, { user_id: newUser, role: newRole }), space ? `${name} ${CAN[newRole]} your personal project now` : `Added ${name} as ${ROLE_LABEL[newRole].toLowerCase()}`)) newUser = null;
  }

const RANK = { viewer: 1, member: 2, admin: 3 };
const nameOf = (m) => m.user.display_name || m.user.username;
const isMe = (m) => m.user.id === session.user?.id;

async function setRole(m, role) {
  if (role === m.role) return;
  // Lowering access takes something away: ask first, louder for yourself.
  if (RANK[role] < RANK[m.role]) {
    const ok = await confirmAction(
      isMe(m)
        ? { title: `Make yourself ${ROLE_LABEL[role].toLowerCase()}?`, body: `You will lose ${m.role === 'admin' ? 'these settings' : 'edit access'} in ${meta.project.name}. Another admin would have to restore your access.`, confirmLabel: `Make me ${ROLE_LABEL[role].toLowerCase()}`, danger: true }
        : space ? { title: `Let ${nameOf(m)} only read?`, body: `${nameOf(m)} can’t change the pages in your personal project any more.`, confirmLabel: 'Only read' }
        : { title: `Make ${nameOf(m)} ${ROLE_LABEL[role].toLowerCase()}?`, body: role === 'viewer' ? `${nameOf(m)} will only be able to read issues in ${meta.project.name}.` : `${nameOf(m)} will no longer manage settings or members.`, confirmLabel: `Make ${ROLE_LABEL[role].toLowerCase()}` },
    );
    if (!ok) return;
  }
  await run(() => api.patch(`${base}/${m.user.id}`, { role }), space ? `${nameOf(m)} ${CAN[role]} your personal project now` : `${isMe(m) ? 'You are' : `${nameOf(m)} is`} now ${ROLE_LABEL[role].toLowerCase()}`);
  if (isMe(m)) meta.reloadProject().catch(() => {});
}

async function remove(m) {
  const ok = await confirmAction(
    isMe(m)
      ? { title: `Leave ${meta.project.name}?`, body: 'You will lose access to its issues unless it is visible to everyone signed on. Another admin would have to restore your access.', confirmLabel: 'Leave project', danger: true }
      : space
        ? { title: `Stop sharing with ${nameOf(m)}?`, body: space.visibility === 'internal' ? `${nameOf(m)} can still read your personal project, as everyone who is signed on can.` : `${nameOf(m)} can’t open your personal project any more.`, confirmLabel: 'Stop sharing', danger: true }
      : { title: `Remove ${nameOf(m)}?`, body: `${nameOf(m)} will lose access to ${meta.project.name} unless it is visible to everyone signed on. Issues assigned to them stay assigned.`, confirmLabel: 'Remove', danger: true },
  );
  if (ok) await run(() => api.delete(`${base}/${m.user.id}`), space ? `Your personal project is not shared with ${nameOf(m)} any more` : isMe(m) ? `You left ${meta.project.name}` : `Removed ${nameOf(m)}`);
}
  const roleItems = $derived(ROLES.map((r) => ({ id: r.id, label: LABEL[r.id], hint: '', keywords: r.hint })));
</script>

<section class="panel card" aria-labelledby="mem-h">
  <h2 id="mem-h">{space ? 'People you share it with' : 'Members'}</h2>
  <p class="lede">
    {#if space}
      They find it among their projects. Those who can write can change, move and delete pages, but not move them to another project. Only you see this list.
    {:else}
      {meta.project.visibility === 'internal' ? 'Everyone signed on can see this project; members can also change it.' : 'Only members can see this project.'}
      Admins manage these settings; members create, edit and comment on issues; viewers can only read.
    {/if}
  </p>

  <div class="adder">
    <PickButton variant="button" label={space ? 'Choose a person to share with' : 'Choose a person to add'} items={candidates} value={newUser} emptyText={space ? 'Nobody else to share it with' : 'Everyone is already a member'} onselect={(v) => (newUser = v)} width={320}>
      {#if chosen}<Avatar user={chosen} size={20} decorative />{chosen.display_name || chosen.username}{:else}<Icon name="user-plus" size={15} />Choose a person{/if}
    </PickButton>
    <PickButton variant="button" label={space ? `What they can do: ${LABEL[newRole]}` : 'Role for the new member'} items={roleItems} value={newRole} onselect={(v) => (newRole = v)}>
      {LABEL[newRole]}<Icon name="chevron-down" size={14} />
    </PickButton>
    <Button variant="primary" size="sm" icon="plus" disabled={!newUser} loading={busy} onclick={add}>{space ? 'Share' : 'Add member'}</Button>
  </div>

  {#if space && meta.membersFailed}<p class="nobody" role="alert">Whom you share it with didn’t load. <Button size="sm" onclick={() => meta.load({ force: true })}>Try again</Button></p>
  {:else if space && !members.length}{#if meta.membersKnown}<p class="nobody">You share it with nobody yet.</p>{/if}{:else}
  <ul class="list">
    {#each members as m (m.user.id)}
      <li>
        <Avatar user={m.user} size={30} />
        <span class="who">
          <strong>{m.user.display_name || m.user.username}{#if m.user.id === session.user?.id}{' '}<span class="you"><span class="visually-hidden">(</span>you<span class="visually-hidden">)</span></span>{/if}</strong>
          <span class="mono">{m.user.username}</span>
        </span>
        <PickButton variant="button" label={space ? `${LABEL[m.role]}: ${nameOf(m)}` : `Role of ${nameOf(m)}`} items={roleItems} value={m.role} disabled={busy} onselect={(r) => setRole(m, r)}>
          {LABEL[m.role]}<Icon name="chevron-down" size={14} />
        </PickButton>
        <IconButton icon="trash" size="sm" label="{space ? 'Stop sharing with' : 'Remove'} {m.user.display_name || m.user.username}" disabled={busy} onclick={() => remove(m)} />
      </li>
    {/each}
  </ul>
  {/if}
</section>

<style>
  .nobody {
    margin: 0;
    color: var(--text-muted);
  }
  .adder {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    margin-bottom: var(--space-4);
  }
  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-2) var(--space-3);
  }
  li + li {
    border-top: 1px solid var(--border);
  }
  .who {
    flex: 1;
    min-width: 0;
    display: grid;
  }
  .who .mono {
    color: var(--text-muted);
    font-size: var(--text-xs);
  }
  .you {
    margin-left: var(--space-1);
    padding: 0 var(--space-1-5);
    border-radius: var(--radius-xs);
    background: var(--accent-soft);
    color: var(--accent-soft-text);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
  }
</style>
