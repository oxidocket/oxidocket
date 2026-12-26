<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // One background job: what it is, what state it's in and why, its payload,
  // result and last error.
  import { untrack } from 'svelte';
  import Drawer from '../../../components/Drawer.svelte';
  import Button from '../../../components/Button.svelte';
  import Lozenge from '../../../components/Lozenge.svelte';
  import Icon from '../../../components/Icon.svelte';
  import Skeleton from '../../../components/Skeleton.svelte';
  import Hint from './Hint.svelte';
  import { api, ApiError } from '../../../lib/api.js';
  import { formatDateTime, relativeTime } from '../../../lib/format.js';
  import { canCancel, canRetry, jobKind, jobState, payloadNote, progressPercent } from '../lib/jobs.js';

  /** @type {{ id: string|null, initial?: any, onclose: () => void, onaction: (job: any, action: 'retry'|'cancel') => Promise<any> }} */
  let { id, initial = null, onclose, onaction } = $props();

  let open = $state(false);
  let job = $state(null);
  let status = $state('idle');
  let busy = $state('');

  $effect(() => {
    open = !!id;
    if (!id) return;
    // Keyed on the id only: the list refreshing underneath must not refetch.
    const first = untrack(() => initial);
    job = first;
    status = first ? 'ready' : 'loading';
    const wanted = id;
    api
      .get(`/admin/jobs/${encodeURIComponent(id)}`)
      .then((j) => wanted === id && ((job = j), (status = 'ready')))
      .catch((e) => wanted === id && !job && (status = e instanceof ApiError && e.status === 404 ? 'missing' : 'error'));
  });

  async function act(action) {
    busy = action;
    const updated = await onaction(job, action);
    if (updated) job = updated;
    busy = '';
  }

  const json = (v) => JSON.stringify(v, null, 2);
  const pct = $derived(job ? progressPercent(job) : null);
</script>

<Drawer bind:open title={job ? jobKind(job) : 'Job'} {onclose} width={600}>
  {#if status === 'loading'}
    <Skeleton lines={6} />
  {:else if status === 'missing'}
    <p class="muted">This job no longer exists.</p>
  {:else if status === 'error' || !job}
    <p class="muted">This job didn't load. Close the panel and try again.</p>
  {:else}
    {@const st = jobState(job)}
    {@const note = payloadNote(job)}
    <div class="state">
      <Lozenge tone={st.tone}>{st.label}</Lozenge>
      {#if st.note}<span class="muted">{st.note}</span>{/if}
      {#if pct != null}<span class="muted">{pct}% done</span>{/if}
      {#if !job.handler_registered}<Lozenge tone="warn">No handler on this server</Lozenge>{/if}
    </div>
    <p class="hint"><Hint text={job.hint} /></p>

    {#if job.last_error}
      <section class="adm-block" aria-labelledby="jd-err">
        <h3 id="jd-err" class="err-title"><Icon name="alert" size={16} /> Last error</h3>
        <pre class="adm-json err">{job.last_error}</pre>
      </section>
    {/if}

    <section class="adm-block" aria-labelledby="jd-details">
      <h3 id="jd-details">Details</h3>
      <dl class="adm-dl">
        <dt>Attempts</dt><dd>{job.attempts} of {job.max_attempts}</dd>
        <dt>Created</dt><dd>{formatDateTime(job.created_at)}{job.creator ? ` by ${job.creator.display_name || job.creator.username}` : ''}</dd>
        <dt>{new Date(job.run_at) > new Date() ? 'Runs' : 'Ran'}</dt><dd title={formatDateTime(job.run_at)}>{relativeTime(job.run_at)}</dd>
        {#if job.finished_at}<dt>Finished</dt><dd>{formatDateTime(job.finished_at)}</dd>{/if}
        {#if job.locked_by}<dt>Worker</dt><dd class="mono">{job.locked_by}{job.locked_until ? `, lease until ${formatDateTime(job.locked_until)}` : ''}</dd>{/if}
        <dt>Kind</dt><dd class="mono">{job.kind}</dd>
        <dt>ID</dt><dd class="mono">{job.id}</dd>
      </dl>
    </section>

    <section class="adm-block" aria-labelledby="jd-payload">
      <h3 id="jd-payload">Payload</h3>
      {#if note}<p class="muted">{note}</p>{:else}<pre class="adm-json">{json(job.payload)}</pre>{/if}
    </section>

    {#if job.result != null}
      <section class="adm-block" aria-labelledby="jd-result">
        <h3 id="jd-result">Result</h3>
        <pre class="adm-json">{json(job.result)}</pre>
      </section>
    {/if}
  {/if}
  {#snippet footer()}
    {#if job && (canRetry(job) || canCancel(job))}
      {#if canCancel(job)}<Button variant="danger" loading={busy === 'cancel'} onclick={() => act('cancel')}>Cancel job</Button>{/if}
      {#if canRetry(job)}<Button variant="primary" icon="refresh" loading={busy === 'retry'} onclick={() => act('retry')}>Retry job</Button>{/if}
    {:else}
      <Button variant="ghost" onclick={() => (open = false)}>Close</Button>
    {/if}
  {/snippet}
</Drawer>

<style>
  .state {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
    margin-bottom: var(--space-2);
  }
  .hint {
    color: var(--text-muted);
    margin-bottom: var(--space-2);
  }
  .err-title {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    color: var(--danger);
  }
  pre.err {
    border-color: color-mix(in srgb, var(--danger) 40%, var(--border));
    background: var(--danger-soft);
    color: var(--text);
  }
</style>
