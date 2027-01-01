<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Instance settings. Saves only what changed, with optimistic concurrency:
  // the ETag goes back as If-Match, and a 409 opens a review of what someone
  // else changed (reload theirs, or save yours on top).
  import Button from '../../components/Button.svelte';
  import Choices from '../../components/Choices.svelte';
  import Dialog from '../../components/Dialog.svelte';
  import DialogError from '../../components/DialogError.svelte';
  import EmptyState from '../../components/EmptyState.svelte';
  import Icon from '../../components/Icon.svelte';
  import Input from '../../components/Input.svelte';
  import Textarea from '../../components/Textarea.svelte';
  import Logo from '../../components/Logo.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import Skeleton from '../../components/Skeleton.svelte';
  import InstanceBanner from '../../components/InstanceBanner.svelte';
  import { pageMain } from '../../lib/a11y.js';
  import { ApiError } from '../../lib/api.js';
  import { firstInvalid, focusFirstInvalid, keepFocus, submitOnModEnter } from '../../lib/forms.js';
  import { formatDateTime, relativeTime } from '../../lib/format.js';
  import { errorText } from '../../state/issues.svelte.js';
  import { navigate } from '../../state/nav.svelte.js';
  import { saved, toast } from '../../state/toasts.svelte.js';
  import { confirmAction } from '../../state/confirm.svelte.js';
  import { loadTokens } from '../../state/tokens.svelte.js';
  import { loadInstance } from '../../state/instance.svelte.js';
  import { live } from '../../state/live.svelte.js';
  import { THEME_META } from '../../state/theme.svelte.js';
  import { conflictOf, fetchSettings, previewTokenPolicy, saveSettings, setMaintenance } from './lib/adminApi.js';
  import { chooseMaximum, conflictRows, currentErrors, fieldErrors, hiddenFieldErrors, isoToLocal, localErrors, maintenanceChange, mustDecide, rebaseForm, toForm, toPatch, tokenActionErrors } from './lib/settingsForm.js';
  import { applyMaximum, openMaximum, saveForm } from './lib/settingsSave.js';
  import { changedText, overText } from './lib/tokenPolicy.js';
  import { LIFETIMES, lifetimeText } from '../../lib/tokenExpiry.js';
  import { tick, untrack } from 'svelte';
  import { showParts } from '../../state/arrival.svelte.js';
  import { watchUnsaved } from '../../state/leaveGuard.js';
  import { setLeaveGuard } from '../../state/nav.svelte.js';

  /** @type {{ query: Record<string,string> }} */
  let { query } = $props();

  const MAX_BANNER = 4000;
  const SEVERITIES = [
    { id: 'info', label: 'Info', body: 'News and tips.' },
    { id: 'warning', label: 'Warning', body: 'Something people should plan around.' },
    { id: 'critical', label: 'Critical', body: 'Urgent. People cannot hide it.' },
  ];
  const SIGNUP_MODES = [
    { id: 'off', label: 'Off', body: 'Administrators create every account.' },
    { id: 'open', label: 'Anyone', body: 'Anyone who can reach this server can register.' },
    { id: 'domains', label: 'Some email domains', body: 'Only addresses at the domains you list.' },
  ];
  const VISIBILITY = [
    { id: 'private', label: 'Members only', body: 'Only project members can see it.' },
    { id: 'internal', label: 'Everyone signed on', body: 'Anyone with an account here can see it.' },
  ];

  const SPACES = [
    { id: 'on', label: 'On', body: 'Everyone can create one.' },
    { id: 'off', label: 'Off', body: 'Owners can still read theirs, nobody else can. Nothing is deleted.' },
  ];

  const PUBLIC = [
    { id: 'off', label: 'Off', body: 'Everyone has to sign on. Nothing is public, whatever projects have set.' },
    { id: 'on', label: 'Project admins decide', body: 'They can let anyone read the issues or pages of a project. What they made public before is public again at once.' },
  ];

  const MAXIMUMS = [{ id: 'none', label: 'No maximum', body: 'Tokens may never expire.' }, ...LIFETIMES.map((d) => ({ id: String(d), label: lifetimeText(d) }))];
  const ENFORCE = [
    { id: 'expire_now', label: 'Expire them now', body: 'They stop working at once.' },
    { id: 'grace', label: 'Give a grace period', body: 'They stop working after some days, or at their own maximum if that is later.' },
  ];
  const EXISTING = [...ENFORCE, { id: 'keep', label: 'Leave them alone', body: 'They work until their own expiry, if they have one.' }];

  let base = $state.raw(null);
  let etag = $state('');
  /** @type {any} */ let form = $state(null);
  let status = $state('loading');
  let saving = $state(false);
  let errors = $state({ byField: {}, other: [] });
  let changedElsewhere = $state(false);
  /** @type {HTMLFormElement} */ let formEl = $state();

  function adopt(r) {
    base = r.settings;
    etag = r.etag;
    form = toForm(r.settings);
    errors = { byField: {}, other: [] };
    changedElsewhere = false;
    previewRev++;
  }

  async function load() {
    try {
      adopt(await fetchSettings());
      status = 'ready';
    } catch {
      status = 'error';
    }
  }
  $effect(() => {
    load();
  });

  const patch = $derived(form && base ? toPatch(form, base) : {});
  const dirty = $derived(Object.keys(patch).length > 0);
  // The form as the server rejected it: an error clears once its field changes.
  let rejected = $state.raw(null);
  const shownErrors = $derived(form ? currentErrors(errors.byField, rejected, form) : errors.byField);
  const err = (path) => shownErrors[path];
  // Errors with no visible field to sit on (unknown keys, hidden sections) go in a summary.
  const unplaced = $derived(form ? [...errors.other, ...hiddenFieldErrors(shownErrors, form, base)] : errors.other);

  // Someone else saved meanwhile: refresh silently, or flag it if we have edits.
  $effect(() =>
    live.subscribe(['instance'], (ev) => {
      if (ev.kind !== 'settings.updated' || status !== 'ready' || saving) return;
      if (ev.data?.version != null && `"${ev.data.version}"` === etag) return;
      if (dirty) changedElsewhere = true;
      else load();
    }),
  );

  // From the palette or a notice (#banner, #maintenance).
  showParts(() => status === 'ready');

  // Leaving with unsaved edits asks first: the browser for reloads and
  // closing the tab, our own dialog for links, the palette and back/forward.
  /** @type {string|null} */ let leaving = $state(null);
  $effect(() => {
    if (!dirty) return;
    const stop = setLeaveGuard((href) => {
      const to = href.split(/[?#]/)[0];
      if (to === '/admin/settings' || to === '/login') return true;
      leaving = href;
      return false;
    });
    const forget = watchUnsaved(() => true);
    return () => (forget(), stop());
  });
  function leaveAnyway() {
    const href = leaving;
    leaving = null;
    navigate(href, { force: true });
  }

  async function save(e) {
    e?.preventDefault();
    if (!dirty || saving) return;
    // What the browser can check (same rules as the server) needs no round trip.
    const local = localErrors(form, base);
    if (Object.keys(local).length) {
      errors = fieldErrors(local);
      rejected = $state.snapshot(form);
      await tick();
      focusFirstInvalid(formEl);
      return;
    }
    // Switching maintenance affects everyone: confirm it, as the palette does.
    const change = maintenanceChange(patch, base);
    if (change) {
      maintConfirm = { from: 'form', on: change === 'on' };
      return;
    }
    await submit();
  }

  /** What `saveForm` and `applyMaximum` do their work with. */
  function steps(busy) {
    const from = document.activeElement;
    return { preview: previewTokenPolicy, save: saveSettings, busy, confirm: (question) => confirmAction({ ...question, returnFocus: () => from }) };
  }
  const UNCOUNTED = "Nothing was changed: the number of affected API tokens didn't load.";
  /** What went wrong, in words. Nothing for a 401: the session ended, and the app takes you to sign-in. */
  const failure = (e, before = '') => (e?.status === 401 ? '' : [before, errorText(e)].filter(Boolean).join(' '));

  /** Every save of the form, from the save bar, the maintenance dialog or the conflict review. */
  async function submit({ over = { settings: base, etag }, quiet = false } = {}) {
    const restoreFocus = keepFocus();
    conflictError = '';
    // A toast would be behind the backdrop of the conflict review.
    const report = (message) => (conflict ? (conflictError = message) : message && toast.error(message));
    try {
      const r = await saveForm(form, { settings: base, etag }, over, steps((on) => (saving = on)));
      if (r.status === 'review') await reviewMaximum();
      else if (r.status === 'uncounted') report(failure(r.error, UNCOUNTED));
      if (r.status !== 'saved') return;
      const before = maximum;
      adopt(r);
      conflict = null;
      const done = changedText(r.action, r.tokensChanged);
      if (!quiet) toast.success(['Settings saved. Everyone sees them within seconds.', done].filter(Boolean).join(' '));
      else if (done) toast.success(done);
      if (maximum !== before) loadTokens({ force: true });
      loadInstance({ force: true });
    } catch (e) {
      const c = conflictOf(e);
      if (c) {
        const rows = conflictRows(base, c.settings, form);
        reviewed = false;
        if (rows.length) conflict = { ...c, rows };
        else nothingLeft(c);
      } else if (e instanceof ApiError && e.status === 422) {
        conflict = null;
        errors = fieldErrors(e.fieldErrors);
        rejected = $state.snapshot(form);
        focusFirstInvalid(formEl);
      } else report(failure(e));
    } finally {
      restoreFocus();
    }
  }

  function discard() {
    form = toForm(base);
    errors = { byField: {}, other: [] };
  }

  // ---- 409 review
  /** @type {{ settings: any, etag: string, rows: any[] } | null} */
  let conflict = $state(null);
  let conflictError = $state('');
  /** The review ended with a request to check the maximum. */
  let reviewed = false;
  const checkedMaximum = () => formEl?.querySelector('input[name="max_token_lifetime"]:checked');
  // The save button that led to the review was disabled then, so it didn't keep the focus.
  const afterReview = () => firstInvalid(formEl) ?? (reviewed ? checkedMaximum() : dirty ? formEl?.querySelector('.savebar [type="submit"]') : pageMain());
  function takeTheirs() {
    adopt({ settings: conflict.settings, etag: conflict.etag });
    conflict = null;
    toast.info('Loaded the latest settings. Your unsaved changes were discarded.');
  }
  // Your changes merged field by field onto theirs, so nothing only they changed is lost.
  const overwrite = () => submit({ over: conflict });
  /** Continue on a newer document, keeping the unsaved edits. */
  function rebase(r) {
    const next = rebaseForm(form, base, r.settings);
    base = r.settings;
    etag = r.etag;
    form = next;
    changedElsewhere = false;
    previewRev++;
  }
  /** They saved the very same changes: no question to ask. */
  function nothingLeft(r) {
    const decided = deciding;
    rebase(r);
    errors = { byField: {}, other: [] };
    conflict = null;
    toast.info(`There was nothing left to save: another administrator saved the same settings meanwhile.${decided ? ' Existing API tokens were not changed.' : ''}`);
  }
  // What you decided about existing tokens was for another maximum: ask again.
  async function reviewMaximum() {
    rebase(conflict);
    errors = fieldErrors(localErrors(form, base));
    rejected = $state.snapshot(form);
    await tick();
    reviewed = true;
    document.getElementById('tokens')?.scrollIntoView({ block: 'start' });
    conflict = null;
    toast.info(
      dirty
        ? 'Not saved yet: the maximum API token lifetime was changed meanwhile. Check it, then save again.'
        : 'There was nothing left to save: the maximum API token lifetime is already what you chose. Existing tokens were not changed.',
    );
  }

  // ---- the maximum API token lifetime and the tokens over it
  const maximum = $derived(base?.max_token_lifetime_days ?? null);
  const deciding = $derived(!!form && mustDecide(form, base));
  const inForce = $derived(!!form && maximum !== null && form.max_token_lifetime === String(maximum));
  const previewDays = $derived(deciding || inForce ? Number(form.max_token_lifetime) : null);
  /** @type {{ status: 'loading'|'ready'|'error', tokens?: number, owners?: number }} */
  let preview = $state.raw({ status: 'loading' });
  let previewRev = $state(0);
  $effect(() => {
    void previewRev;
    if (!previewDays) return;
    let stale = false;
    const show = (p) => !stale && (preview = p);
    show({ status: 'loading' });
    previewTokenPolicy(previewDays).then(
      (p) => show({ ...p, status: 'ready' }),
      () => show({ status: 'error' }),
    );
    return () => (stale = true);
  });

  // Apply the maximum in force later, to tokens that were kept or have a grace
  // period. An action of its own: unsaved edits stay in the form.
  /** @type {ReturnType<typeof openMaximum> | null} */
  let enforce = $state(null);
  let enforceErrors = $state({});
  let enforcing = $state(false);
  let enforceError = $state('');
  function openEnforce() {
    enforceErrors = {};
    enforceError = '';
    enforce = openMaximum({ settings: base, etag }, preview);
  }
  async function applyNow(e) {
    e.preventDefault();
    const dialogForm = e.currentTarget;
    enforceError = '';
    enforceErrors = tokenActionErrors(enforce.decision);
    if (Object.keys(enforceErrors).length) return focusFirstInvalid(dialogForm);
    const restoreFocus = keepFocus();
    try {
      const r = await applyMaximum(enforce, steps((on) => (enforcing = on)));
      if (r.status === 'uncounted') enforceError = failure(r.error, UNCOUNTED);
      if (r.status !== 'saved') return;
      enforce = null;
      saved(`Maximum API token lifetime of ${lifetimeText(r.settings.max_token_lifetime_days)}`, { verb: 'applied', detail: changedText(r.action, r.tokensChanged) });
      previewRev++;
      loadTokens({ force: true });
    } catch (e) {
      const c = conflictOf(e);
      if (c) {
        rebase(c);
        enforce = null;
        toast.info('Nothing was changed: another administrator saved settings meanwhile. Check the maximum, then try again.');
      } else enforceError = failure(e);
    } finally {
      restoreFocus();
    }
  }

  // ---- maintenance on/off, from the palette or the form: always confirmed
  /** @type {{ from: 'palette'|'form', on: boolean } | null} */
  let maintConfirm = $state(null);
  let toggling = $state(false);
  $effect(() => {
    if (query?.maintenance === 'toggle' && status === 'ready') {
      untrack(() => (maintConfirm = { from: 'palette', on: !base.maintenance.enabled }));
      navigate('/admin/settings#maintenance', { replace: true });
    }
  });
  const maintDone = (on) => toast.success(on ? 'Maintenance mode is on. Only administrators can make changes.' : 'Maintenance mode is off. Everyone can make changes again.');
  async function confirmMaintenance() {
    const { from, on } = maintConfirm;
    toggling = true;
    try {
      if (from === 'form') {
        await submit({ quiet: true });
        if (!dirty) maintDone(on);
      } else {
        // Only maintenance changes; any unsaved edits stay in the form.
        rebase(await setMaintenance(on));
        maintDone(on);
        loadInstance({ force: true });
      }
      document.getElementById('maintenance')?.scrollIntoView({ block: 'start' });
    } catch (e) {
      if (e?.status !== 401) toast.error(e.message);
    } finally {
      toggling = false;
      maintConfirm = null;
    }
  }

  const nowLocal = isoToLocal(new Date().toISOString());
  const eff = $derived(base?.effective);
  const bannerLen = $derived(form?.banner.message.length ?? 0);
  // Announced only when it changes band (near the limit, at the limit), not per keystroke.
  const bannerLimitNote = $derived(
    bannerLen >= MAX_BANNER ? `Message is at the ${MAX_BANNER} character limit.` : bannerLen > MAX_BANNER * 0.9 ? `Message is close to the ${MAX_BANNER} character limit.` : '',
  );
  const bannerState = $derived(
    !base?.banner ? null : eff?.banner_active ? { tone: 'accent', text: 'Showing now' } : { tone: 'neutral', text: 'Expired, not showing' },
  );
</script>

{#snippet source(fromSettings, envVar)}
  {#if fromSettings}
    <Lozenge tone="accent">Set here</Lozenge>
  {:else}
    <Lozenge tone="neutral">From <code>{envVar}</code></Lozenge>
  {/if}
{/snippet}

{#snippet choices(name, items, get, set, labelledby, errorId = undefined)}
  <Choices {name} {items} value={get()} onchange={set} {labelledby} {errorId} />
{/snippet}

{#snippet fieldError(path)}
  {#if err(path)}<p class="ferr" role="alert">{err(path).join(' ')}</p>{/if}
{/snippet}

{#snippet existingTokens(name, items, decision, errs, labelledby)}
  {@const missing = errs['existing_tokens.action']}
  {@render choices(name, items, () => decision.action, (v) => (decision.action = v), labelledby, missing && `${name}-err`)}
  {#if missing}<p class="ferr" role="alert" id="{name}-err">{missing.join(' ')}</p>{/if}
  {#if decision.action === 'grace'}
    <div class="ttl">
      <Input label="Days" type="number" inputmode="numeric" min={1} max={365} bind:value={decision.days} error={errs['existing_tokens.days']} hint="1 to 365, from now. No token gets more time than it has." class="narrow-field" />
    </div>
  {/if}
{/snippet}

<div class="adm-head">
  <div>
    <h2>Settings</h2>
    <p>Changes apply to everyone within seconds, on every server, without a restart. Each save is recorded in the audit log.</p>
  </div>
</div>

{#if status === 'loading'}
  <div class="panel sec"><Skeleton lines={4} /></div>
  <div class="panel sec"><Skeleton lines={3} /></div>
{:else if status === 'error'}
  <div class="panel">
    <EmptyState icon="alert" title="Settings didn't load">
      {#snippet actions()}<Button icon="refresh" onclick={() => ((status = 'loading'), load())}>Try again</Button>{/snippet}
    </EmptyState>
  </div>
{:else}
  {#if changedElsewhere}
    <div class="adm-note info elsewhere" role="status">
      <Icon name="info" size={16} />
      <span>Another administrator saved settings while you were editing. When you save, you'll see what they changed first.</span>
    </div>
  {/if}

  <form bind:this={formEl} onsubmit={save} novalidate {@attach submitOnModEnter}>
    {#if unplaced.length}
      <div class="adm-note danger summary" role="alert">
        <Icon name="alert" size={16} />
        <div>
          <strong>Some settings weren't accepted.</strong>
          <ul>{#each unplaced as o}<li><strong>{o.label}</strong> {o.messages.join(' ')}</li>{/each}</ul>
        </div>
      </div>
    {/if}

    <!-- Branding -->
    <section class="panel sec" id="branding" aria-labelledby="h-branding">
      <div class="sec-head">
        <h3 id="h-branding">Name and look</h3>
        <p>How this instance introduces itself on the sign-on page, in the sidebar and in browser tabs.</p>
      </div>
      <div class="two">
        <div class="stack">
          <Input label="Instance name" bind:value={form.instance_name} error={err('instance_name')} maxlength={100} required />
          <Input
            label="Logo URL"
            bind:value={form.logo_url}
            error={err('logo_url')}
            optional
            placeholder="https://example.com/logo.svg"
            hint="An https:// address or a path on this server. Square images work best."
            spellcheck="false"
            autocapitalize="none"
          />
        </div>
        <div class="brand-preview" aria-label="Preview of the name and logo">
          <span class="pv-label">Preview</span>
          <div class="pv" data-theme="dark"><Logo size={28} name={form.instance_name || 'OxiDocket'} src={form.logo_url.trim() || null} /></div>
          <div class="pv" data-theme="light"><Logo size={28} name={form.instance_name || 'OxiDocket'} src={form.logo_url.trim() || null} /></div>
        </div>
      </div>
      <fieldset>
        <legend id="l-theme">Default theme</legend>
        <p class="legend-hint">For people who haven't picked one. Everyone can change theirs in their settings.</p>
        <div class="seg-wrap">
          <div class="adm-seg" role="radiogroup" aria-labelledby="l-theme">
            {#each Object.entries(THEME_META) as [id, m] (id)}
              <label>
                <input type="radio" name="default_theme" value={id} bind:group={form.default_theme} />
                <Icon name={m.icon} size={14} /> {m.label}
              </label>
            {/each}
          </div>
        </div>
        {@render fieldError('default_theme')}
      </fieldset>
    </section>

    <!-- Banner -->
    <section class="panel sec" id="banner" aria-labelledby="h-banner">
      <div class="sec-head row">
        <div>
          <h3 id="h-banner">Announcement banner</h3>
          <p>A message above every page, for planned downtime, upgrades or news.</p>
        </div>
        {#if bannerState}<Lozenge tone={bannerState.tone}>{bannerState.text}</Lozenge>{/if}
      </div>
      <label class="switch">
        <input type="checkbox" role="switch" bind:checked={form.banner_on} />
        <span class="track" aria-hidden="true"></span>
        Show a banner
      </label>
      {#if form.banner_on}
        <div class="banner-edit">
          <fieldset>
            <legend id="l-sev">Severity</legend>
            {@render choices('severity', SEVERITIES, () => form.banner.severity, (v) => (form.banner.severity = v), 'l-sev')}
            {@render fieldError('banner.severity')}
          </fieldset>
          <div class="msg-field">
            <Textarea label="Message" bind:value={form.banner.message} error={err('banner.message')} rows={3} maxlength={MAX_BANNER} hint="Markdown works: **bold**, _italic_, `code` and [links](https://example.com)." />
            <span class="count" class:over={bannerLen > MAX_BANNER * 0.9} aria-hidden="true">{bannerLen} / {MAX_BANNER}</span>
            <span class="visually-hidden" aria-live="polite">{bannerLimitNote}</span>
          </div>
          <Input
            type="datetime-local"
            label="Hide after"
            bind:value={form.banner.expires}
            error={err('banner.expires_at')}
            optional
            min={nowLocal}
            hint="Leave empty to show it until you turn it off. Times are in your time zone."
            class="narrow-field"
          />
          <div class="preview">
            <span class="pv-label">Live preview</span>
            {#if form.banner.message.trim()}
              <InstanceBanner preview banner={{ message: form.banner.message, severity: form.banner.severity }} />
            {:else}
              <p class="pv-empty">Type a message to see the banner.</p>
            {/if}
          </div>
        </div>
      {/if}
    </section>

    <!-- Sign-up -->
    <section class="panel sec" id="signup" aria-labelledby="h-signup">
      <div class="sec-head row">
        <div>
          <h3 id="h-signup">Sign-up</h3>
          <p>
            Whether people can create their own accounts. Right now:
            <strong>{eff.signup.enabled ? (eff.signup.mode === 'domains' ? `allowed for ${eff.signup.allowed_domains.join(', ')}` : 'open to anyone') : 'off'}</strong>.
          </p>
        </div>
        {@render source(eff.signup.source === 'settings', 'OXIDOCKET_ALLOW_SIGNUP')}
      </div>
      <fieldset>
        <legend id="l-signup-src" class="visually-hidden">Where the sign-up policy comes from</legend>
        {@render choices(
          'signup_source',
          [
            { id: 'environment', label: 'Use the server configuration', body: 'Follows OXIDOCKET_ALLOW_SIGNUP.' },
            { id: 'settings', label: 'Set it here', body: 'Overrides the server configuration.' },
          ],
          () => form.signup_source,
          (v) => (form.signup_source = v),
          'l-signup-src',
        )}
      </fieldset>
      {#if form.signup_source === 'settings'}
        <fieldset class="indent">
          <legend id="l-signup-mode">Who can sign up</legend>
          {@render choices('signup_mode', SIGNUP_MODES, () => form.signup.mode, (v) => (form.signup.mode = v), 'l-signup-mode')}
          {@render fieldError('signup.mode')}
        </fieldset>
        {#if form.signup.mode === 'domains'}
          <div class="indent">
            <Textarea label="Allowed domains" bind:value={form.signup.domains} error={err('signup.allowed_domains')} rows={4} spellcheck="false" placeholder={'acme.com\n*.acme.com'} />
            <div class="domain-help">
              <p><code>acme.com</code> allows addresses at exactly that domain. <code>*.acme.com</code> allows any subdomain, like <code>eu.acme.com</code>, but not <code>acme.com</code> itself: list both if you want both.</p>
              <p>One per line. Email addresses aren't verified at sign-up, so treat this as a convenience filter, not proof of membership.</p>
            </div>
          </div>
        {/if}
      {/if}
    </section>

    <!-- Projects and sessions -->
    <section class="panel sec" id="defaults" aria-labelledby="h-defaults">
      <div class="sec-head">
        <h3 id="h-defaults">Projects and sessions</h3>
        <p>Defaults for new projects and how long people stay signed on.</p>
      </div>
      <fieldset>
        <legend id="l-vis">New project visibility</legend>
        <p class="legend-hint">Preselected when someone creates a project; they can still choose.</p>
        {@render choices('visibility', VISIBILITY, () => form.default_project_visibility, (v) => (form.default_project_visibility = v), 'l-vis')}
        {@render fieldError('default_project_visibility')}
      </fieldset>
      <fieldset>
        <div class="legend-row">
          <legend id="l-ttl">Session length</legend>
          {@render source(eff.session_ttl_source === 'settings', 'OXIDOCKET_SESSION_TTL_HOURS')}
        </div>
        <p class="legend-hint">People sign on again after this long. Applies to new sign-ons; currently <strong>{eff.session_ttl_hours} hours</strong> ({Math.round((eff.session_ttl_hours / 24) * 10) / 10} days).</p>
        {@render choices(
          'ttl_source',
          [
            { id: 'environment', label: 'Use the server configuration', body: 'Follows OXIDOCKET_SESSION_TTL_HOURS.' },
            { id: 'settings', label: 'Set it here', body: 'Overrides the server configuration.' },
          ],
          () => form.ttl_source,
          (v) => (form.ttl_source = v),
          'l-ttl',
        )}
        {#if form.ttl_source === 'settings'}
          <div class="indent ttl">
            <Input label="Hours" type="number" inputmode="numeric" min={1} max={8760} bind:value={form.session_ttl_hours} error={err('session_ttl_hours')} hint="1 to 8760 (a year). 336 is two weeks." class="narrow-field" />
          </div>
        {:else}
          {@render fieldError('session_ttl_hours')}
        {/if}
      </fieldset>
    </section>

    <!-- Personal projects -->
    <section class="panel sec" id="spaces" aria-labelledby="h-spaces">
      <div class="sec-head">
        <h3 id="h-spaces">Personal projects</h3>
        <p>A project of pages that belongs to one person, private until they share it. <a href="/admin/spaces">See all personal projects</a></p>
      </div>
      {@render choices('personal_spaces', SPACES, () => (form.personal_spaces_enabled ? 'on' : 'off'), (v) => (form.personal_spaces_enabled = v === 'on'), 'h-spaces')}
      {@render fieldError('personal_spaces_enabled')}
    </section>

    <!-- Access without signing on -->
    <section class="panel sec" id="public-access" aria-labelledby="h-public">
      <div class="sec-head">
        <h3 id="h-public">Access without signing on</h3>
        <p>For anyone who can reach this server. They can only read, and see no names or email addresses of people, except names typed in a text.</p>
      </div>
      {@render choices('public_access', PUBLIC, () => (form.public_access_enabled ? 'on' : 'off'), (v) => (form.public_access_enabled = v === 'on'), 'h-public')}
      {@render fieldError('public_access_enabled')}
    </section>

    <!-- API tokens -->
    <section class="panel sec" id="tokens" aria-labelledby="h-tokens">
      <div class="sec-head">
        <h3 id="h-tokens">API tokens</h3>
        <p>How long the API tokens people create may last, MCP keys included.</p>
      </div>
      <fieldset>
        <legend id="l-max">Maximum lifetime</legend>
        <p class="legend-hint">Counts from the creation of a token. A longer maximum doesn't extend tokens that exist.</p>
        {@render choices('max_token_lifetime', MAXIMUMS, () => form.max_token_lifetime, (v) => chooseMaximum(form, v), 'l-max')}
        {@render fieldError('max_token_lifetime_days')}
      </fieldset>
      {#if previewDays}
        <div class="over">
          <p role="status">
            {#if preview.status === 'loading'}
              Counting the API tokens over this maximum…
            {:else if preview.status === 'error'}
              The number of API tokens over this maximum didn't load.
            {:else}
              {overText(preview, previewDays)}
              {#if inForce && preview.tokens}Left alone earlier, or in a grace period.{/if}
            {/if}
          </p>
          {#if preview.status === 'error'}
            <Button size="sm" icon="refresh" onclick={() => previewRev++}>Try again</Button>
          {:else if inForce && preview.tokens}
            <Button size="sm" onclick={openEnforce}>Apply the maximum…</Button>
          {/if}
        </div>
      {/if}
      {#if deciding}
        <fieldset class="indent">
          <legend id="l-existing">What happens to existing tokens over the maximum?</legend>
          {@render existingTokens('existing_tokens', EXISTING, form.existing_tokens, shownErrors, 'l-existing')}
        </fieldset>
      {/if}
    </section>

    <!-- Attachments -->
    <section class="panel sec" id="attachments" aria-labelledby="h-attachments">
      <div class="sec-head">
        <h3 id="h-attachments">Attachments</h3>
        <p>How much people can attach to issues and comments. The files are stored in the database, so its backups grow with them. A lower limit deletes nothing.</p>
      </div>
      <div class="two">
        <Input label="Largest file (MiB)" type="number" inputmode="numeric" min={1} max={1024} bind:value={form.max_attachment_mib} error={err('max_attachment_mib')} hint="1 to 1024 MiB (1 GiB), and not more than the space per project." class="narrow-field" />
        <Input label="Space per project (MiB)" type="number" inputmode="numeric" min={1} max={1048576} bind:value={form.max_project_attachments_mib} error={err('max_project_attachments_mib')} hint="1 to 1048576 MiB (1 TiB). 1024 MiB is 1 GiB." class="narrow-field" />
      </div>
      <div class="previews">
        <label class="switch">
          <input type="checkbox" role="switch" bind:checked={form.office_previews_enabled} />
          <span class="track" aria-hidden="true"></span>
          Show documents and presentations as PDF
        </label>
        <p class="legend-hint">Word, PowerPoint and OpenDocument files (.docx, .pptx, .odt, .odp). Works only with a converter, which whoever runs the server sets up. OxiDocket first removes embedded files, macros and links from the copy that it converts. LibreOffice still reads these files, in a container of its own.</p>
        {@render fieldError('office_previews_enabled')}
      </div>
      <div class="previews">
        <label class="switch">
          <input type="checkbox" role="switch" bind:checked={form.unsafe_previews_enabled} disabled={!form.office_previews_enabled} aria-describedby="unsafe-note" />
          <span class="track" aria-hidden="true"></span>
          Also show spreadsheets and old Office files
        </label>
        <p class="legend-hint" id="unsafe-note">{#if !form.office_previews_enabled}<strong>{form.unsafe_previews_enabled ? 'On, but has' : 'Has'} no effect while documents and presentations are off.</strong>{' '}{/if}Excel and OpenDocument spreadsheets, and .doc, .ppt, .xls and .rtf. Off because OxiDocket cannot make these files safe first, and LibreOffice has a known security hole without a fix: a crafted spreadsheet can take over the converter. Turn this on only if you trust everyone who can attach files.</p>
        {@render fieldError('unsafe_previews_enabled')}
      </div>
    </section>

    <!-- Maintenance -->
    <section class="panel sec maint" class:on={form.maintenance.enabled} id="maintenance" aria-labelledby="h-maint">
      <div class="sec-head row">
        <div>
          <h3 id="h-maint">Maintenance mode</h3>
          <p>Pauses changes for everyone except administrators, for upgrades and migrations. Reading and signing on keep working; anyone who tries to save is told when to try again.</p>
        </div>
        <Lozenge tone={base.maintenance.enabled ? 'warn' : 'neutral'}>{base.maintenance.enabled ? 'On' : 'Off'}</Lozenge>
      </div>
      <label class="switch">
        <input type="checkbox" role="switch" bind:checked={form.maintenance.enabled} />
        <span class="track" aria-hidden="true"></span>
        Pause changes for non-administrators
      </label>
      {@render fieldError('maintenance.enabled')}
      <div class="two maint-fields">
        <Textarea label="Message for users" bind:value={form.maintenance.message} error={err('maintenance.message')} rows={2} optional maxlength={1000} placeholder={`We're upgrading ${base?.instance_name || 'the site'}. Changes are paused; you can keep reading.`} />
        <Input
          type="datetime-local"
          label="Expected end"
          bind:value={form.maintenance.end}
          error={err('maintenance.expected_end_at')}
          optional
          min={nowLocal}
          hint="Tells people when to try again. Without it, they're asked to retry in 5 minutes."
        />
      </div>
    </section>

    <p class="meta muted">
      Version {base.version}{#if base.updated_by}, last changed by {base.updated_by.display_name || base.updated_by.username}{/if}
      <span title={formatDateTime(base.updated_at)}>{base.version ? relativeTime(base.updated_at) : ''}</span>.
      <a href="/admin/audit?action=instance.">See the history</a>
    </p>

    <div class="savebar" class:show={dirty} aria-hidden={!dirty} inert={!dirty}>
      <span><Icon name="info" size={16} /> {Object.keys(patch).length === 1 ? 'One setting changed' : `${Object.keys(patch).length} settings changed`}</span>
      <div class="sb-actions">
        <Button variant="ghost" onclick={discard}>Discard</Button>
        <Button variant="primary" type="submit" loading={saving}>Save changes</Button>
      </div>
    </div>
  </form>
{/if}

<Dialog open={!!conflict} onclose={() => (conflict = null)} returnFocus={afterReview} title="Someone else changed these settings" size="lg" description="Another administrator saved while you were editing. Review the differences, then keep theirs or save yours on top.">
  {#if conflict}
    <div class="adm-table-wrap">
      <table class="adm-table diff">
        <caption class="visually-hidden">Differences between their saved settings and your edits</caption>
        <thead><tr><th scope="col">Setting</th><th scope="col">Saved by them</th><th scope="col">Your edit</th></tr></thead>
        <tbody>
          {#each conflict.rows as r (r.key)}
            <tr class:clash={r.clash}>
              <th scope="row">{r.label}{#if r.clash}<span class="clash-tag">Both changed</span>{/if}</th>
              <td class:changed={r.changedBy !== 'you'}>{r.changedBy === 'you' ? `Unchanged (${r.theirs})` : r.theirs}</td>
              <td class:changed={r.changedBy !== 'them'}>{r.changedBy === 'them' ? 'Unchanged' : r.mine}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    <p class="muted conflict-note">
      {#if conflict.settings.updated_by}Saved by {conflict.settings.updated_by.display_name || conflict.settings.updated_by.username} {relativeTime(conflict.settings.updated_at)}.{/if}
      Saving yours only replaces the settings you changed; anything only they changed is kept.
    </p>
    <DialogError message={conflictError} />
  {/if}
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (conflict = null)}>Keep editing</Button>
    <Button onclick={takeTheirs}>Discard mine, load theirs</Button>
    <Button variant="primary" loading={saving} onclick={overwrite}>Save mine on top</Button>
  {/snippet}
</Dialog>

<!-- Once applied, the button that opened it may be gone. -->
<Dialog open={!!enforce} onclose={() => (enforce = null)} returnFocus={() => formEl?.querySelector('.over button') ?? checkedMaximum()} title="Apply the maximum to existing tokens" description={enforce?.about}>
  {#if enforce}
    <form id="enforce" class="enforce" onsubmit={applyNow} novalidate>
      <fieldset>
        <legend id="l-enforce">What happens to them?</legend>
        {@render existingTokens('enforce_tokens', ENFORCE, enforce.decision, enforceErrors, 'l-enforce')}
      </fieldset>
      {#if dirty}<p class="muted also">This happens now. Your other unsaved edits stay in the form.</p>{/if}
      <DialogError message={enforceError} />
    </form>
  {/if}
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (enforce = null)}>Cancel</Button>
    <Button variant="primary" type="submit" form="enforce" loading={enforcing}>Apply</Button>
  {/snippet}
</Dialog>

<Dialog open={!!leaving} onclose={() => (leaving = null)} size="sm" title="Leave without saving?">
  <p class="muted">You changed {Object.keys(patch).length === 1 ? 'one setting' : `${Object.keys(patch).length} settings`} and haven't saved. Leaving discards {Object.keys(patch).length === 1 ? 'it' : 'them'}.</p>
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (leaving = null)}>Keep editing</Button>
    <Button variant="danger" onclick={leaveAnyway}>Discard and leave</Button>
  {/snippet}
</Dialog>

<Dialog open={!!maintConfirm} onclose={() => (maintConfirm = null)} size="sm" title={maintConfirm?.on ? 'Turn on maintenance mode?' : 'Turn off maintenance mode?'}>
  {#if maintConfirm?.on}
    <p class="muted">Everyone except administrators will be unable to save changes until you turn it off. They can keep reading and will see {form?.maintenance.message.trim() ? 'your message' : 'a notice'}.</p>
  {:else}
    <p class="muted">Everyone can make changes again straight away.</p>
  {/if}
  {#if maintConfirm?.from === 'form' && Object.keys(patch).length > 1}
    <p class="muted also">Your other changes are saved at the same time.</p>
  {:else if maintConfirm?.from === 'palette' && dirty}
    <p class="muted also">Only maintenance mode changes now. Your other unsaved edits stay in the form.</p>
  {/if}
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (maintConfirm = null)}>Cancel</Button>
    <Button variant={maintConfirm?.on ? 'danger' : 'primary'} loading={toggling} onclick={confirmMaintenance}>{maintConfirm?.on ? 'Turn on' : 'Turn off'}</Button>
  {/snippet}
</Dialog>

<style>
  form {
    display: grid;
    gap: var(--space-4);
    padding-bottom: var(--space-12);
  }
  form.enforce {
    padding-bottom: 0;
  }
  .over {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2) var(--space-3);
  }
  .sec {
    display: grid;
    gap: var(--space-5);
    padding: var(--space-6);
    scroll-margin-top: calc(var(--topbar-height) + var(--space-4));
  }
  .sec-head p {
    margin-top: var(--space-1);
    color: var(--text-muted);
    max-width: 70ch;
  }
  .sec-head.row {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: var(--space-4);
  }
  .two {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    gap: var(--space-5);
    align-items: start;
  }
  .stack {
    display: grid;
    gap: var(--space-4);
  }
  fieldset {
    margin: 0;
    padding: 0;
    border: 0;
    min-width: 0;
  }
  legend {
    padding: 0;
    font-weight: var(--weight-medium);
    margin-bottom: var(--space-1-5);
  }
  .legend-row {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin-bottom: var(--space-1-5);
  }
  .legend-row legend {
    margin: 0;
    float: left;
  }
  .legend-hint {
    color: var(--text-muted);
    font-size: var(--text-sm);
    margin: calc(var(--space-1) * -1) 0 var(--space-2-5);
  }
  .seg-wrap {
    display: flex;
  }
  .adm-seg :global(.icon) {
    vertical-align: -2px;
    margin-right: 2px;
  }
  .ferr {
    margin-top: var(--space-1-5);
    color: var(--danger);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }

  /* Radio cards */
  .indent {
    margin-left: var(--space-4);
    padding-left: var(--space-4);
    border-left: 2px solid var(--border);
  }
  .ttl {
    margin-top: var(--space-3);
  }
  :global(.narrow-field) {
    max-width: 280px;
  }

  /* Switch */
  .previews {
    display: grid;
    gap: var(--space-1);
  }
  .previews .legend-hint {
    margin: 0;
  }
  .switch:has(:disabled) {
    cursor: default;
    opacity: 0.6;
  }
  .switch {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2-5);
    font-weight: var(--weight-medium);
    cursor: pointer;
    width: fit-content;
  }
  .switch input {
    position: absolute;
    opacity: 0;
    width: 1px;
    height: 1px;
  }
  .track {
    position: relative;
    width: 36px;
    height: 20px;
    border-radius: var(--radius-full);
    background: var(--surface-3);
    border: 1px solid var(--control-border);
    transition: background-color var(--dur-2) var(--ease-out);
  }
  .track::after {
    content: '';
    position: absolute;
    top: 2px;
    left: 2px;
    width: 14px;
    height: 14px;
    border-radius: 50%;
    background: var(--text-muted);
    transition:
      translate var(--dur-2) var(--ease-out),
      background-color var(--dur-2) var(--ease-out);
  }
  .switch input:checked + .track {
    background: var(--accent-solid);
    border-color: var(--accent-solid);
  }
  .switch input:checked + .track::after {
    translate: 16px 0;
    background: var(--on-accent);
  }
  .switch input:focus-visible + .track {
    outline: 2px solid var(--focus);
    outline-offset: 2px;
  }
  .maint.on .switch input:checked + .track {
    background: var(--warn);
    border-color: var(--warn);
  }

  /* Branding preview: the same logo on both themes. */
  .brand-preview {
    display: grid;
    gap: var(--space-2);
    align-content: start;
  }
  .pv-label {
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }
  .pv {
    display: flex;
    align-items: center;
    min-width: 0;
    height: 52px;
    padding: 0 var(--space-4);
    border-radius: var(--radius-md);
    border: 1px solid var(--border);
    background: var(--surface);
    color: var(--text);
  }

  .banner-edit {
    display: grid;
    gap: var(--space-4);
  }
  .msg-field {
    position: relative;
  }
  .count {
    position: absolute;
    top: 0;
    right: 0;
    font-size: var(--text-xs);
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }
  .count.over {
    color: var(--warn);
  }
  .preview {
    display: grid;
    gap: var(--space-1-5);
  }
  .pv-empty {
    padding: var(--space-3);
    border: 1px dashed var(--border-strong);
    border-radius: var(--radius-md);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .domain-help {
    margin-top: var(--space-2);
    display: grid;
    gap: var(--space-1-5);
    color: var(--text-muted);
    font-size: var(--text-sm);
    max-width: 72ch;
  }
  .domain-help code {
    color: var(--text);
  }
  .maint.on {
    border-color: color-mix(in srgb, var(--warn) 55%, var(--border));
  }
  .maint-fields {
    margin-top: calc(var(--space-1) * -1);
  }
  .summary ul {
    margin: var(--space-1) 0 0;
    padding-left: var(--space-4);
  }
  .elsewhere {
    margin-bottom: var(--space-4);
  }
  .meta {
    font-size: var(--text-sm);
  }
  .meta a {
    margin-left: var(--space-1);
  }

  /* Save bar: appears when something changed. */
  .savebar {
    position: sticky;
    bottom: var(--space-4);
    z-index: 5;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    padding: var(--space-2-5) var(--space-3) var(--space-2-5) var(--space-4);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    background: var(--overlay);
    box-shadow: var(--shadow-3);
    opacity: 0;
    translate: 0 12px;
    pointer-events: none;
    transition:
      opacity var(--dur-2) var(--ease-out),
      translate var(--dur-2) var(--ease-out);
  }
  .savebar.show {
    opacity: 1;
    translate: 0 0;
    pointer-events: auto;
  }
  .savebar > span {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    font-weight: var(--weight-medium);
  }
  .sb-actions {
    display: flex;
    gap: var(--space-2);
  }

  /* Conflict review */
  .diff th[scope='row'] {
    background: none;
    font-size: var(--text-sm);
    color: var(--text);
    white-space: normal;
  }
  .diff td {
    color: var(--text-muted);
  }
  .diff td.changed {
    color: var(--text);
    font-weight: var(--weight-medium);
  }
  .diff tr.clash {
    background: var(--warn-soft);
  }
  .clash-tag {
    display: block;
    color: var(--warn);
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
  }
  .conflict-note {
    margin-top: var(--space-3);
    font-size: var(--text-sm);
  }

  @media (max-width: 900px) {
    .two {
      grid-template-columns: minmax(0, 1fr);
    }
    .sec {
      padding: var(--space-5) var(--space-4);
    }
  }
</style>
