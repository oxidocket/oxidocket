<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Import, in three steps: upload (with progress; nothing is imported yet),
  // review the dry run and make the decisions it needs (every change is
  // dry-run again at once), then apply (one transaction, followed live) and
  // see what was imported. The URL holds the upload (`/admin/data/<id>`)
  // and the running apply (`?job=`), so a reload picks up where you were.
  import { tick, untrack } from 'svelte';
  import Button from '../components/Button.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Icon from '../components/Icon.svelte';
  import Input from '../components/Input.svelte';
  import Select from '../components/Select.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import DropZone from './DropZone.svelte';
  import JobProgress from './JobProgress.svelte';
  import PlanReview from './PlanReview.svelte';
  import { api } from '../lib/api.js';
  import { watchJob } from '../lib/portability/jobs.js';
  import { applyState, checkedKey, freshChoices, optionsFor, plainMessage, resultRows, sniffMismatch, spaceOwner, uploadErrorText } from '../lib/portability/plan.js';
  import { confirmAction } from '../state/confirm.svelte.js';
  import { session } from '../state/session.svelte.js';
  import { errorText } from '../state/issues.svelte.js';
  import { toast } from '../state/toasts.svelte.js';
  import { loadProjects } from '../state/projects.svelte.js';
  import { loadSpaces, mySpace } from '../state/spaces.svelte.js';
  import { basePath } from '../lib/pages/paths.js';

  /** @type {{ importId: string|null, jobId: string|null, go: (href: string, opts?: any) => void }} */
  let { importId, jobId, go } = $props();

  const KINDS = [
    { id: 'project', title: 'Project archive', icon: 'projects', text: 'One or more projects, or a personal project, exported from OxiDocket (.tar.zst).', accept: '.zst,.tar.zst,application/zstd', path: '/projects/import' },
    { id: 'instance', title: 'Whole instance', icon: 'server', text: 'An instance export: every user, project and setting (.tar.zst).', accept: '.zst,.tar.zst,application/zstd', path: '/admin/import' },
    { id: 'jira', title: 'Jira project', icon: 'ticket', text: 'Jira’s REST search JSON (recommended) or its CSV export.', accept: '.json,.csv,application/json,text/csv', path: '/projects/import/jira' },
  ];
  const LOCALES = [{ value: '', label: 'English' }, ...['de', 'fr', 'es', 'it', 'nl', 'pt'].map((l) => ({ value: l, label: l }))];

  let kind = $state('project');
  let file = $state(null);
  let dateFormat = $state('');
  let locale = $state('');
  let fraction = $state(0);
  let uploading = $state(false);
  let uploadError = $state('');
  let uploadCtrl = null;

  let plan = $state.raw(null);
  // The plan as uploaded (no options): it decides where each person is listed.
  let basePlan = $state.raw(null);
  let uploadNote = $state('');
  /** @type {HTMLElement} */ let uploadActions = $state();
  let loadError = $state(null);
  let checking = $state(false);
  let optionError = $state('');
  let choices = $state(freshChoices());
  // The choices the shown plan was checked with: Import waits until the
  // current ones have been dry-run (a key still being typed is not checked).
  const EMPTY = checkedKey(freshChoices());
  let checked = $state(EMPTY);
  const unchecked = $derived(checkedKey(choices) !== checked);
  let job = $state(null);
  let applying = $state(false);
  let applyError = $state('');
  /** @type {HTMLElement} */ let heading = $state();

  const chosenKind = $derived(KINDS.find((k) => k.id === kind));
  const gate = $derived(plan ? applyState(plan) : null);
  const step = $derived(job?.status === 'succeeded' ? 'done' : job ? 'applying' : importId ? 'review' : 'upload');
  // After the route moves focus to the page heading (a path change), take it
  // to this step's heading: that is where the reader continues.
  // (The route focuses its h1 after its own tick and announces 50 ms later.)
  const focusHeading = () => tick().then(() => setTimeout(() => heading?.focus(), 60));

  // ---------------------------------------------------------------- upload

  async function upload() {
    if (!file) return;
    // The wrong kind of file is caught here, before sending it all.
    const wrong = sniffMismatch(new Uint8Array(await file.slice(0, 512).arrayBuffer()), kind);
    if (wrong) return void ((uploadError = wrong), (uploadNote = ''));
    uploading = true;
    uploadError = '';
    uploadNote = '';
    fraction = 0;
    uploadCtrl = new AbortController();
    const form = new FormData();
    form.append('file', file);
    let path = chosenKind.path;
    if (kind === 'jira') {
      const q = new URLSearchParams(Object.entries({ date_format: dateFormat.trim(), locale }).filter(([, v]) => v));
      if (q.size) path += `?${q}`;
    }
    try {
      const p = await api.upload(path, form, { onProgress: (f) => (fraction = f), signal: uploadCtrl.signal });
      plan = p;
      basePlan = p;
      choices = freshChoices();
      checked = EMPTY;
      go(`/admin/data/${p.id}`);
      focusHeading();
    } catch (e) {
      if (e?.name === 'AbortError') {
        uploadNote = 'Upload canceled.';
        uploading = false;
        // Back to the button that starts it again.
        tick().then(() => uploadActions?.querySelector('button')?.focus());
      } else {
        authFailed = e?.status === 401;
        uploadError = uploadErrorText(e, kind);
      }
    } finally {
      uploading = false;
    }
  }

  // ---------------------------------------------------------------- review

  // The reviewer's choices are kept for this tab, per upload, so a reload
  // shows the same review.
  const choicesKey = (id) => `oxidocket.import.${id}`;
  $effect(() => {
    const id = plan?.id;
    const c = $state.snapshot(choices);
    try {
      if (id) sessionStorage.setItem(choicesKey(id), JSON.stringify(c));
    } catch {
      /* not kept */
    }
  });

  // An upload from the URL (a reload, or a link): its plan, with the
  // choices made earlier in this tab dry-run again.
  $effect(() => {
    const id = importId;
    if (!id) return void ((plan = null), (job = null));
    if (untrack(() => plan?.id) === id) return;
    loadError = null;
    api.get(`/imports/${encodeURIComponent(id)}`).then(
      (p) => {
        let saved = null;
        try {
          saved = JSON.parse(sessionStorage.getItem(choicesKey(id)) ?? 'null');
        } catch {
          /* none */
        }
        choices = saved ? { ...freshChoices(), ...saved } : freshChoices();
        checked = EMPTY;
        plan = p;
        basePlan = p;
        if (saved && (Object.keys(saved.keys).length || Object.keys(saved.mapping).length)) replan();
      },
      (e) => (loadError = e),
    );
  });

  // A 401 (session expired) opens the sign-in dialog; once signed in again,
  // the error it left here is stale.
  let authFailed = false;
  $effect(() => {
    if (session.expired) return;
    untrack(() => {
      if (!authFailed) return;
      authFailed = false;
      uploadError = optionError = applyError = '';
    });
  });

  let replanSeq = 0;
  /** Dry-run the current choices (writes nothing). */
  async function replan() {
    if (!plan) return;
    const seq = ++replanSeq;
    const sent = checkedKey(choices);
    checking = true;
    optionError = '';
    try {
      const p = await api.post(`/imports/${plan.id}/plan`, optionsFor(choices, plan.projects.length));
      if (seq === replanSeq) ((plan = p), (checked = sent));
    } catch (e) {
      if (seq === replanSeq) ((authFailed = e?.status === 401), (optionError = errorText(e)));
    } finally {
      if (seq === replanSeq) checking = false;
    }
  }

  async function discard() {
    const yes = await confirmAction({ title: 'Discard this upload?', body: 'Nothing has been imported from it. You can upload the file again later.', confirmLabel: 'Discard upload', danger: true });
    if (!yes) return;
    try {
      await api.delete(`/imports/${plan.id}`);
      toast.success('Upload discarded');
      plan = null;
      file = null;
      go('/admin/data');
    } catch (e) {
      toast.error(`The upload wasn't discarded: ${errorText(e)}`);
    }
  }

  // ----------------------------------------------------------------- apply

  let watcher = null;
  function follow(id) {
    watcher?.stop();
    job = job?.id === id ? job : { id, status: 'queued', progress: 0 };
    watcher = watchJob({ api, id, onUpdate: (j) => (job = j) });
    watcher.promise.then(
      async (j) => {
        if (j.status === 'succeeded') {
          loadProjects({ force: true });
          loadSpaces({ force: true });
          return focusHeading();
        }
        // Failed: back to the review of the same choices, which shows why
        // (last_failure) and what to change, or offers a retry.
        job = null;
        applyError = j.last_error ?? '';
        go(`/admin/data/${plan?.id ?? importId}`, { replace: true });
        if (!plan) plan = await api.get(`/imports/${importId}`).catch(() => null);
        await replan();
        focusHeading();
      },
      () => (job = null),
    );
  }
  // A running apply from the URL (a reload): follow it.
  $effect(() => {
    const id = jobId;
    untrack(() => id && job?.id !== id && follow(id));
  });
  $effect(() => () => watcher?.stop());

  async function apply(retry = false) {
    applying = true;
    applyError = '';
    try {
      const started = await api.post(`/imports/${plan.id}/apply`, optionsFor(choices, plan.projects.length, { retry, seen: plan }));
      follow(started.job_id);
      go(`/admin/data/${plan.id}?job=${started.job_id}`, { replace: true });
      focusHeading();
    } catch (e) {
      if (e?.status === 409 || e?.status === 422) {
        // Something changed since the review (or the same plan failed before):
        // check again; the review then says exactly what.
        applyError = e.status === 409 ? errorText(e) : 'Not imported: something changed here since you reviewed the plan. The problems are listed below.';
        await replan();
      } else ((authFailed = e?.status === 401), (applyError = errorText(e)));
      // The message and the new plan are up there, not at the button.
      if (!authFailed) focusHeading();
    } finally {
      applying = false;
    }
  }

  function startOver() {
    watcher?.stop();
    job = null;
    plan = null;
    file = null;
    go('/admin/data');
    focusHeading();
  }

  const result = $derived(job?.status === 'succeeded' ? job.result : null);
  // A space that came by itself: who has it now, and what can still be done.
  const owner = $derived(spaceOwner(plan, result));
  const isOwn = $derived(!!owner && owner.id === session.user?.id);
  const notes = $derived((result?.warnings ?? []).filter((w) => !(owner && w.code === 'space_owner_inactive')));
  /** So many names stand in the result unfolded. */
  const FEW = 10;
  const STEPS = [
    ['upload', 'Upload'],
    ['review', 'Review'],
    ['applying', 'Import'],
  ];
  const stepIndex = $derived(step === 'done' ? 3 : STEPS.findIndex(([s]) => s === step));
</script>

{#snippet names(list)}<ul class="names">{#each list as d (d)}<li>{d}</li>{/each}</ul>{/snippet}

<div class="wizard">
  <ol class="steps" aria-label="Import steps">
    {#each STEPS as [id, label], i (id)}
      <li class:current={stepIndex === i} class:past={stepIndex > i} aria-current={stepIndex === i ? 'step' : undefined}>
        <span class="dot">{#if stepIndex > i}<Icon name="check" size={12} />{:else}{i + 1}{/if}</span>{label}
      </li>
    {/each}
  </ol>

  {#if step === 'upload'}
    <h4 bind:this={heading} tabindex="-1">What are you importing?</h4>
    <div class="kinds" role="radiogroup" aria-label="Kind of import">
      {#each KINDS as k (k.id)}
        <label class="kind" class:on={kind === k.id}>
          <input type="radio" name="import-kind" value={k.id} bind:group={kind} disabled={uploading} />
          <Icon name={k.icon} size={18} />
          <span><strong>{k.title}</strong><span class="muted">{k.text}</span></span>
        </label>
      {/each}
    </div>
    {#if kind === 'jira'}
      <div class="jira">
        <Input label="Date format" bind:value={dateFormat} optional placeholder="%d.%m.%Y %H:%M" hint="Only if Jira's dates aren't recognized (a strftime pattern)." />
        <Select label="Month names" bind:value={locale} options={LOCALES} />
      </div>
    {/if}
    <DropZone {file} accept={chosenKind.accept} hint="Nothing is imported until you review the plan and apply it." disabled={uploading} onpick={(f) => ((file = f), (uploadError = ''), (uploadNote = ''))} />
    {#if uploading}
      <div class="uploading">
        <div class="bar" role="progressbar" aria-label="Upload progress" aria-valuemin="0" aria-valuemax="100" aria-valuenow={Math.round(fraction * 100)}><span style:width="{fraction * 100}%"></span></div>
        <p class="muted" aria-live="polite">{fraction < 1 ? `Uploading… ${Math.round(fraction * 100)}%` : 'Checking the archive (dry run)…'}</p>
      </div>
    {/if}
    {#if uploadError}<p class="error" role="alert">{uploadError}</p>{/if}
    <p class="muted note" role="status">{uploadNote}</p>
    <div class="actions" bind:this={uploadActions}>
      {#if uploading}
        <Button variant="ghost" onclick={() => uploadCtrl?.abort()}>Cancel upload</Button>
      {:else}
        <Button variant="primary" icon="arrow-right" disabled={!file} onclick={upload}>Upload and check</Button>
      {/if}
    </div>
  {:else if step === 'review'}
    <h4 bind:this={heading} tabindex="-1">Review the plan</h4>
    {#if loadError}
      <EmptyState compact icon="alert" title={loadError.status === 404 ? 'This upload is gone' : 'The plan didn’t load'}>
        {loadError.status === 404 ? 'It may have expired or been discarded. Upload the file again.' : errorText(loadError)}
        {#snippet actions()}<Button onclick={startOver}>Start a new import</Button>{/snippet}
      </EmptyState>
    {:else if !plan}
      <Skeleton lines={8} />
    {:else}
      {#if applyError}<p class="error" role="alert">{applyError}</p>{/if}
      <PlanReview {plan} base={basePlan?.id === plan.id ? basePlan : plan} bind:choices {checking} onchange={replan} />
      {#if optionError}<p class="error" role="alert">{optionError}</p>{/if}
      <div class="actions sticky">
        <Button variant="ghost" icon="trash" onclick={discard} disabled={applying}>Discard upload</Button>
        <span class="grow muted" role="status">{checking || unchecked ? 'Checking your changes…' : gate?.reason}</span>
        {#if gate?.retry}
          <Button variant="primary" icon="refresh" loading={applying} disabled={checking || unchecked} onclick={() => apply(true)}>Retry as is</Button>
        {:else}
          <Button variant="primary" icon="download" loading={applying} disabled={!gate?.can || checking || unchecked} onclick={() => apply(false)}>Import</Button>
        {/if}
      </div>
    {/if}
  {:else if step === 'applying'}
    <h4 bind:this={heading} tabindex="-1">Importing</h4>
    <p class="muted">It runs in one transaction: everything is imported, or nothing. You can leave this page; the import continues.</p>
    <JobProgress {job} label="Import progress" />
  {:else if result}
    <h4 bind:this={heading} tabindex="-1"><Icon name="check-circle" size={18} /> Imported</h4>
    {#if owner}
      <p class="arrived">
        {#if isOwn}The personal project is yours.
        {:else if owner.isNew}The personal project belongs to the new account <strong>{owner.username}</strong>. Nobody can sign on to it until you activate it and set a password. To give the project to someone else, leave the account inactive: after 7 days you can do that under Administration › Personal projects.
        {:else}The personal project belongs to {#if owner.username}<strong>{owner.username}</strong>{:else}the account you chose{/if}.{/if}
      </p>
    {/if}
    <div class="actions">
      {#each result.projects ?? [] as p (p.id ?? p.key)}<Button href="/projects/{encodeURIComponent(p.key)}" icon="arrow-right">Open {p.key}</Button>{/each}
      {#if isOwn && mySpace()}
        <Button href={basePath({ space: mySpace().name })} icon="arrow-right">Open your personal project</Button>
      {:else if owner && !isOwn}
        <Button href="/admin/users?user={encodeURIComponent(owner.id)}" icon="arrow-right">Open the account</Button>
        <Button href="/admin/spaces" variant="ghost">See all personal projects</Button>
      {/if}
      <Button variant="ghost" onclick={startOver}>Import something else</Button>
    </div>
    {#if notes.length}
      <ul class="notes">{#each notes as w, i (i)}<li><Icon name="info" size={13} /><span>{plainMessage(w.message, { done: true })}</span></li>{/each}</ul>
    {/if}
    <dl class="result">
      {#each resultRows(result) as r (r.label)}
        <div><dt>{r.label}</dt><dd>{r.value}{#if r.hint}<span class="muted"> · {r.hint}</span>{/if}{#if r.detail?.length > FEW}<details><summary>Show the names</summary>{@render names(r.detail)}</details>{:else if r.detail}{@render names(r.detail)}{/if}</dd></div>
      {/each}
    </dl>
  {/if}
</div>

<style>
  .wizard {
    display: grid;
    gap: var(--space-4);
  }
  .steps {
    display: flex;
    gap: var(--space-4);
    margin: 0;
    padding: 0;
    list-style: none;
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .steps li {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
  }
  .steps li.current {
    color: var(--text);
    font-weight: var(--weight-semibold);
  }
  .dot {
    display: grid;
    place-items: center;
    width: 22px;
    height: 22px;
    border-radius: 50%;
    background: var(--surface-3);
    font-size: var(--text-xs);
  }
  .current .dot {
    background: var(--accent-solid);
    color: var(--on-accent);
  }
  .past .dot {
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  h4 {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin: 0;
    font-size: var(--text-lg);
  }
  h4:focus {
    outline: none;
  }
  .kinds {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
    gap: var(--space-2);
  }
  .kind {
    position: relative;
    display: flex;
    gap: var(--space-2-5);
    padding: var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    cursor: pointer;
  }
  .kind.on {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .kind:focus-within {
    box-shadow: 0 0 0 3px var(--focus);
  }
  .kind input {
    position: absolute;
    opacity: 0;
  }
  .kind span {
    display: grid;
    gap: 2px;
    font-size: var(--text-sm);
  }
  .muted {
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .kind .muted {
    font-size: var(--text-xs);
  }
  .jira {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
    gap: var(--space-3);
  }
  .uploading {
    display: grid;
    gap: var(--space-1-5);
  }
  .uploading p {
    margin: 0;
  }
  .bar {
    height: 6px;
    overflow: hidden;
    border-radius: var(--radius-full);
    background: var(--surface-3);
  }
  .bar span {
    display: block;
    height: 100%;
    background: var(--accent);
    transition: width var(--dur-2) var(--ease-out);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
  .actions.sticky {
    position: sticky;
    bottom: 0;
    z-index: 1;
    padding: var(--space-3) 0;
    border-top: 1px solid var(--border);
    background: var(--bg);
  }
  .grow {
    flex: 1;
    text-align: right;
  }
  .error {
    margin: 0;
    color: var(--danger);
    font-size: var(--text-sm);
  }
  .result {
    display: grid;
    gap: var(--space-1);
    margin: 0;
  }
  .result div {
    display: flex;
    gap: var(--space-3);
    padding: var(--space-1-5) 0;
    border-bottom: 1px solid var(--border);
    font-size: var(--text-sm);
  }
  .result dt {
    width: 160px;
    flex: none;
    color: var(--text-muted);
  }
  .result dd {
    margin: 0;
  }
  .arrived {
    max-width: 70ch;
    margin: 0;
    font-size: var(--text-sm);
  }
  .notes {
    display: grid;
    gap: var(--space-1);
    margin: 0;
    padding: 0;
    list-style: none;
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .notes li {
    display: flex;
    gap: var(--space-1-5);
  }
  @media (max-width: 560px) {
    .grow {
      flex-basis: 100%;
      text-align: left;
    }
    .result div {
      flex-direction: column;
      gap: 0;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .bar span {
      transition: none;
    }
  }
  .result summary {
    color: var(--text-muted);
    cursor: pointer;
  }
  .names {
    margin: 0.25rem 0 0;
    padding-left: 1.1rem;
    font-size: 0.875rem;
  }
  .note {
    margin: 0;
  }
</style>
