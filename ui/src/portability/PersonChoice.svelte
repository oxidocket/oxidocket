<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Decide who a person in the archive becomes here: the account the
  // importer found, a new inactive placeholder, or another account. For a
  // person the importer matched (reason "matched"), no choice means that match,
  // and for one it did not find (`isNew`) a placeholder. The owner of a space
  // whose own account is here (`isFixed`) can be nobody else.
  import { tick } from 'svelte';
  import Avatar from '../components/Avatar.svelte';
  import Icon from '../components/Icon.svelte';
  import { api, itemsOf } from '../lib/api.js';
  import { matchedByText, plainMessage } from '../lib/portability/plan.js';

  /**
   * @type {{ person: { archiveId: string, username: string, name: string, email: string|null, reason: string, message: string,
   *                    localId: string, localUsername: string, localEmail: string|null, matchedBy: string|null, emailDiffers: boolean, isNew?: boolean, isOwner?: boolean, isFixed?: boolean },
   *          value: string, account?: { id: string, username: string, display_name: string } | null,
   *          onchange: (v: string, account?: any) => void, compact?: boolean }}
   * `account`: the account picked as "another account" earlier (kept with the choices, so no lookup).
   */
  let { person, value, account = null, onchange, compact = false } = $props();

  const name = $derived(`map-${person.archiveId}`);
  const matched = $derived(person.reason === 'matched');
  const current = $derived(value || (matched ? person.localId : person.isNew ? 'create' : ''));
  const mode = $derived(current === '' ? '' : current === 'create' ? 'create' : current === person.localId ? 'match' : 'other');
  // Choosing the importer's own match needs no option.
  const useMatch = () => onchange(matched ? '' : person.localId);
  let query = $state('');
  let results = $state.raw([]);
  let justPicked = $state.raw(null);
  const picked = $derived(justPicked ?? account);
  /** @type {HTMLInputElement} */ let searchInput = $state();
  /** @type {HTMLInputElement} */ let otherRadio = $state();

  // A pick from the search: the results go away, so focus moves to the
  // (now checked) "Another account" choice that names who was picked.
  function pick(u) {
    justPicked = u;
    results = [];
    query = '';
    onchange(u.id, u);
    tick().then(() => otherRadio?.focus());
  }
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
      ? `Matched by ${matchedByText(person.matchedBy)} to the administrator account ${person.localUsername}. ${person.isOwner ? 'The personal project would go' : 'Their issues and comments would be attributed'} to that administrator: choose whether this is the same person.`
      : person.reason === 'needs_review'
        ? person.emailDiffers
          ? `Matched to ${person.localUsername}, but the email addresses differ: choose whether this is the same person.`
          : `An account named ${person.localUsername} exists here but signs on differently, so they are not linked automatically: choose whether this is the same person.`
        : person.reason === 'chosen'
          ? 'Your choice for this person:'
          : person.reason === 'new'
            ? 'No account here was recognized as theirs. If they have one, choose it.'
            : matched && person.isFixed
              ? `The personal project goes back to ${person.localUsername}, the account it was exported from.`
              : matched
                ? person.emailDiffers
                  ? `Matched by ${matchedByText(person.matchedBy)} to ${person.localUsername}, but the email addresses differ: choose whether this is the same person.`
                  : `Matched by ${matchedByText(person.matchedBy)} to ${person.localUsername}.`
                : plainMessage(person.message),
  );
</script>

<fieldset class="person" class:compact>
  <legend class:visually-hidden={compact}>
    <Icon name={person.reason === 'matches_admin' ? 'shield' : 'user'} size={15} />
    <strong>{person.name}</strong> <span class="mono muted">{person.username}</span>
  </legend>
  {#if !compact}
    <p class="why">{why}</p>
    {#if person.email || person.localEmail}
      <p class="emails">In the archive: {person.email ?? 'no email'}{person.isNew ? '' : ` · ${person.localUsername} here: ${person.localEmail ?? 'no email'}`}</p>
    {/if}
  {/if}
  {#if !person.isNew && !(person.isFixed && matched)}
    <label class="opt"><input type="radio" {name} checked={mode === 'match'} onchange={useMatch} />{matched ? 'Keep the match:' : 'Use the existing account'} <strong>{person.localUsername}</strong></label>
  {/if}
  {#if !person.isFixed}
    <label class="opt"><input type="radio" {name} checked={mode === 'create'} onchange={() => onchange(person.isNew ? '' : 'create')} />Create an inactive placeholder for them</label>
    {#if person.isOwner && mode === 'create'}
      <p class="then">The personal project goes to a new account that nobody can sign on to until an administrator activates it and sets a password. It can be given to someone else only after the account has been inactive for 7 days.</p>
    {/if}
    <label class="opt"><input bind:this={otherRadio} type="radio" {name} checked={mode === 'other'} onclick={(e) => picked || (e.preventDefault(), searchInput?.focus())} onchange={() => onchange(picked.id, picked)} />Another account{#if picked && mode === 'other'}: <strong>{picked.display_name || picked.username}</strong>{/if}</label>
    <div class="search">
      <input bind:this={searchInput} type="search" placeholder="Find an account…" aria-label="Find another account for {person.name}" bind:value={query} oninput={search} />
      {#if results.length}
        <ul aria-label="Matching accounts">
          {#each results as u (u.id)}
            <li>
              <button type="button" onclick={() => pick(u)}>
                <Avatar user={u} size={20} decorative />{u.display_name || u.username} <span class="mono muted">{u.username}</span>{#if u.is_admin}<span class="tag">admin</span>{/if}
              </button>
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  {/if}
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
  .then {
    margin: 0 0 var(--space-1) var(--space-6);
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
  .emails {
    margin: 0 0 var(--space-1);
    font-size: var(--text-xs);
    color: var(--text-muted);
    overflow-wrap: anywhere;
  }
  .compact {
    padding: var(--space-2) 0 0;
    border: 0;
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
