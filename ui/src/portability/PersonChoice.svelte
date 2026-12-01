<script>
  // Decide who a person in the archive becomes here: the account the
  // importer found, a new inactive placeholder, or another account.
  import Avatar from '../components/Avatar.svelte';
  import Icon from '../components/Icon.svelte';
  import { api, itemsOf } from '../lib/api.js';

  /**
   * @type {{ person: { archiveId: string, username: string, name: string, reason: string, message: string, localId: string, localUsername: string },
   *          value: string, onchange: (v: string) => void }}
   */
  let { person, value, onchange } = $props();

  const name = $derived(`map-${person.archiveId}`);
  const mode = $derived(value === '' ? '' : value === 'create' ? 'create' : value === person.localId ? 'match' : 'other');
  let query = $state('');
  let results = $state.raw([]);
  let picked = $state.raw(null);
  /** @type {HTMLInputElement} */ let searchInput = $state();
  // Mapped to another account (chosen earlier, or restored after a reload): show who.
  $effect(() => {
    const v = value;
    if (mode === 'other' && picked?.id !== v) api.get(`/users/${encodeURIComponent(v)}`).then((u) => (picked = u), () => {});
  });
  let timer = 0;

  function search() {
    clearTimeout(timer);
    timer = setTimeout(async () => {
      const q = query.trim();
      results = q ? itemsOf(await api.get(`/users?q=${encodeURIComponent(q)}&limit=8`).catch(() => [])) : [];
    }, 200);
  }
  $effect(() => () => clearTimeout(timer));

  const why = $derived(
    person.reason === 'matches_admin'
      ? `Matched by name to the administrator account ${person.localUsername}. Their issues and comments would be attributed to that administrator.`
      : person.reason === 'needs_review'
        ? `An account named ${person.localUsername} exists here but signs in differently, so they are not linked automatically.`
        : person.reason === 'chosen'
          ? 'Your choice for this person:'
          : person.message.charAt(0).toUpperCase() + person.message.slice(1) + '.',
  );
</script>

<fieldset class="person">
  <legend>
    <Icon name={person.reason === 'matches_admin' ? 'shield' : 'user'} size={15} />
    <strong>{person.name}</strong> <span class="mono muted">{person.username}</span>
  </legend>
  <p class="why">{why}</p>
  <label class="opt"><input type="radio" {name} checked={mode === 'match'} onchange={() => onchange(person.localId)} />Use the existing account <strong>{person.localUsername}</strong></label>
  <label class="opt"><input type="radio" {name} checked={mode === 'create'} onchange={() => onchange('create')} />Create an inactive placeholder for them</label>
  <label class="opt"><input type="radio" {name} checked={mode === 'other'} onchange={(e) => (picked ? onchange(picked.id) : ((e.currentTarget.checked = false), searchInput?.focus()))} />Another account{#if picked && mode === 'other'}: <strong>{picked.display_name || picked.username}</strong>{/if}</label>
  <div class="search">
    <input bind:this={searchInput} type="search" placeholder="Find an account…" aria-label="Find another account for {person.name}" bind:value={query} oninput={search} />
    {#if results.length}
      <ul role="listbox" aria-label="Accounts">
        {#each results as u (u.id)}
          <li role="option" aria-selected={picked?.id === u.id}>
            <button type="button" onclick={() => ((picked = u), (results = []), (query = ''), onchange(u.id))}>
              <Avatar user={u} size={20} decorative />{u.display_name || u.username} <span class="mono muted">{u.username}</span>{#if u.is_admin}<span class="tag">admin</span>{/if}
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  </div>
</fieldset>

<style>
  .person {
    display: grid;
    gap: var(--space-1-5);
    margin: 0;
    padding: var(--space-3) var(--space-4);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    min-width: 0;
  }
  legend {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    padding: 0 var(--space-1);
  }
  .muted {
    color: var(--text-muted);
    font-size: var(--text-xs);
  }
  .why {
    margin: 0 0 var(--space-1);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .opt {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    font-size: var(--text-sm);
  }
  .search {
    position: relative;
    margin-left: calc(13px + var(--space-2));
  }
  .search input {
    width: min(100%, 320px);
    height: var(--control-sm);
    padding: 0 var(--space-2);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-sm);
    background: var(--bg);
    color: var(--text);
    font: inherit;
    font-size: var(--text-sm);
  }
  ul {
    margin: var(--space-1) 0 0;
    padding: var(--space-1);
    max-width: 360px;
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--surface);
    list-style: none;
  }
  li button {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    width: 100%;
    padding: var(--space-1) var(--space-2);
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text);
    font: inherit;
    font-size: var(--text-sm);
    text-align: left;
    cursor: pointer;
  }
  li button:hover,
  li button:focus-visible {
    background: var(--surface-2);
  }
  .tag {
    margin-left: auto;
    padding: 0 6px;
    border-radius: var(--radius-full);
    background: var(--warn-soft);
    color: var(--warn);
    font-size: 11px;
  }
</style>
