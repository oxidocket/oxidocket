<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Overview: the doctor's verdict first (what needs attention, worst first,
  // with what to do about it), then the instance's vital signs.
  import Button from '../../components/Button.svelte';
  import Icon from '../../components/Icon.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import Skeleton from '../../components/Skeleton.svelte';
  import EmptyState from '../../components/EmptyState.svelte';
  import Hint from './parts/Hint.svelte';
  import { api } from '../../lib/api.js';
  import { formatDateTime, relativeTime } from '../../lib/format.js';
  import { formatBytes, formatCount, formatDuration, plural } from './lib/text.js';
  import { checkAction, docsUrl } from './lib/doctor.js';
  import IconButton from '../../components/IconButton.svelte';
  import { copyText } from '../../lib/clipboard.js';

  const RANK = { fail: 0, warn: 1, ok: 2 };
  const GLYPH = { ok: 'check', warn: 'alert', fail: 'x' };
  const TONE = { ok: 'accent', warn: 'warn', fail: 'danger' };
  const STATUS_LABEL = { ok: 'Passing', warn: 'Warning', fail: 'Needs fixing' };

  let report = $state(null);
  let system = $state(null);
  let status = $state('loading');
  let checking = $state(false);
  let showPassing = $state(false);

  // Docs links appear only when the server says where its docs live.
  let meta = $state(null);
  const docsRoot = $derived(meta?.docs_url ?? null);

  async function load() {
    checking = true;
    try {
      [report, system, meta] = await Promise.all([api.get('/admin/system/health-checks'), api.get('/admin/system'), api.get('/meta').catch(() => null)]);
      status = 'ready';
    } catch {
      if (!report) status = 'error';
    } finally {
      checking = false;
    }
  }
  $effect(() => {
    load();
  });

  const checks = $derived(
    (report?.checks ?? []).map((c) => ({ ...c, action: checkAction(c) })).sort((a, b) => RANK[a.status] - RANK[b.status] || a.title.localeCompare(b.title)),
  );
  const problems = $derived(checks.filter((c) => c.status !== 'ok'));
  const passing = $derived(checks.filter((c) => c.status === 'ok'));
  const verdict = $derived(report?.status ?? 'ok');
  const headline = $derived.by(() => {
    if (!problems.length) return 'All good';
    const fix = report.fail ? `${plural(report.fail, 'thing needs', 'things need')} fixing` : '';
    const look = report.warn ? plural(report.warn, 'thing to look at', 'things to look at') : '';
    return fix && look ? `${fix}, ${report.warn} to look at` : fix || look;
  });
  const jobs = $derived(system?.jobs);
  const pendingMigrations = $derived(system?.migrations?.pending?.length ?? 0);
</script>

{#snippet check(c)}
  {@const url = docsUrl(c.docs, docsRoot)}
  <li class="check {c.status}">
    <span class="glyph" aria-hidden="true"><Icon name={GLYPH[c.status]} size={15} /></span>
    <div class="what">
      <div class="title">
        <strong>{c.title}</strong>
        {#if c.status !== 'ok'}<Lozenge tone={TONE[c.status]}>{STATUS_LABEL[c.status]}</Lozenge>{/if}
        <span class="visually-hidden">{c.status === 'ok' ? 'Passing.' : ''}</span>
      </div>
      <p class="hint"><Hint text={c.hint} /></p>
      {#if c.snippet && c.status !== 'ok'}
        <div class="snippet">
          <pre><code>{c.snippet}</code></pre>
          <IconButton icon="copy" label="Copy the fix for {c.title}" size="sm" variant="secondary" onclick={() => copyText(c.snippet, 'Copied')} />
        </div>
      {/if}
    </div>
    {#if c.status !== 'ok' && (c.action || url)}
      <div class="next">
        {#if c.action}<Button size="sm" href={c.action.href}>{c.action.label}</Button>{/if}
        {#if url}
          <a class="learn" href={url} target="_blank" rel="noopener noreferrer" data-native>Learn more<span class="visually-hidden"> about {c.title} (opens in a new tab)</span> <Icon name="external" size={13} /></a>
        {/if}
      </div>
    {/if}
  </li>
{/snippet}

{#if status === 'loading'}
  <div class="docket skeleton panel" aria-busy="true" aria-label="Running health checks">
    <div class="stub"><Skeleton width="44px" height="44px" circle /></div>
    <div class="ticket"><Skeleton width="40%" height="28px" /><div style="height:10px"></div><Skeleton width="65%" /></div>
  </div>
{:else if status === 'error'}
  <div class="panel">
    <EmptyState icon="alert" title="The health checks didn't load">
      The server didn't answer the doctor. Try again; if it keeps failing, check the server logs.
      {#snippet actions()}<Button icon="refresh" onclick={load}>Try again</Button>{/snippet}
    </EmptyState>
  </div>
{:else}
  <section class="docket panel {verdict}" class:good={!problems.length} aria-labelledby="verdict">
    <div class="stub" aria-hidden="true">
      <span class="seal"><Icon name={GLYPH[verdict]} size={problems.length ? 30 : 40} /></span>
    </div>
    <div class="ticket">
      <h2 id="verdict">{headline}{problems.length ? '' : '.'}</h2>
      <p>
        {#if problems.length}
          {plural(report.ok, 'check passes', 'checks pass')}. Start with the first one below; each says what to do.
        {:else}
          Nothing needs your attention. All {report.checks.length} health checks pass.
        {/if}
        <span class="checked" title={formatDateTime(report.checked_at)}>Checked {relativeTime(report.checked_at)}.</span>
      </p>
    </div>
    <div class="again">
      <Button icon="refresh" loading={checking} onclick={load}>Check again</Button>
    </div>
  </section>

  {#if problems.length}
    <ul class="checks panel" role="list" aria-label="Checks that need attention">
      {#each problems as c (c.id)}{@render check(c)}{/each}
    </ul>
  {/if}
  {#if passing.length}
    <div class="passing">
      <button type="button" class="toggle" aria-expanded={showPassing} onclick={() => (showPassing = !showPassing)}>
        <Icon name="chevron-right" size={14} class="chev" />
        {plural(passing.length, 'passing check')}
      </button>
      {#if showPassing}
        <ul class="checks panel quiet" role="list" aria-label="Passing checks">
          {#each passing as c (c.id)}{@render check(c)}{/each}
        </ul>
      {/if}
    </div>
  {/if}

  {#if system}
    <section class="vitals" aria-labelledby="vitals-title">
      <h2 id="vitals-title">Vital signs</h2>
      <div class="spec panel">
        <div class="group">
          <h3><Icon name="server" size={15} /> Server</h3>
          <dl>
            <div><dt>Version</dt><dd class="big">{system.version}</dd></div>
            <div><dt>Up for</dt><dd class="big" title="Since {formatDateTime(system.started_at)}">{formatDuration(system.uptime_seconds)}</dd><dd class="sub">on pod <span class="mono">{system.pod}</span></dd></div>
            <div class="wide"><dt>Public URL</dt><dd class="mono url">{system.public_url}</dd></div>
          </dl>
        </div>
        <div class="group">
          <h3><Icon name="database" size={15} /> Database</h3>
          <dl>
            <div><dt>Size</dt><dd class="big">{formatBytes(system.database.size_bytes)}</dd><dd class="sub">PostgreSQL {system.database.server_version.split(' ')[0]}</dd></div>
            <div>
              <dt>Migrations</dt>
              <dd class="big">{system.migrations.applied.length}</dd>
              <dd class="sub">{pendingMigrations ? `${pendingMigrations} pending` : 'applied, none pending'}</dd>
            </div>
          </dl>
        </div>
        <div class="group">
          <h3><Icon name="people" size={15} /> People</h3>
          <dl>
            <div><dt>Users</dt><dd class="big"><a href="/admin/users">{formatCount(system.counts.users.active)}</a></dd><dd class="sub">active · {formatCount(system.counts.users.inactive)} deactivated</dd></div>
            <div><dt>Administrators</dt><dd class="big"><a href="/admin/users?role=admin">{formatCount(system.counts.users.admins)}</a></dd></div>
            <div><dt>Signed on now</dt><dd class="big"><a href="/admin/sessions">{formatCount(system.counts.active_sessions)}</a></dd><dd class="sub">{plural(system.counts.active_api_tokens, 'API token')} active</dd></div>
          </dl>
        </div>
        <div class="group">
          <h3><Icon name="projects" size={15} /> Work</h3>
          <dl>
            <div><dt>Projects</dt><dd class="big">{formatCount(system.counts.projects)}</dd><dd class="sub">{formatCount(system.counts.archived_projects)} archived</dd></div>
            {#if system.counts.issues != null}<div><dt>Issues</dt><dd class="big">{formatCount(system.counts.issues)}</dd></div>{/if}
          </dl>
        </div>
        <div class="group">
          <h3><Icon name="queue" size={15} /> Job queue</h3>
          <dl>
            <div><dt>Waiting</dt><dd class="big"><a href="/admin/jobs?status=queued">{formatCount(jobs.by_status.queued ?? 0)}</a></dd><dd class="sub">{jobs.oldest_queued_age_seconds > 0 ? `oldest for ${formatDuration(jobs.oldest_queued_age_seconds)}` : jobs.by_status.queued ? 'all due later' : 'none waiting'}</dd></div>
            <div><dt>Running</dt><dd class="big"><a href="/admin/jobs?status=running">{formatCount(jobs.by_status.running ?? 0)}</a></dd>{#if jobs.expired_leases}<dd class="sub warn">{jobs.expired_leases} lost their worker</dd>{/if}</div>
            <div><dt>Failed today</dt><dd class="big" class:bad={jobs.failed_last_24h > 0}><a href="/admin/jobs?status=failed">{formatCount(jobs.failed_last_24h)}</a></dd><dd class="sub">in the last 24 hours</dd></div>
          </dl>
        </div>
        <div class="group subsystems">
          <h3><Icon name="settings" size={15} /> Configuration</h3>
          <ul role="list">
            <li><Lozenge tone={system.subsystems.secret_key_configured ? 'accent' : 'warn'}>Secret key {system.subsystems.secret_key_configured ? 'set' : 'missing'}</Lozenge></li>
            <li><Lozenge tone={system.subsystems.redis_configured ? 'accent' : 'neutral'}>Redis {system.subsystems.redis_configured ? 'on' : 'off'}</Lozenge></li>
            <li><Lozenge tone={system.subsystems.metrics_enabled ? 'accent' : 'neutral'}>Metrics {system.subsystems.metrics_enabled ? (system.subsystems.metrics_token_configured ? 'on, token set' : 'on, no token') : 'off'}</Lozenge></li>
            <li><Lozenge tone={system.subsystems.signup.enabled ? 'info' : 'neutral'}>Sign-up {system.subsystems.signup.enabled ? system.subsystems.signup.mode : 'off'}</Lozenge></li>
            <li><Lozenge tone={system.subsystems.maintenance_mode ? 'warn' : 'neutral'}>Maintenance {system.subsystems.maintenance_mode ? 'on' : 'off'}</Lozenge></li>
            <li><Lozenge tone="neutral">{system.subsystems.workers_per_pod} workers per pod</Lozenge></li>
            {#if system.subsystems.sso_providers?.total > 0}
              {@const sso = system.subsystems.sso_providers}
              <li><Lozenge tone={sso.enabled ? 'info' : 'neutral'}>{sso.enabled ? `${sso.enabled} of ${sso.total}` : `${sso.total}`} SSO {sso.total === 1 ? 'provider' : 'providers'}{sso.enabled ? ' on' : ', all off'}</Lozenge></li>
            {/if}
          </ul>
        </div>
      </div>
    </section>
  {/if}
{/if}

<style>
  /* The verdict is a docket: a ticket with a perforated tear-off stub. */
  .docket {
    --tone: var(--accent);
    --tone-soft: var(--accent-soft);
    --stub: 112px;
    position: relative;
    display: grid;
    grid-template-columns: var(--stub) minmax(0, 1fr) auto;
    align-items: center;
    overflow: hidden;
    margin-bottom: var(--space-4);
  }
  /* Punched notches where the stub tears off. */
  .docket::before,
  .docket::after {
    content: '';
    position: absolute;
    left: calc(var(--stub) - 9px);
    width: 18px;
    height: 18px;
    border-radius: 50%;
    background: var(--bg);
    border: 1px solid var(--border);
    z-index: 1;
  }
  .docket::before {
    top: -10px;
  }
  .docket::after {
    bottom: -10px;
  }
  .docket.warn {
    --tone: var(--warn);
    --tone-soft: var(--warn-soft);
  }
  .docket.fail {
    --tone: var(--danger);
    --tone-soft: var(--danger-soft);
  }
  .stub {
    position: relative;
    align-self: stretch;
    display: grid;
    place-items: center;
    min-height: 120px;
    background: var(--tone-soft);
    color: var(--tone);
  }
  /* Perforation between stub and ticket. */
  .stub::after {
    content: '';
    position: absolute;
    top: 12px;
    bottom: 12px;
    right: -1px;
    border-right: 2px dashed color-mix(in srgb, var(--tone) 50%, transparent);
  }
  .seal {
    display: grid;
    place-items: center;
    width: 60px;
    height: 60px;
    border-radius: 50%;
    border: 2px solid currentColor;
    background: color-mix(in srgb, var(--tone) 10%, transparent);
  }
  .ticket {
    padding: var(--space-5) var(--space-6);
  }
  .ticket h2 {
    font-size: var(--text-2xl);
    letter-spacing: -0.025em;
  }
  .ticket p {
    margin-top: var(--space-1-5);
    color: var(--text-muted);
    max-width: 70ch;
  }
  .checked {
    white-space: nowrap;
  }
  .again {
    padding-right: var(--space-5);
  }

  /* All good: the stub grows and the seal is stamped once. */
  .docket.good {
    --stub: 160px;
  }
  .docket.good .stub {
    min-height: 168px;
  }
  .docket.good .seal {
    width: 84px;
    height: 84px;
    border-width: 3px;
    animation: stamp var(--dur-4) var(--ease-spring) both;
    animation-delay: 120ms;
  }
  .docket.good h2 {
    font-size: var(--text-4xl);
    letter-spacing: -0.04em;
  }
  @keyframes stamp {
    from {
      opacity: 0;
      transform: scale(1.45) rotate(-16deg);
    }
    60% {
      opacity: 1;
    }
  }

  .skeleton .stub {
    background: var(--surface-2);
  }

  .checks {
    list-style: none;
    margin: 0 0 var(--space-3);
    padding: 0;
  }
  .check {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    gap: var(--space-3);
    align-items: start;
    padding: var(--space-4) var(--space-5);
  }
  .check + .check {
    border-top: 1px solid var(--border);
  }
  .glyph {
    display: grid;
    place-items: center;
    width: 26px;
    height: 26px;
    border-radius: 50%;
    margin-top: -1px;
  }
  .check.ok .glyph {
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  .check.warn .glyph {
    background: var(--warn-soft);
    color: var(--warn);
  }
  .check.fail .glyph {
    background: var(--danger-soft);
    color: var(--danger);
  }
  .title {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .title strong {
    font-weight: var(--weight-semibold);
  }
  .hint {
    margin-top: var(--space-1);
    color: var(--text-muted);
    max-width: 78ch;
  }
  .quiet .check {
    padding-top: var(--space-3);
    padding-bottom: var(--space-3);
  }
  .snippet {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    margin-top: var(--space-2);
    max-width: 78ch;
  }
  .snippet pre {
    flex: 1;
    min-width: 0;
    margin: 0;
    padding: var(--space-2) var(--space-3);
    border-radius: var(--radius-sm);
    background: var(--surface-2);
    border: 1px solid var(--border);
    font-size: 12px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .next {
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: var(--space-1-5);
  }
  .learn {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    white-space: nowrap;
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    margin-top: 2px;
  }
  .passing {
    margin-bottom: var(--space-8);
  }
  .toggle {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    padding: var(--space-1) var(--space-2);
    margin-left: calc(var(--space-2) * -1);
    margin-bottom: var(--space-2);
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text-muted);
    font-weight: var(--weight-medium);
    cursor: pointer;
  }
  .toggle:hover {
    color: var(--text);
    background: var(--surface-2);
  }
  .toggle :global(.chev) {
    transition: rotate var(--dur-2) var(--ease-out);
  }
  .toggle[aria-expanded='true'] :global(.chev) {
    rotate: 90deg;
  }

  .vitals h2 {
    margin-bottom: var(--space-3);
  }
  /* One spec sheet, not a pile of cards: groups divided by hairlines. */
  .spec {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
  }
  .group {
    padding: var(--space-5);
    border-right: 1px solid var(--border);
    border-bottom: 1px solid var(--border);
  }
  .group:nth-child(3n) {
    border-right: 0;
  }
  .group:nth-last-child(-n + 3) {
    border-bottom: 0;
  }
  .group h3 {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    margin-bottom: var(--space-3);
    font-family: var(--font-sans);
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    color: var(--text-muted);
    letter-spacing: 0;
  }
  dl {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(110px, 1fr));
    gap: var(--space-4) var(--space-4);
    margin: 0;
  }
  dt {
    font-size: var(--text-xs);
    color: var(--text-muted);
  }
  dd {
    margin: 0;
  }
  .big {
    font-family: var(--font-display);
    font-size: var(--text-xl);
    font-weight: var(--weight-semibold);
    letter-spacing: -0.02em;
    font-variant-numeric: tabular-nums;
    line-height: 1.3;
  }
  .big a {
    color: inherit;
    text-decoration: none;
  }
  .big a:hover {
    color: var(--accent);
    text-decoration: underline;
  }
  .big.bad {
    color: var(--danger);
  }
  .sub {
    font-size: var(--text-xs);
    color: var(--text-muted);
  }
  .sub.warn {
    color: var(--warn);
  }
  .url {
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }
  .wide {
    grid-column: 1 / -1;
  }
  .subsystems ul {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1-5);
    list-style: none;
    margin: 0;
    padding: 0;
  }

  @media (max-width: 1200px) {
    .spec {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
    .group:nth-child(n) {
      border-right: 1px solid var(--border);
      border-bottom: 1px solid var(--border);
    }
    .group:nth-child(2n) {
      border-right: 0;
    }
    .group:nth-last-child(-n + 2) {
      border-bottom: 0;
    }
  }
  @media (max-width: 720px) {
    .docket,
    .docket.good {
      --stub: 84px;
      grid-template-columns: var(--stub) minmax(0, 1fr);
    }
    .docket.good h2 {
      font-size: var(--text-3xl);
    }
    .docket.good .seal {
      width: 60px;
      height: 60px;
    }
    .again {
      grid-column: 2;
      padding: 0 var(--space-5) var(--space-5);
    }
    .spec {
      grid-template-columns: minmax(0, 1fr);
    }
    .group:nth-child(n) {
      border-right: 0;
      border-bottom: 1px solid var(--border);
    }
    .group:last-child {
      border-bottom: 0;
    }
    .check {
      grid-template-columns: auto minmax(0, 1fr);
    }
    .next {
      grid-column: 2;
      flex-direction: row;
      align-items: center;
      gap: var(--space-3);
    }
  }
</style>
