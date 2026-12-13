<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Background jobs: queue health, a filterable list that refreshes itself,
  // and retry/cancel where the job's state allows it.
  import Button from '../../components/Button.svelte';
  import Select from '../../components/Select.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import Skeleton from '../../components/Skeleton.svelte';
  import EmptyState from '../../components/EmptyState.svelte';
  import Icon from '../../components/Icon.svelte';
  import JobDrawer from './parts/JobDrawer.svelte';
  import { api } from '../../lib/api.js';
  import { formatDateTime, relativeTime } from '../../lib/format.js';
  import { navigate } from '../../state/nav.svelte.js';
  import { toast } from '../../state/toasts.svelte.js';
  import { apiParams, filtersHref, isFiltered, parseFilters } from './lib/filters.js';
  import { fetchPage } from './lib/adminApi.js';
  import { createPager, infinite, poll } from './lib/pager.svelte.js';
  import { canCancel, canRetry, jobKind, jobState, JOB_FILTERS, JOB_STATUSES, progressPercent, STATUS_META } from './lib/jobs.js';
  import { formatCount, formatDuration } from './lib/text.js';

  /** @type {{ query: Record<string,string> }} */
  let { query } = $props();

  const PATH = '/admin/jobs';
  const REFRESH_MS = 5000;
  const filters = $derived(parseFilters(query, JOB_FILTERS));
  const href = (f, extra = {}) => filtersHref(PATH, f, JOB_FILTERS, extra);
  const setFilter = (patch) => navigate(href({ ...filters, ...patch }, { job: query.job }), { replace: true });

  const PAGE = 50;
  let stats = $state(null);
  // A filter change aborts the previous list request (see createPager).
  const pager = createPager((cursor, signal) => fetchPage('/admin/jobs', apiParams(filters, JOB_FILTERS), { cursor, signal, limit: PAGE }));
  const key = $derived(JSON.stringify(filters));
  $effect(() => {
    key;
    pager.reset();
    return () => pager.abort();
  });

  let statsCtrl = null;
  async function loadStats() {
    statsCtrl?.abort();
    statsCtrl = new AbortController();
    stats = await api.get('/admin/jobs/stats', { signal: statsCtrl.signal }).catch(() => stats);
  }
  $effect(() => {
    loadStats();
  });

  // Live-ish: one refresh at a time, the next scheduled after the last
  // finishes. The list refreshes in place only while just the first page is
  // showing, so it never yanks rows from under a scrolled list.
  let auto = $state(true);
  let refreshedAt = $state(Date.now());
  let clock = $state(Date.now());
  async function autoRefresh() {
    await Promise.all([loadStats(), pager.state.status === 'ready' && pager.state.items.length <= PAGE ? pager.refresh() : null]);
    refreshedAt = Date.now();
  }
  $effect(() => poll(autoRefresh, REFRESH_MS, () => auto));
  $effect(() => {
    const t = setInterval(() => (clock = Date.now()), 1000);
    return () => clearInterval(t);
  });
  /** The Refresh button: start over from the first page, whatever was loaded. */
  async function refresh() {
    await Promise.all([loadStats(), pager.reset()]);
    refreshedAt = Date.now();
  }

  // ---- actions
  let busy = $state(null);
  async function act(job, action) {
    busy = `${job.id}:${action}`;
    try {
      const updated = await api.post(`/admin/jobs/${encodeURIComponent(job.id)}/${action}`);
      pager.update((j) => (j.id === updated.id ? updated : j));
      toast.success(action === 'retry' ? `“${jobKind(job)}” is waiting to run again` : `Cancelled “${jobKind(job)}”`);
      loadStats();
      return updated;
    } catch (e) {
      toast.error(e.status === 409 ? `${e.message.replace(/\.?$/, '.')} The list has been refreshed.` : e.message);
      autoRefresh();
    } finally {
      busy = null;
    }
  }

  const openId = $derived(query.job ?? null);
  const kinds = $derived(stats?.by_kind ?? []);
  const unhandled = $derived(kinds.filter((k) => !k.handler_registered && (k.by_status.queued ?? 0) > 0));
</script>

<div class="adm-head">
  <div>
    <h2>Jobs</h2>
    <p>Work the server does in the background, like imports and exports. Failed jobs can be retried; waiting ones cancelled.</p>
  </div>
  <div class="adm-actions refresh">
    <label class="auto"><input type="checkbox" bind:checked={auto} /> Auto-refresh</label>
    <span class="muted when" aria-live="off">Updated {Math.max(0, Math.round((clock - refreshedAt) / 1000))}s ago</span>
    <Button size="sm" icon="refresh" variant="ghost" onclick={refresh} aria-label="Refresh now">Refresh</Button>
  </div>
</div>

{#if stats}
  <div class="health panel">
    <div><span class="k">Waiting</span><span class="v">{formatCount(stats.by_status.queued ?? 0)}</span><span class="s">{stats.oldest_queued_age_seconds > 0 ? `oldest for ${formatDuration(stats.oldest_queued_age_seconds)}` : stats.by_status.queued ? 'all due later' : 'nothing waiting'}</span></div>
    <div><span class="k">Running</span><span class="v">{formatCount(stats.by_status.running ?? 0)}</span><span class="s" class:warn={stats.expired_leases > 0}>{stats.expired_leases ? `${stats.expired_leases} lost their worker` : 'all healthy'}</span></div>
    <div><span class="k">Failed today</span><span class="v" class:bad={stats.failed_last_24h > 0}>{formatCount(stats.failed_last_24h)}</span><span class="s">in the last 24 hours</span></div>
    <div><span class="k">All jobs</span><span class="v">{formatCount(stats.total)}</span><span class="s">{kinds.length === 1 ? '1 kind' : `${kinds.length} kinds`}</span></div>
  </div>
{/if}

{#if unhandled.length}
  <div class="adm-note warn unhandled" role="note">
    <Icon name="alert" size={16} />
    <span>This server version can't run {unhandled.map((k) => jobKind(k)).join(', ')}. Those jobs wait until a server that can picks them up, or until you cancel them.</span>
  </div>
{/if}

<div class="adm-filters" role="search" aria-label="Filter jobs">
  <div class="adm-seg" role="group" aria-label="Status">
    <button type="button" aria-pressed={!filters.status} onclick={() => setFilter({ status: '' })}>All<span class="n">{stats ? formatCount(stats.total) : ''}</span></button>
    {#each JOB_STATUSES as s (s)}
      <button type="button" aria-pressed={filters.status === s} onclick={() => setFilter({ status: s })}>{STATUS_META[s].label}<span class="n">{stats ? formatCount(stats.by_status[s] ?? 0) : ''}</span></button>
    {/each}
  </div>
  <div class="kind">
    <Select label="Kind" hideLabel value={filters.kind} onchange={(e) => setFilter({ kind: e.currentTarget.value })} options={[{ value: '', label: 'Every kind' }, ...kinds.map((k) => ({ value: k.kind, label: `${jobKind(k)} (${k.total})` })), ...(filters.kind && !kinds.some((k) => k.kind === filters.kind) ? [{ value: filters.kind, label: filters.kind }] : [])]} />
  </div>
</div>

{#if pager.state.status === 'loading'}
  <div class="adm-table-wrap" aria-hidden="true">{#each { length: 4 } as _}<div class="sk"><Skeleton width="30%" /><Skeleton width="15%" /></div>{/each}</div>
{:else if pager.state.status === 'error' && !pager.state.items.length}
  <div class="panel">
    <EmptyState icon="alert" title="Jobs didn't load">
      {pager.state.error}
      {#snippet actions()}<Button icon="refresh" onclick={() => pager.reset()}>Try again</Button>{/snippet}
    </EmptyState>
  </div>
{:else if !pager.state.items.length}
  <div class="panel">
    <EmptyState icon="queue" title={isFiltered(filters, JOB_FILTERS) ? `No ${filters.status ? STATUS_META[filters.status].label.toLowerCase() : ''} jobs` : 'No background jobs yet'}>
      {isFiltered(filters, JOB_FILTERS) ? 'Nothing matches these filters right now.' : 'Jobs appear here when someone starts an import or export.'}
      {#snippet actions()}{#if isFiltered(filters, JOB_FILTERS)}<Button onclick={() => navigate(PATH, { replace: true })}>Show all jobs</Button>{/if}{/snippet}
    </EmptyState>
  </div>
{:else}
  <div class="adm-meta"><span>{pager.state.total != null ? `${formatCount(pager.state.total)} ${pager.state.total === 1 ? 'job' : 'jobs'}` : ''}</span></div>
  <div class="adm-table-wrap">
    <table class="adm-table">
      <caption class="visually-hidden">Jobs</caption>
      <thead>
        <tr>
          <th scope="col">Job</th>
          <th scope="col">Status</th>
          <th scope="col" class="hide-md">Progress</th>
          <th scope="col" class="hide-sm">Created</th>
          <th scope="col" class="actions"><span class="visually-hidden">Actions</span></th>
        </tr>
      </thead>
      <tbody>
        {#each pager.state.items as j (j.id)}
          {@const pct = progressPercent(j)}
          {@const st = jobState(j, clock)}
          <tr class:selected={openId === j.id}>
            <td class="kind">
              <a class="adm-rowlink" href={href(filters, { job: j.id })}>{jobKind(j)}</a>
              <span class="adm-sub">
                {j.creator ? `by ${j.creator.display_name || j.creator.username}` : 'System'}{j.attempts > 1 || j.status === 'failed' ? `, attempt ${j.attempts} of ${j.max_attempts}` : ''}
              </span>
            </td>
            <td>
              <Lozenge tone={st.tone}>{st.label}</Lozenge>
              {#if st.note}<span class="adm-sub">{st.note}</span>{/if}
            </td>
            <td class="prog-cell hide-md">
              {#if pct != null}
                <div class="prog" role="progressbar" aria-valuenow={pct} aria-valuemin="0" aria-valuemax="100" aria-label="{jobKind(j)} progress">
                  <span class="bar {j.status}" style:width="{pct}%"></span>
                </div>
                <span class="pct">{pct}%</span>
              {:else}
                <span class="muted">–</span>
              {/if}
            </td>
            <td class="hide-sm nowrap" title={formatDateTime(j.created_at)}>{relativeTime(j.created_at)}</td>
            <td class="actions">
              {#if canRetry(j)}<Button size="sm" icon="refresh" loading={busy === `${j.id}:retry`} onclick={() => act(j, 'retry')} aria-label="Retry {jobKind(j)}">Retry</Button>{/if}
              {#if canCancel(j)}<Button size="sm" variant="ghost" loading={busy === `${j.id}:cancel`} onclick={() => act(j, 'cancel')} aria-label="Cancel {jobKind(j)}">Cancel</Button>{/if}
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
  {#if pager.state.cursor}
    <div class="adm-more" {@attach infinite(() => pager.more())}>
      <Button loading={pager.state.status === 'more'} onclick={() => pager.more()}>Load more jobs</Button>
    </div>
  {/if}
{/if}

<JobDrawer id={openId} initial={pager.state.items.find((j) => j.id === openId) ?? null} onclose={() => navigate(href(filters))} onaction={act} />

<style>
  .refresh {
    align-items: center;
  }
  .auto {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }
  .auto input {
    accent-color: var(--accent-solid);
  }
  .when {
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
    min-width: 11ch;
  }
  .health {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    margin-bottom: var(--space-4);
  }
  .health > div {
    display: grid;
    padding: var(--space-4) var(--space-5);
  }
  .health > div + div {
    border-left: 1px solid var(--border);
  }
  .k {
    font-size: var(--text-xs);
    color: var(--text-muted);
  }
  .v {
    font-family: var(--font-display);
    font-size: var(--text-2xl);
    font-weight: var(--weight-semibold);
    font-variant-numeric: tabular-nums;
    letter-spacing: -0.02em;
  }
  .v.bad,
  .bad {
    color: var(--danger);
  }
  .s {
    font-size: var(--text-xs);
    color: var(--text-muted);
  }
  .s.warn {
    color: var(--warn);
  }
  .unhandled {
    margin-bottom: var(--space-4);
  }
  .adm-seg {
    flex-wrap: wrap;
  }
  .kind {
    flex: 0 1 260px;
  }
  .sk {
    display: flex;
    gap: var(--space-4);
    padding: var(--space-3);
    border-bottom: 1px solid var(--border);
  }
  .prog-cell {
    min-width: 150px;
    white-space: nowrap;
  }
  .prog {
    display: inline-block;
    vertical-align: middle;
    width: 96px;
    height: 6px;
    border-radius: var(--radius-full);
    background: var(--surface-3);
    overflow: hidden;
  }
  .bar {
    display: block;
    height: 100%;
    border-radius: inherit;
    background: var(--info);
    transition: width var(--dur-3) var(--ease-out);
  }
  .bar.succeeded {
    background: var(--accent);
  }
  .bar.failed {
    background: var(--danger);
  }
  .bar.cancelled {
    background: var(--warn);
  }
  .pct {
    margin-left: var(--space-2);
    font-size: var(--text-xs);
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }
  .actions :global(.btn + .btn) {
    margin-left: var(--space-1);
  }
  @media (max-width: 900px) {
    .health {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
    .health > div:nth-child(3) {
      border-left: 0;
    }
    .health > div:nth-child(n + 3) {
      border-top: 1px solid var(--border);
    }
  }
  .kind {
    overflow-wrap: anywhere;
  }
  @media (max-width: 1140px) {
    .hide-md {
      display: none;
    }
  }
  @media (max-width: 640px) {
    .hide-sm {
      display: none;
    }
  }
</style>
