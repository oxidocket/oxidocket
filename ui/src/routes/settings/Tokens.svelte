<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import { tick } from 'svelte';
  import Button from '../../components/Button.svelte';
  import IconButton from '../../components/IconButton.svelte';
  import Input from '../../components/Input.svelte';
  import Select from '../../components/Select.svelte';
  import Dialog from '../../components/Dialog.svelte';
  import Icon from '../../components/Icon.svelte';
  import Badge from '../../components/Badge.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import EmptyState from '../../components/EmptyState.svelte';
  import Skeleton from '../../components/Skeleton.svelte';
  import { api, ApiError, itemsOf } from '../../lib/api.js';
  import { focusFirstInvalid, submitOnModEnter } from '../../lib/forms.js';
  import { copyText } from '../../lib/clipboard.js';
  import { formatDate, relativeTime } from '../../lib/format.js';
  import { MCP_GRANTS, createPayload, mcpSnippets, missingAccess, restScopes } from '../../lib/mcpGrants.js';
  import { navigate } from '../../state/nav.svelte.js';
  import { session } from '../../state/session.svelte.js';
  import { saved, toast } from '../../state/toasts.svelte.js';
  import PausedNote from '../../components/PausedNote.svelte';
  import { writesPaused, WRITES_PAUSED } from '../../state/instance.svelte.js';

  /** @type {{ query: Record<string,string> }} */
  let { query } = $props();

  const SCOPES = [
    { id: 'read', label: 'Read', body: 'View projects, issues and comments you can see.' },
    { id: 'write', label: 'Write', body: 'Create and change issues, comments and boards.' },
    { id: 'admin', label: 'Admin', body: 'Manage users, projects and server settings.', adminOnly: true },
  ];
  const EXPIRY = [
    { value: '30', label: '30 days' },
    { value: '90', label: '90 days' },
    { value: '365', label: '1 year' },
    { value: 'never', label: 'Never' },
  ];

  let tokens = $state([]);
  let status = $state('loading');

  function load() {
    api
      .get('/me/tokens')
      .then((t) => {
        tokens = itemsOf(t);
        status = 'ready';
      })
      .catch(() => (status = 'error'));
  }
  $effect(load);

  // ---- create (the plaintext token lives only in this dialog's state)
  let createOpen = $state(false);
  let name = $state('');
  let scopes = $state(['read']);
  /** @type {string[]} */ let grants = $state([]);
  /** What was just created, to show how to use it. */
  let createdAccess = $state({ scopes: [], grants: [] });
  let expiry = $state('90');
  let errors = $state({});
  let busy = $state(false);
  /** @type {string|null} */ let secret = $state(null);
  let copied = $state(false);

  function openCreate() {
    name = '';
    scopes = ['read'];
    grants = [];
    expiry = '90';
    errors = {};
    secret = null;
    copied = false;
    createOpen = true;
  }

  // /settings/tokens?new=1 (from the palette or Home) opens the dialog.
  $effect(() => {
    if (query?.new) {
      openCreate();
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
    busy = true;
    try {
      const expires_at = expiry === 'never' ? null : new Date(Date.now() + Number(expiry) * 864e5).toISOString();
      const { token, ...meta } = await api.post('/me/tokens', createPayload({ name, scopes, grants, expires_at }));
      createdAccess = { scopes: restScopes(meta.scopes), grants: meta.mcp_grants ?? [] };
      secret = token;
      // The form (and the focused submit button) just disappeared: put focus
      // on the one thing to do next.
      tick().then(() => document.querySelector('dialog[open] .secret button')?.focus());
      tokens = [meta, ...tokens];
      saved(`Token “${meta.name}”`, { verb: 'created', detail: 'Copy it now: it is shown only once.' });
    } catch (err) {
      if (err instanceof ApiError && err.status === 422) {
        errors = err.fieldErrors;
        focusFirstInvalid(formEl);
      }
      else toast.error(err.message);
    } finally {
      busy = false;
    }
  }

  async function copySecret() {
    copied = await copyText(secret, 'Token copied');
  }

  // ---- revoke
  let revokeTarget = $state(null);
  let revoking = $state(false);
  async function revoke() {
    revoking = true;
    try {
      await api.delete(`/me/tokens/${encodeURIComponent(revokeTarget.id)}`);
      tokens = tokens.filter((t) => t.id !== revokeTarget.id);
      saved(`Token “${revokeTarget.name}”`, { verb: 'revoked' });
      revokeTarget = null;
    } catch (e) {
      toast.error(e.message);
    } finally {
      revoking = false;
    }
  }

  const expired = (t) => t.expires_at && new Date(t.expires_at) < new Date();
  const origin = typeof location !== 'undefined' ? location.origin : '';
  const mcp = $derived(mcpSnippets(origin, secret ?? ''));
</script>

<section class="panel card" aria-labelledby="tokens-title">
  <div class="head">
    <div>
      <h2 id="tokens-title">API tokens</h2>
      <p class="lede">Personal access tokens let scripts and tools use the API as you. Treat them like passwords.</p>
    </div>
    <Button variant="primary" icon="plus" onclick={openCreate}>Create token</Button>
  </div>

  <PausedNote />
  {#if status === 'loading'}
    <div class="list">{#each { length: 2 } as _}<div class="row"><Skeleton width="36px" height="36px" radius="10px" /><div class="grow"><Skeleton width="30%" /><div style="height:6px"></div><Skeleton width="55%" /></div></div>{/each}</div>
  {:else if status === 'error'}
    <EmptyState compact icon="alert" title="Tokens didn't load">
      {#snippet actions()}<Button size="sm" icon="refresh" onclick={() => ((status = 'loading'), load())}>Try again</Button>{/snippet}
    </EmptyState>
  {:else if !tokens.length}
    <EmptyState compact icon="key" title="No tokens yet">
      Create one for CI, a CLI or an integration. You'll see it once, right after you create it.
    </EmptyState>
  {:else}
    <ul class="list" role="list">
      {#each tokens as t (t.id)}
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
              {#if expired(t)}<Lozenge tone="danger">Expired</Lozenge>{/if}
            </div>
            <div class="when muted">
              <span>Created {formatDate(t.created_at)}</span>
              <span>{t.last_used_at ? `Last used ${relativeTime(t.last_used_at)}` : 'Never used'}</span>
              <span>{t.expires_at ? `${expired(t) ? 'Expired' : 'Expires'} ${formatDate(t.expires_at)}` : 'No expiry'}</span>
            </div>
          </div>
          <Button size="sm" variant="ghost" icon="trash" disabled={writesPaused()} title={writesPaused() ? WRITES_PAUSED : undefined} onclick={() => (revokeTarget = t)} aria-label="Revoke {t.name}">Revoke</Button>
        </li>
      {/each}
    </ul>
  {/if}
</section>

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
          What an agent connected to <code>{origin}/mcp</code> with this token may do. These apply to that endpoint only, never to the REST API, and never go beyond what you can do yourself. Leave all unchecked for no agent access.
        </p>
        {#each MCP_GRANTS as g (g.id)}
          <label class="scope" class:danger={g.danger}>
            <input type="checkbox" value={g.id} bind:group={grants} />
            <span><strong>{g.label}</strong><span class="muted">{g.body}</span></span>
          </label>
        {/each}
        {#if errors.mcp_grants}<p class="field-error" role="alert">{errors.mcp_grants.join(' ')}</p>{/if}
      </fieldset>
      <Select label="Expires after" bind:value={expiry} options={EXPIRY} error={errors.expires_at} hint={expiry === 'never' ? 'Tokens without an expiry are riskier. Prefer rotating them.' : undefined} />
    </form>
  {/if}
  {#snippet footer()}
    {#if secret}
      <Button variant="primary" onclick={() => (createOpen = false)}>{copied ? 'Done' : "I've saved it"}</Button>
    {:else}
      <PausedNote />
      <Button variant="ghost" onclick={() => (createOpen = false)}>Cancel</Button>
      <Button variant="primary" type="submit" form="create-token" loading={busy} disabled={writesPaused()}>Create token</Button>
    {/if}
  {/snippet}
</Dialog>

<Dialog open={!!revokeTarget} onclose={() => (revokeTarget = null)} title="Revoke {revokeTarget?.name ?? 'token'}?" size="sm">
  <p class="muted">Anything using this token stops working immediately. This can't be undone.</p>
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
  }
</style>
