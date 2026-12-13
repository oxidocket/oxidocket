<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Create or edit a sign-in provider. Secrets are write-only: the form shows
  // whether one is stored and lets you replace or clear it, never its value.
  //
  // A new provider starts off. The URLs to register at the identity provider
  // are shown before saving (the client picks the id; the server derives the
  // URLs from it), and saving runs a test: if it passes, we offer to turn the
  // provider on; if not, it stays off and the cause is shown.
  import Dialog from '../../../components/Dialog.svelte';
  import Button from '../../../components/Button.svelte';
  import Input from '../../../components/Input.svelte';
  import Textarea from '../../../components/Textarea.svelte';
  import Icon from '../../../components/Icon.svelte';
  import Spinner from '../../../components/Spinner.svelte';
  import { api, ApiError } from '../../../lib/api.js';
  import { focusFirstInvalid, submitOnModEnter } from '../../../lib/forms.js';
  import { toast } from '../../../state/toasts.svelte.js';
  import { enableWarning, fieldsFor, MAPPING_FIELDS, providerBody, providerForm, runTest, SECRET_FOR, SECRET_LABELS, secretReentry } from '../lib/providers.js';
  import { sentence, SOURCE_LABELS } from '../lib/users.js';
  import { criticalChanges, impactVerdict, linkedNote } from '../lib/signin.js';
  import ImpactNote from './ImpactNote.svelte';
  import TestNote from './TestNote.svelte';
  import EndpointUrls from './EndpointUrls.svelte';

  /** @type {{ open?: boolean, provider?: any, lastTest?: any, onsaved: (p: any, test?: any) => void }} */
  let { open = $bindable(false), provider = null, lastTest = null, onsaved } = $props();

  const KINDS = [
    { id: 'oidc', body: 'Keycloak, Entra ID, Google, Okta…' },
    { id: 'saml', body: 'ADFS, Shibboleth, Okta…' },
    { id: 'ldap', body: 'Active Directory, OpenLDAP' },
  ];

  let form = $state(providerForm(null, 'oidc'));
  let errors = $state({});
  let refusal = $state('');
  let busy = $state(false);
  let advanced = $state(false);
  /** Set once a new provider is saved: further saves edit it. */
  let created = $state(null);
  /** After saving a provider that is off: the test result (null while it runs). */
  /** @type {{ test: any, verb: string } | null} */ let after = $state(null);
  const current = $derived(created ?? provider);
  const create = $derived(!current);
  /** The test result that applies to `current`. */
  const knownTest = $derived(created ? (after?.test ?? null) : lastTest);

  $effect(() => {
    if (!open) return;
    created = null;
    after = null;
    const next = providerForm(provider, provider?.kind ?? 'oidc');
    // New: pick the id now, so its URLs can be shown before saving.
    if (!provider) next.id = crypto.randomUUID();
    form = next;
    errors = {};
    refusal = '';
    advanced = false;
    review = null;
  });

  function setKind(kind) {
    const { name, id } = form;
    form = { ...providerForm(null, kind), name, id };
  }

  // ---- URLs to register at the identity provider, before saving
  let preview = $state({});
  $effect(() => {
    if (!open || !create || form.kind === 'ldap') return void (preview = {});
    const q = new URLSearchParams({ kind: form.kind, id: form.id });
    const entity = form.config.sp_entity_id?.trim();
    if (entity) q.set('sp_entity_id', entity);
    const timer = setTimeout(() => api.get(`/admin/auth-providers/urls?${q}`).then((u) => (preview = u)).catch(() => (preview = {})), entity ? 300 : 0);
    return () => clearTimeout(timer);
  });
  const urls = $derived(create ? preview : current);

  const err = (path) => errors[path];
  const shown = (spec) => !spec.advanced || advanced || err(`config.${spec.key}`);
  // Field errors the form has no field for (e.g. unknown keys).
  const known = $derived(new Set(['name', 'position', ...fieldsFor(form.kind).map((s) => `config.${s.key}`), ...MAPPING_FIELDS.map((s) => `config.mapping.${s.key}`), ...Object.keys(form.secrets).map((k) => `secrets.${k}`)]));
  const other = $derived(Object.entries(errors).filter(([k]) => !known.has(k)));

  // Edits that can lock people out get a review step first: switching the
  // provider off (same dry run as "Turn off"), or changing what must match
  // the identity provider (certificate, URLs, client ID…). Switching on a
  // provider that hasn't passed a test asks too.
  /** @type {{ disabling: boolean, critical: string[], warning: string | null, linked?: string | null, verdict: any } | null} */
  let review = $state(null);
  let formEl = $state();
  const bodyOf = () => providerBody(form, { create, base: current?.config });

  async function save(e) {
    e?.preventDefault();
    const body = bodyOf();
    if (!create && !review) {
      // Ask for a secret the server will demand before any review step.
      const reentry = secretReentry(current, body);
      if (reentry) return showFieldErrors(reentry);
      const disabling = current.enabled && !body.enabled;
      const changed = criticalChanges(current, body);
      // Only matters while people sign in through it; a provider that is off
      // gets tested on save instead.
      const critical = current.enabled ? changed : [];
      // A changed critical setting makes any earlier test result stale.
      const warning = !current.enabled && body.enabled ? enableWarning(changed.length ? null : knownTest) : null;
      // Off, but people are linked: their identities stop matching.
      let linked = null;
      if (!current.enabled && changed.length) {
        const impact = await api.get(`/admin/auth-providers/${encodeURIComponent(current.id)}/impact`).catch(() => null);
        linked = linkedNote(impact?.linked_users, changed);
      }
      if (disabling || critical.length || warning || linked) {
        review = { disabling, critical, warning, linked, verdict: null };
        if (!disabling && !critical.length) return;
        const impact = await api.get(`/admin/auth-providers/${encodeURIComponent(current.id)}/impact`).catch((err) => err);
        if (review) review = { ...review, verdict: impactVerdict(impact) };
        return;
      }
    }
    await commitSave(body);
  }

function showFieldErrors(fieldErrors) {
  errors = fieldErrors;
  if (Object.keys(errors).some((k) => k.startsWith('config.') && fieldsFor(form.kind).find((s) => `config.${s.key}` === k)?.advanced)) advanced = true;
  // e.g. "must be re-entered because Client ID changed": show the secret's input.
  for (const name of Object.keys(form.secrets)) if (errors[`secrets.${name}`] && form.secrets[name].mode !== 'replace') form.secrets[name].mode = 'replace';
  review = null;
  // After the secret's input renders.
  queueMicrotask(() => focusFirstInvalid(formEl));
}

async function commitSave(body) {
    busy = true;
    errors = {};
    refusal = '';
    try {
      const wasCreate = create;
      const saved = wasCreate ? await api.post('/admin/auth-providers', body) : await api.patch(`/admin/auth-providers/${encodeURIComponent(current.id)}`, body);
      review = null;
      if (wasCreate || created || !saved.enabled) {
        // Test what was just saved before anyone can use it.
        created = saved;
        after = { test: null, verb: wasCreate ? 'Added' : 'Saved' };
        onsaved(saved);
        const test = await runTest(api, saved);
        if (created?.id === saved.id) after = { ...after, test };
        onsaved(saved, test);
      } else {
        onsaved(saved);
        open = false;
        toast.success(`Saved ${saved.name}`);
      }
    } catch (err) {
      if (err instanceof ApiError && err.status === 422 && Object.keys(err.fieldErrors).length) {
        showFieldErrors(err.fieldErrors);
      } else {
        refusal = sentence(err.message);
        review = null;
      }
    } finally {
      busy = false;
    }
  }

  // After a passing test: switch the new provider on.
  async function turnOn() {
    busy = true;
    try {
      const saved = await api.patch(`/admin/auth-providers/${encodeURIComponent(created.id)}`, { enabled: true });
      onsaved(saved, after?.test);
      open = false;
      toast.success(`${saved.name} is on`);
    } catch (err) {
      refusal = sentence(err.message);
    } finally {
      busy = false;
    }
  }
  function backToEditing() {
    form = providerForm(created);
    after = null;
  }
  function closeOff() {
    open = false;
    toast.success(`${after?.verb ?? 'Saved'} ${created.name}. It's off until you turn it on.`);
  }

  // A disabling edit the dry run blocks can't be confirmed; a certificate or
  // URL change can (it doesn't remove a way in, it needs the IdP to match).
  const reviewBlocked = $derived(!!review && (review.disabling || review.critical.length > 0) && (!review.verdict || (review.disabling && review.verdict.blocked)));

  const secretName = $derived(SECRET_FOR[form.kind]);
</script>

{#snippet field(spec, values, prefix)}
  {@const path = `${prefix}${spec.key}`}
  {#if spec.type === 'bool'}
    <label class="check"><input type="checkbox" bind:checked={values[spec.key]} /> <span>{spec.label}{#if spec.hint}<span class="muted hint">{spec.hint}</span>{/if}</span></label>
    {#if err(path)}<p class="ferr" role="alert">{err(path).join(' ')}</p>{/if}
  {:else if spec.type === 'textarea' || spec.type === 'list'}
    <Textarea label={spec.label} bind:value={values[spec.key]} error={err(path)} hint={spec.hint} rows={spec.type === 'list' ? 3 : 4} optional={!spec.required} spellcheck="false" class={spec.type === 'textarea' ? 'mono-area' : ''} />
  {:else}
    <Input label={spec.label} type={spec.type === 'number' ? 'number' : 'text'} bind:value={values[spec.key]} error={err(path)} hint={spec.hint} placeholder={spec.placeholder ?? (spec.default != null ? String(spec.default) : undefined)} optional={!spec.required} spellcheck="false" autocapitalize="none" />
  {/if}
{/snippet}

<Dialog bind:open size="lg" title={after ? `${after.verb} ${created?.name}` : create ? 'Add a sign-in provider' : `Edit ${current?.name}`} description={create ? 'People will see it as a button (or, for LDAP, a choice) on the sign-in page. It starts off until a test passes.' : undefined}>
  {#if after}
    <section class="after" aria-labelledby="h-after" aria-busy={!after.test}>
      <h3 id="h-after" class="visually-hidden">Test result</h3>
      {#if !after.test}
        <p class="muted testing"><Spinner size={15} /> Testing the connection to your identity provider…</p>
      {:else if after.test.ok}
        <TestNote test={after.test} />
        <p>{created.name} is saved and off. Turn it on to offer it on the sign-in page.</p>
      {:else}
        <TestNote test={after.test} />
        <p>{created.name} is saved but stays off, so nobody is sent to a provider that doesn't work. Fix the settings and save again, or check the identity provider's side.</p>
      {/if}
      {#if refusal}<div class="adm-note danger" role="alert"><Icon name="alert" size={16} /><span>{refusal}</span></div>{/if}
      <EndpointUrls kind={created.kind} urls={created} />
    </section>
  {/if}
  {#if review}
    <section class="review" aria-labelledby="h-review">
      <h3 id="h-review">{review.disabling ? `Turn off ${current.name}?` : review.critical.length || review.linked ? 'This change affects sign-in' : `Turn on ${current.name}?`}</h3>
      {#if review.critical.length}
        <div class="adm-note warn" role="note">
          <Icon name="alert" size={16} />
          <span>
            You changed: {review.critical.join(', ')}. Sign-ins through {current.name} fail until your identity provider uses the same values, so update both
            sides together.
          </span>
        </div>
      {/if}
      {#if review.linked}<div class="adm-note warn" role="note"><Icon name="alert" size={16} /><span>{review.linked}</span></div>{/if}
      {#if review.warning}
        <div class="adm-note warn" role="note"><Icon name="alert" size={16} /><span>{review.warning}</span></div>
        {#if knownTest && !review.critical.length}<TestNote test={knownTest} />{/if}
      {/if}
      {#if review.disabling || review.critical.length}
        <ImpactNote verdict={review.verdict} until={review.disabling ? 'until you turn it back on' : 'if the identity provider doesn’t match'} />
      {/if}
      {#if refusal}<div class="adm-note danger" role="alert"><Icon name="alert" size={16} /><span>{refusal}</span></div>{/if}
    </section>
  {/if}
  <form id="provider-form" class="form" bind:this={formEl} onsubmit={save} {@attach submitOnModEnter} novalidate hidden={!!review || !!after}>
    {#if refusal}<div class="adm-note danger" role="alert"><Icon name="alert" size={16} /><span>{refusal}</span></div>{/if}
    {#if other.length}
      <div class="adm-note danger" role="alert">
        <Icon name="alert" size={16} />
        <ul>{#each other as [path, messages]}<li><span class="mono">{path}</span> {messages.join(' ')}</li>{/each}</ul>
      </div>
    {/if}

    {#if create}
      <fieldset>
        <legend id="l-kind">Kind</legend>
        <div class="kinds" role="radiogroup" aria-labelledby="l-kind">
          {#each KINDS as k (k.id)}
            <label class="kind" class:on={form.kind === k.id}>
              <input type="radio" name="kind" value={k.id} checked={form.kind === k.id} onchange={() => setKind(k.id)} />
              <strong>{SOURCE_LABELS[k.id]}</strong>
              <span class="muted">{k.body}</span>
            </label>
          {/each}
        </div>
      </fieldset>
    {/if}

    <div class="two">
      <Input label="Name" bind:value={form.name} error={err('name')} placeholder="e.g. Acme SSO" maxlength={100} hint="Shown on the sign-in button." />
      <Input label="Order" type="number" bind:value={form.position} error={err('position')} hint="Lower comes first on the sign-in page." />
    </div>
{#if !create}
  <label class="check"><input type="checkbox" bind:checked={form.enabled} /> <span>Offer it on the sign-in page</span></label>
{/if}

{#if form.kind !== 'ldap' && urls?.callback_url}
  <section class="group" aria-labelledby="h-urls">
    <h3 id="h-urls">Register at your identity provider</h3>
    <p class="muted small">{create ? 'Your identity provider usually needs these first. They stay the same once you add the provider.' : 'Your identity provider must list these.'}</p>
    <EndpointUrls kind={form.kind} {urls} />
  </section>
{/if}

    <section class="group" aria-labelledby="h-conn">
      <h3 id="h-conn">Connection</h3>
      {#each fieldsFor(form.kind).filter(shown) as spec (spec.key)}{@render field(spec, form.config, 'config.')}{/each}
      {#if secretName}
        {@const s = form.secrets[secretName]}
        {@const stored = form.secretsSet.includes(secretName)}
        <fieldset class="secret">
          <legend>{SECRET_LABELS[secretName]} <span class="muted">{stored ? '(stored, never shown)' : '(not set)'}</span></legend>
          {#if !create && stored}
            <div class="secret-modes" role="radiogroup" aria-label="Stored {SECRET_LABELS[secretName].toLowerCase()}">
              <label><input type="radio" bind:group={s.mode} value="keep" /> Keep it</label>
              <label><input type="radio" bind:group={s.mode} value="replace" /> Replace it</label>
              <label><input type="radio" bind:group={s.mode} value="clear" /> Remove it</label>
            </div>
          {/if}
          {#if create || !stored || s.mode === 'replace'}
            {#if secretName === 'sp_private_key'}
              <Textarea label={SECRET_LABELS[secretName]} hideLabel bind:value={s.value} oninput={() => (s.mode = 'replace')} error={err(`secrets.${secretName}`)} rows={4} spellcheck="false" class="mono-area" optional />
            {:else}
              <Input label={SECRET_LABELS[secretName]} hideLabel type="password" autocomplete="new-password" bind:value={s.value} oninput={() => (s.mode = 'replace')} error={err(`secrets.${secretName}`)} optional />
            {/if}
          {/if}
        </fieldset>
      {/if}
      <button type="button" class="adv" aria-expanded={advanced} onclick={() => (advanced = !advanced)}><Icon name="chevron-right" size={14} class="chev" /> Advanced settings</button>
    </section>

    <section class="group" aria-labelledby="h-map">
      <h3 id="h-map">Accounts and groups</h3>
      {#each MAPPING_FIELDS as spec (spec.key)}{@render field(spec, form.mapping, 'config.mapping.')}{/each}
    </section>
  </form>
  {#snippet footer()}
{#if after}
  {#if !after.test}
    <Button variant="ghost" onclick={closeOff}>Close</Button>
  {:else if after.test.ok}
    <Button variant="ghost" onclick={closeOff}>Leave it off</Button>
    <Button variant="primary" loading={busy} onclick={turnOn}>Turn it on</Button>
  {:else}
    <Button variant="ghost" onclick={closeOff}>Close</Button>
    <Button variant="primary" onclick={backToEditing}>Edit settings</Button>
  {/if}
{:else if review}
  <Button variant="ghost" onclick={() => (review = null)}>Back to editing</Button>
  <Button variant="danger" loading={busy} disabled={reviewBlocked} onclick={() => commitSave(bodyOf())}>
    {review.disabling ? 'Turn off and save' : review.warning ? 'Save and turn on' : 'Save anyway'}
  </Button>
    {:else}
      <Button variant="ghost" onclick={() => (open = false)}>Cancel</Button>
      <Button variant="primary" type="submit" form="provider-form" loading={busy}>{create ? 'Add provider' : 'Save provider'}</Button>
    {/if}
  {/snippet}
</Dialog>

<style>
  .form {
    display: grid;
    gap: var(--space-4);
  }
  .form[hidden] {
    display: none;
  }
  .after {
    display: grid;
    gap: var(--space-3);
  }
  .testing {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .small {
    font-size: var(--text-sm);
    margin-bottom: var(--space-1);
  }
  .review {
    display: grid;
    gap: var(--space-3);
  }
  .two {
    display: grid;
    grid-template-columns: minmax(0, 2fr) minmax(0, 1fr);
    gap: var(--space-3);
  }
  fieldset {
    margin: 0;
    padding: 0;
    border: 0;
    min-width: 0;
  }
  legend {
    padding: 0;
    margin-bottom: var(--space-1-5);
    font-weight: var(--weight-medium);
  }
  .kinds {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: var(--space-2);
  }
  .kind {
    position: relative;
    display: grid;
    gap: 2px;
    padding: var(--space-2-5) var(--space-3);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    cursor: pointer;
    font-size: var(--text-sm);
  }
  .kind input {
    position: absolute;
    opacity: 0;
  }
  .kind.on {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .kind:has(input:focus-visible) {
    outline: 2px solid var(--focus);
    outline-offset: 2px;
  }
  .group {
    display: grid;
    gap: var(--space-3);
    padding-top: var(--space-4);
    border-top: 1px solid var(--border);
  }
  .check {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    font-weight: var(--weight-medium);
  }
  .check input {
    margin-top: 4px;
    accent-color: var(--accent-solid);
  }
  .check > span {
    display: grid;
  }
  .hint {
    font-size: var(--text-sm);
    font-weight: var(--weight-regular);
  }
  .ferr {
    color: var(--danger);
    font-size: var(--text-sm);
  }
  .secret-modes {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-4);
    margin-bottom: var(--space-2);
    font-size: var(--text-sm);
  }
  .secret-modes input {
    accent-color: var(--accent-solid);
  }
  .form :global(.mono-area textarea) {
    font-family: var(--font-mono);
    font-size: 12px;
  }
  .adv {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    width: fit-content;
    padding: var(--space-1) 0;
    border: 0;
    background: none;
    color: var(--text-muted);
    font-weight: var(--weight-medium);
    cursor: pointer;
  }
  .adv:hover {
    color: var(--text);
  }
  .adv :global(.chev) {
    transition: rotate var(--dur-2) var(--ease-out);
  }
  .adv[aria-expanded='true'] :global(.chev) {
    rotate: 90deg;
  }
  .adm-note ul {
    margin: 0;
    padding-left: var(--space-4);
  }
  @media (max-width: 640px) {
    .two,
    .kinds {
      grid-template-columns: minmax(0, 1fr);
    }
  }
</style>
