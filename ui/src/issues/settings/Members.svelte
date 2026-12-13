<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Who is in the project and what they can do.
  import Avatar from '../../components/Avatar.svelte';
  import Button from '../../components/Button.svelte';
  import IconButton from '../../components/IconButton.svelte';
  import Icon from '../../components/Icon.svelte';
  import PickButton from '../PickButton.svelte';
  import { api } from '../../lib/api.js';
  import { ROLE_LABEL } from '../../lib/projects.js';
  import { errorText, failToast } from '../../state/issues.svelte.js';
  import { loadPeople, people } from '../../state/people.svelte.js';
  import { session } from '../../state/session.svelte.js';
  import { toast } from '../../state/toasts.svelte.js';
  import { confirmAction } from '../../state/confirm.svelte.js';

  /** @type {{ meta: any }} */
  let { meta } = $props();

  const ROLES = [
    { id: 'admin', hint: 'Settings, members and everything members can do' },
    { id: 'member', hint: 'Create, edit and comment on issues' },
    { id: 'viewer', hint: 'Read only' },
  ];
  const base = $derived(`/projects/${encodeURIComponent(meta.key)}/members`);
  const members = $derived([...meta.members].sort((a, b) => (a.user.display_name || a.user.username).localeCompare(b.user.display_name || b.user.username)));
  let newUser = $state(null);
  let newRole = $state('member');
  let busy = $state(false);

  $effect(() => {
    loadPeople();
  });

  const candidates = $derived(
    people.users
      .filter((u) => !meta.members.some((m) => m.user.id === u.id))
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
    if (await run(() => api.post(base, { user_id: newUser, role: newRole }), `Added ${name} as ${ROLE_LABEL[newRole].toLowerCase()}`)) newUser = null;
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
        : { title: `Make ${nameOf(m)} ${ROLE_LABEL[role].toLowerCase()}?`, body: role === 'viewer' ? `${nameOf(m)} will only be able to read issues in ${meta.project.name}.` : `${nameOf(m)} will no longer manage settings or members.`, confirmLabel: `Make ${ROLE_LABEL[role].toLowerCase()}` },
    );
    if (!ok) return;
  }
  await run(() => api.patch(`${base}/${m.user.id}`, { role }), `${isMe(m) ? 'You are' : `${nameOf(m)} is`} now ${ROLE_LABEL[role].toLowerCase()}`);
  if (isMe(m)) meta.reloadProject().catch(() => {});
}

async function remove(m) {
  const ok = await confirmAction(
    isMe(m)
      ? { title: `Leave ${meta.project.name}?`, body: 'You will lose access to its issues unless it is visible to everyone signed in. Another admin would have to restore your access.', confirmLabel: 'Leave project', danger: true }
      : { title: `Remove ${nameOf(m)}?`, body: `${nameOf(m)} will lose access to ${meta.project.name} unless it is visible to everyone signed in. Issues assigned to them stay assigned.`, confirmLabel: 'Remove', danger: true },
  );
  if (ok) await run(() => api.delete(`${base}/${m.user.id}`), isMe(m) ? `You left ${meta.project.name}` : `Removed ${nameOf(m)}`);
}
  const roleItems = ROLES.map((r) => ({ id: r.id, label: ROLE_LABEL[r.id], hint: '', keywords: r.hint }));
</script>

<section class="panel card" aria-labelledby="mem-h">
  <h2 id="mem-h">Members</h2>
  <p class="lede">
    {meta.project.visibility === 'internal' ? 'Everyone signed in can see this project; members can also change it.' : 'Only members can see this project.'}
    Admins manage these settings; members create, edit and comment on issues; viewers can only read.
  </p>

  <div class="adder">
    <PickButton variant="button" label="Choose a person to add" items={candidates} value={newUser} emptyText="Everyone is already a member" onselect={(v) => (newUser = v)} width={320}>
      {#if chosen}<Avatar user={chosen} size={20} decorative />{chosen.display_name || chosen.username}{:else}<Icon name="user-plus" size={15} />Choose a person{/if}
    </PickButton>
    <PickButton variant="button" label="Role for the new member" items={roleItems} value={newRole} onselect={(v) => (newRole = v)}>
      {ROLE_LABEL[newRole]}<Icon name="chevron-down" size={14} />
    </PickButton>
    <Button variant="primary" size="sm" icon="plus" disabled={!newUser} loading={busy} onclick={add}>Add member</Button>
  </div>

  <ul class="list">
    {#each members as m (m.user.id)}
      <li>
        <Avatar user={m.user} size={30} />
        <span class="who">
          <strong>{m.user.display_name || m.user.username}{#if m.user.id === session.user?.id}{' '}<span class="you"><span class="visually-hidden">(</span>you<span class="visually-hidden">)</span></span>{/if}</strong>
          <span class="mono">{m.user.username}</span>
        </span>
        <PickButton variant="button" label="Role of {m.user.display_name || m.user.username}" items={roleItems} value={m.role} disabled={busy} onselect={(r) => setRole(m, r)}>
          {ROLE_LABEL[m.role]}<Icon name="chevron-down" size={14} />
        </PickButton>
        <IconButton icon="trash" size="sm" label="Remove {m.user.display_name || m.user.username}" disabled={busy} onclick={() => remove(m)} />
      </li>
    {/each}
  </ul>
</section>

<style>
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
