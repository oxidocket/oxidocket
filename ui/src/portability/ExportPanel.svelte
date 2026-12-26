<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Export to an archive: start the job, follow it (it may wait for another
  // export or import), then download it (the button stays as a fallback).
  // The latest export is remembered per user until its archive expires, so
  // leaving and coming back (in any tab) offers it again.
  import { tick, untrack } from 'svelte';
  import Button from '../components/Button.svelte';
  import Icon from '../components/Icon.svelte';
  import JobProgress from './JobProgress.svelte';
  import { api } from '../lib/api.js';
  import { formatDateTime } from '../lib/format.js';
  import { localStore, recallExport, rememberExport, watchJob } from '../lib/portability/jobs.js';
  import { formatBytes } from '../routes/admin/lib/text.js';
  import { errorText } from '../state/issues.svelte.js';
  import { session } from '../state/session.svelte.js';

  /**
   * @type {{ start: (options: Record<string, boolean>) => Promise<{ job_id: string, download_url?: string }>,
   *          storageKey: string, options?: Array<{ id: string, label: string, hint?: string, sensitive?: boolean }>,
   *          buttonLabel?: string }}
   */
  let { start, storageKey, options = [], buttonLabel = 'Download archive' } = $props();

  const userId = $derived(session.user?.id ?? 'anon');
  // Every option starts unchecked (they are sensitive opt-ins).
  // svelte-ignore state_referenced_locally
  let chosen = $state(Object.fromEntries(options.map((o) => [o.id, false])));
  let job = $state(null);
  let downloadUrl = $state(null);
  let error = $state('');
  let starting = $state(false);
  let watcher = null;

  let saved = null;
  const remember = (v) => {
    saved = v;
    rememberExport(localStore(), userId, storageKey, v);
  };

  // Start the browser download (the Download button does the same).
  function download(url, filename) {
    const a = document.createElement('a');
    a.href = url;
    a.download = filename ?? '';
    document.body.append(a);
    a.click();
    a.remove();
  }

  let panel = $state(/** @type {HTMLElement|null} */ (null));
  /** The button you pressed is gone: the keyboard goes on with what came in its place. */
  async function goOn() {
    await tick();
    if (document.activeElement === document.body) panel?.querySelector('.done a, .row button')?.focus({ preventScroll: true });
  }

  function follow(jobId, url, auto = false) {
    watcher?.stop();
    downloadUrl = url ?? null;
    job = job ?? { id: jobId, status: 'queued', progress: 0 };
    watcher = watchJob({ api, id: jobId, onUpdate: (j) => (job = j) });
    watcher.promise.then(
      (j) => {
        if (auto) goOn();
        downloadUrl = j.result?.download_url ?? downloadUrl;
        if (j.status !== 'succeeded') return remember(null);
        remember({ ...saved, job_id: jobId, download_url: downloadUrl, expires_at: j.result?.expires_at });
        if (auto && downloadUrl) download(downloadUrl, j.result?.filename);
      },
      (e) => {
        error = errorText(e);
        job = null;
        remember(null);
        if (auto) goOn();
      },
    );
  }

  // Pick up an export started earlier in this tab (once per key; following
  // it must not re-run this as the job updates).
  $effect(() => {
    const [who, key] = [userId, storageKey];
    untrack(() => {
      const last = recallExport(localStore(), who, key);
      if (last) {
        saved = last;
        follow(last.job_id, last.download_url);
      }
    });
  });
  $effect(() => () => watcher?.stop());

  async function run() {
    starting = true;
    error = '';
    job = null;
    try {
      const started = await start({ ...chosen });
      remember(started);
      follow(started.job_id, started.download_url, true);
    } catch (e) {
      error = errorText(e);
    } finally {
      starting = false;
    }
  }

  function reset() {
    watcher?.stop();
    job = null;
    downloadUrl = null;
    remember(null);
    goOn();
  }

  const result = $derived(job?.status === 'succeeded' ? job.result : null);
  const busy = $derived(!!job && !['succeeded', 'failed', 'cancelled'].includes(job.status));
</script>

<div class="export" bind:this={panel}>
  {#if !job || job.status === 'cancelled'}
    {#if options.length}
      <div class="options">
        {#each options as o (o.id)}
          <label class="option" class:sensitive={o.sensitive}>
            <input type="checkbox" bind:checked={chosen[o.id]} />
            <span><strong>{o.label}</strong>{#if o.hint}<span class="hint">{o.hint}</span>{/if}</span>
          </label>
        {/each}
      </div>
    {/if}
    <div class="row">
      <Button icon="download" loading={starting} onclick={run}>{buttonLabel}</Button>
    </div>
  {:else if busy}
    <JobProgress {job} label="Export progress" />
  {:else if result}
    <div class="done" role="status">
      <Icon name="check-circle" size={18} />
      <div class="grow">
        <p class="file mono">{result.filename}</p>
        <p class="hint">{formatBytes(result.bytes)} · available until {formatDateTime(result.expires_at)} · only you can download it</p>
        {#each result.warnings ?? [] as w (w.code)}<p class="warn"><Icon name="alert" size={13} />{w.message}</p>{/each}
      </div>
      <Button variant="primary" icon="download" href={downloadUrl} download={result.filename}>Download</Button>
    </div>
    <button type="button" class="link" onclick={reset}>Export again</button>
  {:else if job.status === 'failed'}
    <JobProgress {job} label="Export progress" />
    <div class="row"><Button icon="refresh" onclick={run}>Try again</Button></div>
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</div>

<style>
  .export {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-3);
  }
  .options {
    display: grid;
    gap: var(--space-2);
  }
  .option {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .option input {
    margin-top: 3px;
  }
  .option span {
    display: grid;
  }
  .option.sensitive strong::after {
    content: ' · sensitive';
    color: var(--warn);
    font-weight: var(--weight-regular);
  }
  .hint {
    color: var(--text-muted);
    font-size: var(--text-xs);
  }
  .row {
    display: flex;
    gap: var(--space-2);
  }
  .done {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--surface-2);
  }
  .done > :global(.icon) {
    color: var(--accent);
    flex: none;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .file {
    margin: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--text-sm);
  }
  .done .hint {
    margin: 2px 0 0;
  }
  .warn {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    margin: var(--space-1) 0 0;
    color: var(--warn);
    font-size: var(--text-xs);
  }
  .link {
    justify-self: start;
    padding: 0;
    border: 0;
    background: none;
    color: var(--text-muted);
    font: inherit;
    font-size: var(--text-sm);
    text-decoration: underline;
    cursor: pointer;
  }
  .error {
    margin: 0;
    color: var(--danger);
    font-size: var(--text-sm);
  }
  @media (max-width: 560px) {
    .done {
      flex-wrap: wrap;
    }
  }
</style>
