<script>
  // Create or edit a sign-in provider. Secrets are write-only: the form shows
  // whether one is stored and lets you replace or clear it, never its value.
  import Dialog from '../../../components/Dialog.svelte';
  import Button from '../../../components/Button.svelte';
  import Input from '../../../components/Input.svelte';
  import Textarea from '../../../components/Textarea.svelte';
  import Icon from '../../../components/Icon.svelte';
  import { api, ApiError } from '../../../lib/api.js';
  import { focusFirstInvalid, submitOnModEnter } from '../../../lib/forms.js';
  import { toast } from '../../../state/toasts.svelte.js';
  import { fieldsFor, MAPPING_FIELDS, providerBody, providerForm, SECRET_FOR, SECRET_LABELS } from '../lib/providers.js';
  import { sentence, SOURCE_LABELS } from '../lib/users.js';
  import { criticalChanges, impactVerdict } from '../lib/signin.js';
  import ImpactNote from './ImpactNote.svelte';

  /** @type {{ open?: boolean, provider?: any, onsaved: (p: any) => void }} */
  let { open = $bindable(false), provider = null, onsaved } = $props();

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
  const create = $derived(!provider);

  $effect(() => {
    if (!open) return;
    form = providerForm(provider, provider?.kind ?? 'oidc');
    errors = {};
    refusal = '';
    advanced = false;
    review = null;
  });

  function setKind(kind) {
    const name = form.name;
    form = providerForm(null, kind);
    form.name = name;
  }

  const err = (path) => errors[path];
  const shown = (spec) => !spec.advanced || advanced || err(`config.${spec.key}`);
  // Field errors the form has no field for (e.g. unknown keys).
  const known = $derived(new Set(['name', 'position', ...fieldsFor(form.kind).map((s) => `config.${s.key}`), ...MAPPING_FIELDS.map((s) => `config.mapping.${s.key}`), ...Object.keys(form.secrets).map((k) => `secrets.${k}`)]));
  const other = $derived(Object.entries(errors).filter(([k]) => !known.has(k)));

  // Edits that can lock people out get a review step first: switching the
  // provider off (same dry run as "Turn off"), or changing what must match
  // the identity provider (certificate, URLs, client ID…).
  /** @type {{ disabling: boolean, critical: string[], verdict: any } | null} */
  let review = $state(null);
  let formEl = $state();

  async function save(e) {
    e?.preventDefault();
    const body = providerBody(form, { create, base: provider?.config });
    if (!create && !review) {
      const disabling = provider.enabled && !body.enabled;
      const critical = criticalChanges(provider, body);
      if (disabling || critical.length) {
        review = { disabling, critical, verdict: null };
        const impact = await api.get(`/admin/auth-providers/${encodeURIComponent(provider.id)}/impact`).catch((err) => err);
        if (review) review = { ...review, verdict: impactVerdict(impact) };
        return;
      }
    }
    await commitSave(body);
  }

  async function commitSave(body) {
    busy = true;
    errors = {};
    refusal = '';
    try {
      const saved = create ? await api.post('/admin/auth-providers', body) : await api.patch(`/admin/auth-providers/${encodeURIComponent(provider.id)}`, body);
      onsaved(saved);
      open = false;
      toast.success(create ? `Added ${saved.name}` : `Saved ${saved.name}`);
    } catch (err) {
      if (err instanceof ApiError && err.status === 422 && Object.keys(err.fieldErrors).length) {
        errors = err.fieldErrors;
        if (Object.keys(errors).some((k) => k.startsWith('config.') && fieldsFor(form.kind).find((s) => `config.${s.key}` === k)?.advanced)) advanced = true;
        // e.g. "must be re-entered because client_id changed": show the secret's input.
        for (const name of Object.keys(form.secrets)) if (errors[`secrets.${name}`] && form.secrets[name].mode !== 'replace') form.secrets[name].mode = 'replace';
        review = null;
        focusFirstInvalid(formEl);
      } else {
        refusal = sentence(err.message);
        review = null;
      }
    } finally {
      busy = false;
    }
  }
  // A disabling edit the dry run blocks can't be confirmed; a certificate or
  // URL change can (it doesn't remove a way in, it needs the IdP to match).
  const reviewBlocked = $derived(!review?.verdict || (review.disabling && review.verdict.blocked));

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

<Dialog bind:open size="lg" title={create ? 'Add a sign-in provider' : `Edit ${provider?.name}`} description={create ? 'People will see it as a button (or, for LDAP, a choice) on the sign-in page.' : undefined}>
  {#if review}
    <section class="review" aria-labelledby="h-review">
      <h3 id="h-review">{review.disabling ? `Turn off ${provider.name}?` : 'This change affects sign-in'}</h3>
      {#if review.critical.length}
        <div class="adm-note warn" role="note">
          <Icon name="alert" size={16} />
          <span>
            You changed: {review.critical.join(', ')}. Sign-ins through {provider.name} fail until your identity provider uses the same values, so update both
            sides together.
          </span>
        </div>
      {/if}
      <ImpactNote verdict={review.verdict} until={review.disabling ? 'until you turn it back on' : 'if the identity provider doesn’t match'} />
      {#if refusal}<div class="adm-note danger" role="alert"><Icon name="alert" size={16} /><span>{refusal}</span></div>{/if}
    </section>
  {/if}
  <form id="provider-form" class="form" bind:this={formEl} onsubmit={save} {@attach submitOnModEnter} novalidate hidden={!!review}>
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
    <label class="check"><input type="checkbox" bind:checked={form.enabled} /> <span>Offer it on the sign-in page</span></label>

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
    {#if review}
      <Button variant="ghost" onclick={() => (review = null)}>Back to editing</Button>
      <Button variant="danger" loading={busy} disabled={reviewBlocked} onclick={() => commitSave(providerBody(form, { create, base: provider?.config }))}>
        {review.disabling ? 'Turn off and save' : 'Save anyway'}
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
