<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import { tick, untrack } from 'svelte';
  import Button from '../../components/Button.svelte';
  import IconButton from '../../components/IconButton.svelte';
  import Input from '../../components/Input.svelte';
  import Select from '../../components/Select.svelte';
  import Dialog from '../../components/Dialog.svelte';
  import DialogError from '../../components/DialogError.svelte';
  import Icon from '../../components/Icon.svelte';
  import Badge from '../../components/Badge.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import EmptyState from '../../components/EmptyState.svelte';
  import Skeleton from '../../components/Skeleton.svelte';
  import { ApiError } from '../../lib/api.js';
  import { focusFirstInvalid, keepFocus, submitOnModEnter } from '../../lib/forms.js';
  import { copyText } from '../../lib/clipboard.js';
  import { formatDate, formatDateTime, relativeTime } from '../../lib/format.js';
  import { GRANT_GROUPS, SPACES_GRANT, accessSummary, allowsSpaces, createPayload, mcpSnippets, missingAccess, needsReading, restScopes, settle } from '../../lib/mcpGrants.js';
  import { canRestore, choiceChanged, createChoices, createExpiry, customDates, defaultChoice, editExpiry, editNote, editState, expiryRefused, expiresIn, isExpired, isExpiringSoon, lifetimeText } from '../../lib/tokenExpiry.js';
  import { errorText } from '../../state/issues.svelte.js';
  import { navigate } from '../../state/nav.svelte.js';
  import { session } from '../../state/session.svelte.js';
  import { saved, toast } from '../../state/toasts.svelte.js';
  import { serverNow } from '../../lib/clock.js';
  import { createToken, loadTokens, revokeToken, setTokenExpiry, tokens } from '../../state/tokens.svelte.js';
  import PausedNote from '../../components/PausedNote.svelte';
  import { writesPaused, WRITES_PAUSED } from '../../state/instance.svelte.js';

  /** @type {{ query: Record<string,string> }} */
  let { query } = $props();

  const SCOPES = [
    { id: 'read', label: 'Read', body: 'View all that you can see: projects, issues and pages.' },
    { id: 'write', label: 'Write', body: 'Create and change issues, comments, boards and pages.' },
    { id: 'admin', label: 'Admin', body: 'Manage users, projects and server settings.', adminOnly: true },
  ];

  $effect(() => untrack(() => void loadTokens()));

  // ---- create (the plaintext token lives only in this dialog's state)
  let createOpen = $state(false);
  let name = $state('');
  let scopes = $state(['read']);
  /** @type {string[]} */ let grants = $state([]);
  $effect(() => {
    const settled = settle(scopes, grants);
    if (settled !== grants) grants = settled;
  });
  const summary = $derived(accessSummary(scopes, grants));
  /** What was just created, to show how to use it. */
  let createdAccess = $state({ scopes: [], grants: [] });
  let expiry = $state(defaultChoice(null));
  const expiries = $derived(createChoices(tokens.max));
  let errors = $state({});
  /** The choice made for the person, and what to say when it replaced theirs. */
  let suggested = defaultChoice(null);
  let expiryNote = $state('');
  // The policy may arrive, or change, while the dialog is open.
  $effect(() => {
    if (expiries.some((c) => c.value === expiry)) return;
    untrack(() => {
      const { expires_at: refused, ...others } = errors;
      if (refused || expiry !== suggested) expiryNote = choiceChanged(expiry, tokens.max);
      errors = others;
      expiry = suggested = defaultChoice(tokens.max);
    });
  });
  let busy = $state(false);
  /** @type {string|null} */ let secret = $state(null);
  let copied = $state(false);

  function openCreate() {
    name = '';
    scopes = ['read'];
    grants = [];
    expiry = suggested = defaultChoice(tokens.max);
    expiryNote = '';
    errors = {};
    secret = null;
    copied = false;
    createOpen = true;
  }

  // /settings/tokens?new=1 (from the palette or Home) opens the dialog.
  $effect(() => {
    if (query?.new) {
      untrack(openCreate);
      navigate('/settings/tokens', { replace: true });
    }
  });

  $effect(() => {
    if (!createOpen) secret = null;
  });

  async function create(e) {
    e.preventDefault();
    const formEl = e.currentTarget;
    errors = {};
    const missing = missingAccess(scopes, grants);
    if (missing) {
      errors = { scopes: [missing] };
      focusFirstInvalid(formEl);
      return;
    }
    const restoreFocus = keepFocus();
    busy = true;
    const chosen = expiry;
    try {
      const created = await createToken(createPayload({ name, scopes, grants, expires_at: createExpiry(chosen, serverNow()) }));
      const { info } = created;
      createdAccess = { scopes: restScopes(info.scopes), grants: (info.mcp_grants ?? []).filter((g) => g !== SPACES_GRANT.id) };
      secret = created.secret;
      // The form (and the focused submit button) just disappeared: put focus
      // on the one thing to do next.
      tick().then(() => document.querySelector('dialog[open] .secret button')?.focus());
      saved(`Token “${info.name}”`, { verb: 'created', detail: 'Copy it now: it is shown only once.' });
    } catch (err) {
      if (err instanceof ApiError && err.status === 422) {
        errors = err.fieldErrors;
        // The maximum changed since this page loaded it.
        if (errors.expires_at) {
          loadTokens({ force: true });
          // Already replaced while the request was on its way.
          if (expiry !== chosen) delete errors.expires_at;
        }
        focusFirstInvalid(formEl);
      } else errors = { form: errorText(err) };
    } finally {
      busy = false;
      restoreFocus();
    }
  }

  async function copySecret() {
    copied = await copyText(secret, 'Token copied');
  }

  // ---- another expiry
  /** @type {string|null} */ let editId = $state(null);
  let editName = $state('');
  let editChoice = $state('');
  let editDate = $state('');
  /** @type {{ choice?: string|string[], date?: string|string[], form?: string }} */ let editErrors = $state({});
  let editing = $state(false);
  // From the list as it is now: the token can change or go while the dialog is open.
  const edit = $derived(editState(tokens.items, editId, tokens.max, tokens.now));
  const editBounds = $derived(edit.token ? customDates(edit.token, tokens.max, tokens.now) : {});
  $effect(() => {
    if (editChoice && !edit.choices.some((c) => c.value === editChoice)) editChoice = '';
  });
  // The form disappeared, and the focus with it.
  $effect(() => {
    if (edit.ended) tick().then(() => document.querySelector('dialog[open] [data-close-edit]')?.focus());
  });

  function openEdit(t) {
    editId = t.id;
    editName = t.name;
    editChoice = editDate = '';
    editErrors = {};
  }
  const expiryText = (t) => (t.expires_at ? `Expires ${formatDateTime(t.expires_at)}` : 'Never expires');

  async function changeExpiry(e) {
    e.preventDefault();
    const formEl = e.currentTarget;
    const fail = (error) => {
      editErrors = { [editChoice === 'date' ? 'date' : 'choice']: error };
      focusFirstInvalid(formEl);
    };
    editErrors = {};
    if (!edit.choices.some((c) => c.value === editChoice)) return fail('Choose when the token expires.');
    const { expires_at, error } = editExpiry(editChoice, editDate, edit.token, tokens.max, serverNow());
    if (error) return fail(error);
    const restoreFocus = keepFocus();
    editing = true;
    try {
      const before = edit.token;
      const now = await setTokenExpiry(before.id, expires_at);
      const undo = canRestore(now, before.expires_at, tokens.max, serverNow()) ? () => setTokenExpiry(before.id, before.expires_at) : undefined;
      saved(`Expiry of “${now.name}”`, { verb: 'changed', detail: `${expiryText(now)}.`, undo });
      editId = null;
    } catch (err) {
      // The maximum or the token changed since this page loaded them.
      if ([404, 409, 422].includes(err.status)) await loadTokens({ force: true });
      await tick();
      if (edit.ended) return;
      if (err.status === 422 && err.fieldErrors.expires_at) return fail(expiryRefused(expires_at, edit.token, tokens.max, serverNow()));
      if (err.status === 404 || err.problem?.type === 'token_expired') {
        editId = null;
        toast.error(errorText(err));
      } else editErrors = { form: errorText(err) };
    } finally {
      editing = false;
      restoreFocus();
    }
  }

  // ---- revoke
  let revokeTarget = $state(null);
  let revoking = $state(false);
  let revokeError = $state('');
  function openRevoke(t) {
    revokeTarget = t;
    revokeError = '';
  }
  async function revoke() {
    revokeError = '';
    const restoreFocus = keepFocus();
    revoking = true;
    try {
      await revokeToken(revokeTarget.id);
      saved(`Token “${revokeTarget.name}”`, { verb: 'revoked' });
      revokeTarget = null;
    } catch (e) {
      revokeError = errorText(e);
    } finally {
      revoking = false;
      restoreFocus();
    }
  }

  const expired = (t) => isExpired(t, tokens.now);
  const origin = typeof location !== 'undefined' ? location.origin : '';
  const mcp = $derived(mcpSnippets(origin, secret ?? ''));
</script>

<section class="panel card" aria-labelledby="tokens-title">
  <div class="head">
    <div>
      <h2 id="tokens-title">API tokens</h2>
      <p class="lede">Personal access tokens let scripts and tools use the API as you. Treat them like passwords.{#if tokens.max}{' '}On this instance, a token can last {lifetimeText(tokens.max)} at most.{/if}</p>
    </div>
    <Button variant="primary" icon="plus" onclick={openCreate}>Create token</Button>
  </div>

  <PausedNote />
  {#if tokens.status === 'loading' || tokens.status === 'idle'}
    <div class="list">{#each { length: 2 } as _}<div class="row"><Skeleton width="36px" height="36px" radius="10px" /><div class="grow"><Skeleton width="30%" /><div style="height:6px"></div><Skeleton width="55%" /></div></div>{/each}</div>
  {:else if tokens.status === 'error'}
    <EmptyState compact icon="alert" title="Tokens didn't load">
      {#snippet actions()}<Button size="sm" icon="refresh" onclick={() => loadTokens()}>Try again</Button>{/snippet}
    </EmptyState>
  {:else if !tokens.items.length}
    <EmptyState compact icon="key" title="No tokens yet">
      Create one for CI, a CLI or an integration. You'll see it once, right after you create it.
    </EmptyState>
  {:else}
    <ul class="list" role="list">
      {#each tokens.items as t (t.id)}
        <li class="row" class:dim={expired(t)}>
          <span class="glyph"><Icon name="key" size={18} /></span>
          <div class="grow">
            <div class="what">
              <strong>{t.name}</strong>
              {#if t.token_prefix}<span class="mono muted prefix">{t.token_prefix}…</span>{/if}
              {#each restScopes(t.scopes) as s}<Badge mono>{s}</Badge>{/each}
              {#if t.mcp_grants?.length}
                <Badge tone="accent" mono>{restScopes(t.scopes).length ? 'MCP' : 'MCP only'}</Badge>
                {#each t.mcp_grants as g}<Badge mono>{g}</Badge>{/each}
              {/if}
              {#if expired(t)}<Lozenge tone="danger">Expired</Lozenge>{:else if isExpiringSoon(t, tokens.now)}<Lozenge tone="warn">Expires {expiresIn(t, tokens.now)}</Lozenge>{/if}
            </div>
            <div class="when muted">
              <span>Created {formatDate(t.created_at)}</span>
              <span>{t.last_used_at ? `Last used ${relativeTime(t.last_used_at)}` : 'Never used'}</span>
              <span>{t.expires_at ? `${expired(t) ? 'Expired' : 'Expires'} ${formatDate(t.expires_at)}` : 'No expiry'}</span>
            </div>
          </div>
          <div class="row-actions">
            {#if !expired(t)}
              <Button size="sm" variant="ghost" icon="calendar" disabled={writesPaused()} title={writesPaused() ? WRITES_PAUSED : undefined} onclick={() => openEdit(t)} aria-label="Change expiry of {t.name}">Change expiry</Button>
            {/if}
            <Button size="sm" variant="ghost" icon="trash" disabled={writesPaused()} title={writesPaused() ? WRITES_PAUSED : undefined} onclick={() => openRevoke(t)} aria-label="Revoke {t.name}">Revoke</Button>
          </div>
        </li>
      {/each}
    </ul>
  {/if}
</section>

{#snippet grant(g, off, why)}
  <label class="scope" class:danger={g.danger} class:off>
    <input type="checkbox" value={g.id} bind:group={grants} disabled={off} />
    <span><strong>{g.label}</strong><span class="muted">{g.body}{off ? ` ${why}` : ''}</span></span>
  </label>
{/snippet}

<Dialog bind:open={createOpen} title={secret ? 'Copy your new token' : 'Create API token'} description={secret ? undefined : 'Give it a name and only the access it needs.'} dismissible={!secret}>
  {#if secret}
    <div class="created">
      <div class="warn" role="note"><Icon name="alert" size={16} /> This is the only time the token is shown. Store it somewhere safe, like a password manager or your CI secrets.</div>
      <div class="secret">
        <code aria-label="New token">{secret}</code>
        <IconButton icon={copied ? 'check' : 'copy'} label={copied ? 'Copied' : 'Copy token'} variant="secondary" onclick={copySecret} />
      </div>
      <p class="muted try">Save it as <code>OXIDOCKET_TOKEN</code>{createdAccess.scopes.length ? ', then try:' : '.'}</p>
      {#if createdAccess.scopes.length}
        <pre class="snippet">curl -H "Authorization: Bearer $OXIDOCKET_TOKEN" {origin}/api/v1/me</pre>
      {/if}
      {#if createdAccess.grants.length}
        <p class="muted try">To connect an AI agent (MCP at <code>{origin}/mcp</code>):</p>
        <pre class="snippet">{mcp.cli}</pre>
        <p class="muted try">Or in a client's JSON configuration:</p>
        <pre class="snippet">{mcp.json}</pre>
      {/if}
    </div>
  {:else}
    <form id="create-token" class="form" onsubmit={create} {@attach submitOnModEnter} novalidate>
      <Input label="Name" bind:value={name} error={errors.name} placeholder="e.g. CI pipeline" maxlength={100} autofocus />
      <fieldset>
        <legend>REST API access</legend>
        {#each SCOPES.filter((s) => !s.adminOnly || session.user?.is_admin) as s (s.id)}
          <label class="scope">
            <input type="checkbox" value={s.id} bind:group={scopes} />
            <span><strong>{s.label}</strong><span class="muted">{s.body}</span></span>
          </label>
        {/each}
        {#if errors.scopes}<p class="field-error" role="alert">{errors.scopes.join(' ')}</p>{/if}
      </fieldset>
      <fieldset aria-describedby="mcp-help">
        <legend>AI agents (MCP)</legend>
        <p id="mcp-help" class="muted help">
          What an agent connected to <code>{origin}/mcp</code> with this token may do. These open tools at that endpoint, and nothing in the REST API. They never go beyond what you can do yourself. Leave all unchecked for no tools.
        </p>
        {#each GRANT_GROUPS as group (group.id)}
          <div class="group" role="group" aria-labelledby="mcp-{group.id}">
            <h3 id="mcp-{group.id}">{group.label}</h3>
            {#each group.grants as g (g.id)}
              {@const off = g.id === 'pages.read' && needsReading(grants)}
              {@render grant(g, off, 'What you chose below needs it.')}
            {/each}
          </div>
        {/each}
        {#if errors.mcp_grants}<p class="field-error" role="alert">{errors.mcp_grants.join(' ')}</p>{/if}
      </fieldset>
      <fieldset>
        <legend>Personal spaces</legend>
        {@render grant(SPACES_GRANT, !allowsSpaces(scopes, grants), 'Choose REST API access or something for pages first.')}
      </fieldset>
      <div>
        <Select label="Expires after" bind:value={expiry} options={expiries} error={errors.expires_at} hint={tokens.max ? `Tokens can last ${lifetimeText(tokens.max)} at most on this instance.` : expiry === 'never' ? 'Tokens without an expiry are riskier. Prefer rotating them.' : undefined} onchange={() => (expiryNote = '')} />
        <p class="muted help" role="status">{expiryNote}</p>
        <DialogError message={errors.form} />
      </div>
    </form>
  {/if}
  {#snippet footer()}
    {#if secret}
      <Button variant="primary" onclick={() => (createOpen = false)}>{copied ? 'Done' : "I've saved it"}</Button>
    {:else}
      <!-- Here, and not below the choices, so that nobody has to scroll to see it. -->
      <div class="foot">
        <section class="summary" aria-labelledby="token-summary">
          <h3 id="token-summary">What this token can do</h3>
          <div role="status">
            {#if summary.length}
              <ul>{#each summary as line}<li>{line}</li>{/each}</ul>
            {:else}
              <p class="muted">Nothing yet.</p>
            {/if}
          </div>
        </section>
        <div class="buttons">
          <PausedNote />
          <Button variant="ghost" onclick={() => (createOpen = false)}>Cancel</Button>
          <Button variant="primary" type="submit" form="create-token" loading={busy} disabled={writesPaused()}>Create token</Button>
        </div>
      </div>
    {/if}
  {/snippet}
</Dialog>

<Dialog open={editId !== null} onclose={() => (editId = null)} title="Change when {editName} expires" description={edit.token ? `${expiryText(edit.token)}.` : undefined} size="sm">
  {#if edit.ended}
    <p class="muted" role="status">{edit.ended} There is nothing left to change.</p>
  {:else if edit.token && !edit.choices.length}
    <p class="muted">This token is at its maximum lifetime and expires within a day, so its expiry can't be changed. Create a new token to replace it.</p>
  {:else if edit.token}
    <form id="edit-token" class="form" onsubmit={changeExpiry} novalidate>
      <Select label="New expiry" bind:value={editChoice} options={[{ value: '', label: 'Choose…' }, ...edit.choices]} error={editErrors.choice} hint={editNote(edit.token, tokens.max, tokens.now)} />
      {#if editChoice === 'date'}
        <Input type="date" label="Last day" bind:value={editDate} min={editBounds.min} max={editBounds.max} error={editErrors.date} hint="The token works until the end of this day, in your time zone." />
      {/if}
      <DialogError message={editErrors.form} />
    </form>
  {/if}
  {#snippet footer()}
    <PausedNote />
    <Button variant="ghost" data-close-edit onclick={() => (editId = null)}>{edit.choices.length ? 'Cancel' : 'Close'}</Button>
    {#if edit.choices.length}
      <Button variant="primary" type="submit" form="edit-token" loading={editing} disabled={writesPaused()}>Change expiry</Button>
    {/if}
  {/snippet}
</Dialog>

<Dialog open={!!revokeTarget} onclose={() => (revokeTarget = null)} title="Revoke {revokeTarget?.name ?? 'token'}?" size="sm">
  <p class="muted">Anything using this token stops working immediately. This can't be undone.</p>
  <DialogError message={revokeError} />
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (revokeTarget = null)}>Cancel</Button>
    <Button variant="danger" loading={revoking} onclick={revoke}>Revoke token</Button>
  {/snippet}
</Dialog>

<style>
  .head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--space-4);
  }
  .head .lede {
    color: var(--text-muted);
    margin: var(--space-1) 0 var(--space-5);
    max-width: 56ch;
  }
  .head h2 {
    font-size: var(--text-lg);
  }
  .list {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .row {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    padding: var(--space-3) 0;
    border-top: 1px solid var(--border);
  }
  .dim {
    opacity: 0.75;
  }
  .glyph {
    display: grid;
    place-items: center;
    width: 36px;
    height: 36px;
    flex: none;
    border-radius: var(--radius-md);
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .row-actions {
    display: flex;
    flex: none;
    gap: var(--space-1);
  }
  .what {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .what strong {
    font-weight: var(--weight-semibold);
  }
  .prefix {
    font-size: var(--text-xs);
  }
  .when {
    display: flex;
    flex-wrap: wrap;
    gap: 0 var(--space-4);
    font-size: var(--text-sm);
  }
  .form {
    display: grid;
    gap: var(--space-5);
  }
  fieldset {
    margin: 0;
    padding: 0;
    border: 0;
    display: grid;
    gap: var(--space-2);
  }
  legend {
    padding: 0;
    margin-bottom: var(--space-1-5);
    font-weight: var(--weight-medium);
    font-size: var(--text-sm);
  }
  .scope {
    display: flex;
    gap: var(--space-3);
    align-items: flex-start;
    padding: var(--space-2-5) var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    cursor: pointer;
    transition: border-color var(--dur-1) var(--ease-out);
  }
  .scope:hover {
    border-color: var(--control-border);
  }
  .scope:has(input:checked) {
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent-soft) 45%, transparent);
  }
  .scope input {
    margin-top: 3px;
    accent-color: var(--accent-solid);
  }
  .scope.danger:has(input:checked) {
    border-color: var(--danger);
    background: color-mix(in srgb, var(--danger) 10%, transparent);
  }
  .help {
    font-size: var(--text-sm);
    margin: 0 0 var(--space-1);
    max-width: 60ch;
  }
  .scope.off {
    cursor: not-allowed;
  }
  .scope.off strong {
    color: var(--text-muted);
  }
  .group {
    display: grid;
    gap: var(--space-2);
  }
  .group + .group {
    margin-top: var(--space-2);
  }
  .group h3 {
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    color: var(--text-muted);
  }
  .foot {
    flex: 1;
    min-width: 0;
  }
  .buttons {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
    margin-top: var(--space-3);
  }
  .summary {
    font-size: var(--text-sm);
  }
  .summary h3 {
    font-size: var(--text-sm);
    margin-bottom: var(--space-1);
  }
  .summary ul {
    margin: 0;
    padding-left: var(--space-5);
  }
  /* On a low screen the choices need the room. */
  @media (max-height: 560px) {
    .summary ul {
      padding-left: 0;
    }
    .summary li {
      display: inline;
    }
    .summary li::after {
      content: ' ';
    }
  }
  .scope > span {
    display: grid;
  }
  .scope .muted {
    font-size: var(--text-sm);
  }
  .field-error {
    color: var(--danger);
    font-size: var(--text-sm);
  }
  .created {
    display: grid;
    gap: var(--space-4);
  }
  .warn {
    display: flex;
    gap: var(--space-2);
    align-items: flex-start;
    padding: var(--space-3);
    border-radius: var(--radius-sm);
    background: var(--warn-soft);
    color: var(--warn);
    font-weight: var(--weight-medium);
  }
  .warn :global(.icon) {
    margin-top: 2px;
  }
  .secret {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-2) var(--space-2) var(--space-3);
    border: 1px solid var(--accent);
    border-radius: var(--radius-md);
    background: var(--surface-2);
  }
  .secret code {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
    font-size: var(--text-md);
    color: var(--text);
    user-select: all;
  }
  .try {
    font-size: var(--text-sm);
    margin-bottom: calc(var(--space-3) * -1);
  }
  .snippet {
    margin: 0;
    padding: var(--space-3);
    border-radius: var(--radius-sm);
    background: var(--surface-2);
    font-size: var(--text-xs);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    color: var(--text-muted);
  }
  @media (max-width: 640px) {
    .head {
      flex-direction: column;
    }
    .row {
      flex-wrap: wrap;
      row-gap: var(--space-1);
    }
    .row .grow {
      flex-basis: calc(100% - 36px - var(--space-4));
    }
    .row-actions {
      margin-left: calc(36px + var(--space-4) - var(--space-2));
    }
  }
</style>
