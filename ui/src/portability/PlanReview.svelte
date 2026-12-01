<script>
  // The dry run of an import, for review: what it brings, what blocks it
  // (located by file and line), what deserves a careful look (by risk), the
  // instance settings it would change, and the decisions left to make
  // (project keys, people to map). Presentation rules live in
  // lib/portability/plan.js (tested).
  import Badge from '../components/Badge.svelte';
  import Icon from '../components/Icon.svelte';
  import PersonChoice from './PersonChoice.svelte';
  import { formatCount, formatDateTime } from '../lib/format.js';
  import { countRows, decisions, groupErrors, groupWarnings, settingsRows, userSummary } from '../lib/portability/plan.js';

  /**
   * @type {{ plan: any, choices: { keys: Record<string,string>, mapping: Record<string,string> },
   *          checking?: boolean, onchange: () => void }}
   */
  let { plan, choices = $bindable(), checking = false, onchange } = $props();

  const SOURCES = { oxidocket: 'OxiDocket archive', jira_json: 'Jira (JSON)', jira_csv: 'Jira (CSV)' };
  const source = $derived(SOURCES[plan.source] ?? plan.source);
  // Taken project keys are fixed (and explained) in the Projects table.
  const errs = $derived(groupErrors(plan.errors, { except: ['key'] }));
  const warns = $derived(groupWarnings(plan.warnings));
  const settings = $derived(settingsRows(plan.settings_changes));
  const people = $derived(userSummary(plan.users));
  const todo = $derived(decisions(plan, choices.mapping));
  const errorCount = $derived(plan.errors?.length ?? 0);

  let keyTimer = 0;
  function setKey(archiveKey, v) {
    choices.keys = { ...choices.keys, [archiveKey]: v };
    clearTimeout(keyTimer);
    keyTimer = setTimeout(onchange, 450);
  }
  function setMapping(archiveId, v) {
    choices.mapping = { ...choices.mapping, [archiveId]: v };
    onchange();
  }
  $effect(() => () => clearTimeout(keyTimer));
</script>

<div class="review" aria-busy={checking}>
  <header class="summary">
    <div>
      <p class="kind">{plan.scope === 'instance' ? 'Whole instance' : plan.source.startsWith('jira') ? 'Jira project' : 'Project archive'} · {source}</p>
      <p class="meta">
        Written {formatDateTime(plan.archive_created_at)}{plan.source === 'oxidocket' ? ` by OxiDocket ${plan.oxidocket_version}, format ${plan.format_version}` : ''} ·
        upload kept until {formatDateTime(plan.expires_at)}
      </p>
    </div>
    {#if plan.includes_password_hashes}<Badge tone="accent">Includes password hashes</Badge>{/if}
  </header>

  {#if plan.applied_at}
    <div class="banner ok" role="status"><Icon name="check-circle" size={18} /><span>Imported {formatDateTime(plan.applied_at)}.</span></div>
  {:else if plan.last_failure}
    <div class="banner bad" role="alert">
      <Icon name="alert" size={18} />
      <div>
        <strong>The last apply failed{plan.last_failure.permanent ? '' : ' (it may work if retried)'}.</strong>
        <p>{plan.last_failure.message}</p>
        {#if plan.last_failure.file}<p class="where">{plan.last_failure.file}{plan.last_failure.line != null ? `, line ${plan.last_failure.line}` : ''}{plan.last_failure.record ? ` · ${plan.last_failure.record}` : ''}</p>{/if}
      </div>
    </div>
  {:else if errorCount}
    <div class="banner bad" role="status"><Icon name="alert" size={18} /><span><strong>{errorCount === 1 ? '1 problem' : `${errorCount} problems`}</strong> to fix before importing. Nothing has been written.</span></div>
  {:else}
    <div class="banner ok" role="status"><Icon name="check-circle" size={18} /><span><strong>Ready to import.</strong> Nothing has been written yet.{warns.length ? ' Read the notes below first.' : ''}</span></div>
  {/if}

  {#if todo.keys.length}
    <section aria-labelledby="pr-projects">
      <h3 id="pr-projects">Projects</h3>
      <table class="projects">
        <thead><tr><th scope="col">In the archive</th><th scope="col">Imported as</th><th scope="col" class="num">Issues</th><th scope="col">Ids</th></tr></thead>
        <tbody>
          {#each todo.keys as k, i (k.archiveKey)}
            {@const p = plan.projects[i]}
            <tr class:taken={k.taken}>
              <th scope="row"><span class="mono">{k.archiveKey}</span> <span class="muted">{p.name}</span></th>
              <td>
                <label class="visually-hidden" for="key-{k.archiveKey}">New key for {k.archiveKey}</label>
                <input
                  id="key-{k.archiveKey}"
                  class="key mono"
                  value={choices.keys[k.archiveKey] ?? ''}
                  placeholder={k.key}
                  maxlength="10"
                  autocomplete="off"
                  aria-invalid={k.taken}
                  aria-describedby={k.taken ? `key-err-${k.archiveKey}` : undefined}
                  oninput={(e) => setKey(k.archiveKey, e.currentTarget.value)}
                />
                {#if k.taken}<p class="field-err" id="key-err-{k.archiveKey}">{k.key} is taken here: choose a new key for the copy.</p>{/if}
              </td>
              <td class="num">{formatCount(p.issues)}</td>
              <td>{p.ids_preserved ? 'Kept' : 'New (a copy)'}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </section>
  {/if}

  {#if todo.people.length}
    <section aria-labelledby="pr-people-decide">
      <h3 id="pr-people-decide">People to decide on</h3>
      <div class="people-list">
        {#each todo.people as person (person.archiveId)}
          <PersonChoice {person} value={choices.mapping[person.archiveId] ?? ''} onchange={(v) => setMapping(person.archiveId, v)} />
        {/each}
      </div>
    </section>
  {/if}

  {#if errs.length}
    <section aria-labelledby="pr-errors">
      <h3 id="pr-errors">Problems</h3>
      {#each errs as g (g.file ?? '')}
        <div class="group">
          <h4 class="mono">{g.file ?? 'General'}</h4>
          <ul class="findings">
            {#each g.items as f, i (i)}
              <li class="finding error">
                <Icon name="alert" size={14} />
                <div>
                  <p>{f.message}</p>
                  {#if f.where}<p class="where">{f.where}</p>{/if}
                  {#if f.fix === 'key'}<p class="fix">Choose a new key under Projects above.</p>{:else if f.fix === 'mapping'}<p class="fix">Decide under People above.</p>{/if}
                </div>
              </li>
            {/each}
          </ul>
        </div>
      {/each}
    </section>
  {/if}

  {#if warns.length}
    <section aria-labelledby="pr-warnings">
      <h3 id="pr-warnings">Notes</h3>
      {#each warns as g (g.level)}
        <div class="group {g.level}">
          <h4>{#if g.level === 'high'}<Icon name="shield" size={14} />{/if}{g.title}</h4>
          <ul class="findings">
            {#each g.items as f, i (i)}
              <li class="finding {g.level}">
                <Icon name={g.level === 'info' ? 'info' : 'alert'} size={14} />
                <div><p>{f.message}</p>{#if f.where}<p class="where">{f.where}</p>{/if}</div>
              </li>
            {/each}
          </ul>
        </div>
      {/each}
    </section>
  {/if}

  {#if settings.length}
    <section aria-labelledby="pr-settings">
      <h3 id="pr-settings">Instance settings this import changes</h3>
      <table class="settings">
        <thead><tr><th scope="col">Setting</th><th scope="col">Now</th><th scope="col">After the import</th></tr></thead>
        <tbody>
          {#each settings as s (s.key)}
            <tr class:risky={s.risky}>
              <th scope="row">{#if s.risky}<Icon name="alert" size={13} />{/if}{s.label}</th>
              <td class="mono">{s.before}</td>
              <td class="mono">{s.after}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </section>
  {/if}

  <section aria-labelledby="pr-contents">
    <h3 id="pr-contents">What it brings</h3>
    <dl class="counts">
      {#each countRows(plan.counts) as c (c.key)}
        <div><dt>{c.label}</dt><dd>{formatCount(c.count)}</dd></div>
      {/each}
    </dl>
    {#if people.length}
      <ul class="who">
        {#each people as p (p.action)}
          <li><strong>{formatCount(p.count)}</strong> {p.label.toLowerCase()}{#if p.admins} ({p.admins} administrator{p.admins === 1 ? '' : 's'}){/if}</li>
        {/each}
      </ul>
    {/if}
  </section>
</div>

<style>
  .review {
    display: grid;
    gap: var(--space-5);
    transition: opacity var(--dur-2) var(--ease-out);
  }
  .review[aria-busy='true'] {
    opacity: 0.6;
  }
  .summary {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--space-3);
  }
  .kind {
    margin: 0;
    font-weight: var(--weight-semibold);
  }
  .meta,
  .muted {
    margin: 2px 0 0;
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .banner {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    padding: var(--space-3) var(--space-4);
    border: 1px solid;
    border-radius: var(--radius-md);
    font-size: var(--text-sm);
  }
  .banner p {
    margin: var(--space-1) 0 0;
  }
  .banner.ok {
    border-color: color-mix(in srgb, var(--accent) 40%, var(--border));
    background: var(--accent-soft);
  }
  .banner.bad {
    border-color: color-mix(in srgb, var(--danger) 45%, var(--border));
    background: var(--danger-soft);
  }
  .banner > :global(.icon) {
    flex: none;
    margin-top: 1px;
  }
  h3 {
    margin: 0 0 var(--space-2);
    font-size: var(--text-md);
  }
  h4 {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    margin: var(--space-2) 0 var(--space-1);
    color: var(--text-muted);
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .group.high h4 {
    color: var(--danger);
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  th,
  td {
    padding: var(--space-2);
    border-bottom: 1px solid var(--border);
    text-align: left;
    vertical-align: top;
  }
  thead th {
    color: var(--text-muted);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
  }
  tbody th {
    font-weight: var(--weight-regular);
  }
  .num {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
  .key {
    width: 110px;
    height: var(--control-sm);
    padding: 0 var(--space-2);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-sm);
    background: var(--bg);
    color: var(--text);
    font-size: var(--text-sm);
    text-transform: uppercase;
  }
  .key:focus {
    outline: none;
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--focus);
  }
  .key[aria-invalid='true'] {
    border-color: var(--danger);
  }
  .field-err {
    margin: var(--space-1) 0 0;
    color: var(--danger);
    font-size: var(--text-xs);
  }
  .people-list {
    display: grid;
    gap: var(--space-2);
  }
  .findings {
    display: grid;
    gap: var(--space-1-5);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .finding {
    display: flex;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border-left: 3px solid var(--border-strong);
    border-radius: var(--radius-sm);
    background: var(--surface-2);
    font-size: var(--text-sm);
  }
  .finding p {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .finding > :global(.icon) {
    flex: none;
    margin-top: 2px;
  }
  .finding.error,
  .finding.high {
    border-left-color: var(--danger);
  }
  .finding.error > :global(.icon),
  .finding.high > :global(.icon) {
    color: var(--danger);
  }
  .finding.high {
    background: var(--danger-soft);
  }
  .finding.medium {
    border-left-color: var(--warn);
  }
  .finding.medium > :global(.icon) {
    color: var(--warn);
  }
  .where {
    color: var(--text-muted);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }
  .fix {
    color: var(--accent);
    font-size: var(--text-xs);
  }
  .settings tr.risky th {
    color: var(--warn);
  }
  .settings tr.risky th :global(.icon) {
    margin-right: 4px;
    vertical-align: -2px;
  }
  .settings td {
    overflow-wrap: anywhere;
  }
  .counts {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(140px, 1fr));
    gap: var(--space-2);
    margin: 0;
  }
  .counts div {
    padding: var(--space-2) var(--space-3);
    border-radius: var(--radius-md);
    background: var(--surface-2);
  }
  dt {
    color: var(--text-muted);
    font-size: var(--text-xs);
  }
  dd {
    margin: 2px 0 0;
    font-size: var(--text-lg);
    font-weight: var(--weight-semibold);
  }
  .who {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1) var(--space-4);
    margin: var(--space-3) 0 0;
    padding: 0;
    list-style: none;
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
  @media (max-width: 560px) {
    .summary {
      flex-wrap: wrap;
    }
    .projects th:nth-child(4),
    .projects td:nth-child(4) {
      display: none;
    }
  }
</style>
