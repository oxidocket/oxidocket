<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The dry run of an import, for review: what it brings, what blocks it
  // (located by file and line), what deserves a careful look (by risk), the
  // instance settings it would change, and the decisions left to make
  // (project keys, people to map). Presentation rules live in
  // lib/portability/plan.js (tested).
  import Badge from '../components/Badge.svelte';
  import Icon from '../components/Icon.svelte';
  import PersonChoice from './PersonChoice.svelte';
  import ColorSwatches from '../components/ColorSwatches.svelte';
  import { formatCount, formatDateTime } from '../lib/format.js';
  import { copyName, countRows, decisions, emailWarnings, groupErrors, groupWarnings, idsText, matchedByText, ownerFix, plainMessage, settingsRows, spacesText, userSummary } from '../lib/portability/plan.js';

  /**
   * @type {{ plan: any, base?: any, choices: { keys: Record<string,string>, mapping: Record<string,string> },
   *          checking?: boolean, onchange: () => void }}
   * `base`: the plan as uploaded (keeps each person in one section while choices are checked).
   */
  let { plan, base = plan, choices = $bindable(), checking = false, onchange } = $props();

  const SOURCES = { oxidocket: 'OxiDocket archive', jira_json: 'Jira (JSON)', jira_csv: 'Jira (CSV)' };
  const source = $derived(SOURCES[plan.source] ?? plan.source);
  const todo = $derived(decisions(plan, choices.mapping, { base }));
  // Project keys are fixed (and explained) in the Projects table, people
  // under People: the problem list has the rest.
  const errs = $derived(groupErrors(plan.errors, { except: ['key', 'mapping'] }));
  const warns = $derived(groupWarnings([...emailWarnings(todo.matched), ...(plan.warnings ?? [])]));
  const settings = $derived(settingsRows(plan.settings_changes));
  const people = $derived(userSummary(plan.users));
  // One that comes by itself, or not at all: the problems say so.
  const spaces = $derived(plan.scope === 'space' && plan.errors?.length ? '' : spacesText(plan.spaces));
  const errorCount = $derived(plan.errors?.length ?? 0);

  let keyTimer = 0;
  // A new key makes a copy: it gets "<name> (copy)" unless named already.
  function setKey(archiveKey, v, name) {
    choices.keys = { ...choices.keys, [archiveKey]: v };
    if (v.trim() && !choices.copies?.[archiveKey]?.name) choices.copies = { ...(choices.copies ?? {}), [archiveKey]: { ...(choices.copies?.[archiveKey] ?? {}), name: copyName(name) } };
    clearTimeout(keyTimer);
    keyTimer = setTimeout(onchange, 450);
  }
  // A copy's name and colour: part of the plan, so checked again (after a
  // pause while typing, like keys).
  function setCopy(archiveKey, patch) {
    choices.copies = { ...(choices.copies ?? {}), [archiveKey]: { ...(choices.copies?.[archiveKey] ?? {}), ...patch } };
    clearTimeout(keyTimer);
    keyTimer = setTimeout(onchange, 450);
  }
  // `account`: who was picked as "another account" (kept to show their name).
  function setMapping(archiveId, v, account = null) {
    choices.mapping = { ...choices.mapping, [archiveId]: v };
    const { [archiveId]: _, ...others } = choices.accounts ?? {};
    choices.accounts = account ? { ...others, [archiveId]: { id: account.id, username: account.username, display_name: account.display_name } } : others;
    onchange();
  }
  $effect(() => () => clearTimeout(keyTimer));

  // Matched people: a summary row each, opened to change the match. Those
  // worth a look start open. Long lists show the first ones until asked.
  const SHOWN = 50;
  let showAll = $state(false);
  let open = $state({});
  const isOpen = (p) => open[p.archiveId] ?? (p.emailDiffers || p.reason !== 'matched' || !!choices.mapping[p.archiveId]);
  const shownMatched = $derived(showAll ? todo.matched : todo.matched.slice(0, SHOWN));
</script>

<div class="review" aria-busy={checking}>
  <header class="summary">
    <div>
      <p class="kind">{plan.scope === 'instance' ? 'Whole instance' : plan.scope === 'space' ? 'Personal project' : plan.source.startsWith('jira') ? 'Jira project' : 'Project archive'} · {source}</p>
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
      <h5 id="pr-projects">Projects</h5>
      <table class="projects">
        <thead><tr><th scope="col">In the archive</th><th scope="col">Imported as</th><th scope="col" class="num">Issues</th><th scope="col" class="num">Pages</th><th scope="col">Issue keys</th></tr></thead>
        <tbody>
          {#each todo.keys as k, i (k.archiveKey)}
            {@const p = plan.projects[i]}
            <tr class:taken={!!k.error}>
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
                  aria-invalid={!!k.error}
                  aria-describedby={k.error ? `key-err-${k.archiveKey}` : undefined}
                  oninput={(e) => setKey(k.archiveKey, e.currentTarget.value, p.name)}
                />
                {#if k.error}<p class="field-err" id="key-err-{k.archiveKey}">{k.error}</p>{/if}
                {#if (choices.keys[k.archiveKey] ?? '').trim()}
                  <!-- A copy: a name and colour that tell it apart from the original (set after the import). -->
                  <div class="copy">
                    <label for="copy-name-{k.archiveKey}">Name for the copy</label>
                    <input id="copy-name-{k.archiveKey}" class="copy-name" maxlength="80" value={choices.copies?.[k.archiveKey]?.name ?? copyName(p.name)} oninput={(e) => setCopy(k.archiveKey, { name: e.currentTarget.value })} />
                    <ColorSwatches name="copy-color-{k.archiveKey}" legend="Colour for the copy (optional)" columns={8} value={choices.copies?.[k.archiveKey]?.color ?? ''} onchange={(c) => setCopy(k.archiveKey, { color: c })} />
                  </div>
                {/if}
              </td>
              <td class="num">{formatCount(p.issues)}</td>
              <td class="num">{formatCount(p.pages ?? 0)}</td>
              <td>{idsText(p.ids_preserved)}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </section>
  {/if}

  {#if todo.owner || todo.people.length || todo.matched.length}
    <section aria-labelledby="pr-people">
      <h5 id="pr-people">People</h5>
      {#if todo.owner}
        {@const person = todo.owner}
        <h6>Owner of the personal project</h6>
        {#if !person.isFixed}<p class="hint">Whoever you choose gets the personal project and can read everything in it.</p>{/if}
        <PersonChoice {person} value={choices.mapping[person.archiveId] ?? ''} account={choices.accounts?.[person.archiveId]} onchange={(v, a) => setMapping(person.archiveId, v, a)} />
      {/if}
      {#if todo.people.length}
        <h6>To decide on</h6>
        <div class="people-list">
          {#each todo.people as person (person.archiveId)}
            <PersonChoice {person} value={choices.mapping[person.archiveId] ?? ''} account={choices.accounts?.[person.archiveId]} onchange={(v, a) => setMapping(person.archiveId, v, a)} />
          {/each}
        </div>
      {/if}
      {#if todo.matched.length}
        <h6>Matched to accounts here ({formatCount(todo.matched.length)})</h6>
        <p class="hint">Their work is attributed to these accounts. Open one to choose differently.</p>
        <ul class="matched">
          {#each shownMatched as p (p.archiveId)}
            <li class:differs={p.emailDiffers || p.reason !== 'matched'}>
              <div class="match-row">
                <span class="who-from"><strong>{p.name}</strong> <span class="muted">{p.email ?? 'no email'}</span></span>
                <Icon name="arrow-right" size={13} />
                <span class="who-to"><strong class="mono">{p.localUsername}</strong> <span class="muted">{p.localEmail ?? 'no email'}</span></span>
                <span class="by">by {matchedByText(p.matchedBy)}{#if p.emailDiffers}<span class="tag-warn">different email</span>{/if}{#if choices.mapping[p.archiveId]}<Badge tone="accent">changed</Badge>{/if}</span>
                <button type="button" class="toggle" aria-expanded={isOpen(p)} aria-controls="match-{p.archiveId}" onclick={() => (open = { ...open, [p.archiveId]: !isOpen(p) })}>
                  {isOpen(p) ? 'Close' : 'Change…'}<span class="visually-hidden"> the match for {p.name}</span>
                </button>
              </div>
              <div id="match-{p.archiveId}" hidden={!isOpen(p)}>
                {#if isOpen(p)}
                  {#if p.reason !== 'matched' || p.emailDiffers}<p class="why">{p.reason === 'matched' ? 'The email addresses differ: choose whether this is the same person.' : plainMessage(p.message)}</p>{/if}
                  <PersonChoice compact person={{ ...p, reason: 'matched' }} value={choices.mapping[p.archiveId] ?? ''} account={choices.accounts?.[p.archiveId]} onchange={(v, a) => setMapping(p.archiveId, v, a)} />
                {/if}
              </div>
            </li>
          {/each}
        </ul>
        {#if todo.matched.length > shownMatched.length}
          <button type="button" class="more" onclick={() => (showAll = true)}>Show all {formatCount(todo.matched.length)}</button>
        {/if}
      {/if}
    </section>
  {/if}

  {#if errs.length}
    <section aria-labelledby="pr-errors">
      <h5 id="pr-errors">Problems</h5>
      {#each errs as g (g.file ?? '')}
        <div class="group">
          <h6 class="mono">{g.file ?? 'General'}</h6>
          <ul class="findings">
            {#each g.items as f, i (i)}
              {@const fix = f.fix === 'key' ? 'Choose a new key under Projects above.' : f.fix === 'mapping' ? 'Decide under People above.' : ownerFix(f.code, todo.owner)}
              <li class="finding error">
                <Icon name="alert" size={14} />
                <div>
                  <p>{plainMessage(f.message)}</p>
                  {#if f.where}<p class="where">{f.where}</p>{/if}
                  {#if fix}<p class="fix">{fix}</p>{/if}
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
      <h5 id="pr-warnings">Notes</h5>
      {#each warns as g (g.level)}
        <div class="group {g.level}">
          <h6>{#if g.level === 'high'}<Icon name="shield" size={14} />{/if}{g.title}</h6>
          <ul class="findings">
            {#each g.items as f, i (i)}
              <li class="finding {g.level}">
                <Icon name={g.level === 'info' ? 'info' : 'alert'} size={14} />
                <div><p>{plainMessage(f.message)}</p>{#if f.where}<p class="where">{f.where}</p>{/if}</div>
              </li>
            {/each}
          </ul>
        </div>
      {/each}
    </section>
  {/if}

  {#if settings.length}
    <section aria-labelledby="pr-settings">
      <h5 id="pr-settings">Instance settings this import changes</h5>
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
    <h5 id="pr-contents">What it brings</h5>
    <dl class="counts">
      {#each countRows(plan.counts) as c (c.key)}
        <div><dt>{c.label}</dt><dd>{formatCount(c.count)}</dd></div>
      {/each}
    </dl>
    {#if spaces}<p class="muted">{spaces}</p>{/if}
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
  h5 {
    margin: 0 0 var(--space-2);
    font-size: var(--text-md);
  }
  h6 {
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
  .group.high h6 {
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
    display: inline-block;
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
  .tag-warn {
    padding: 0 6px;
    border-radius: var(--radius-full);
    background: var(--warn-soft);
    color: var(--warn);
  }
  .copy {
    display: grid;
    gap: var(--space-1-5);
    margin-top: var(--space-2);
    font-size: var(--text-sm);
  }
  .copy-name {
    width: min(100%, 260px);
    height: var(--control-sm);
    padding: 0 var(--space-2);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-sm);
    background: var(--bg);
    color: var(--text);
    font: inherit;
  }
  .hint {
    margin: 0 0 var(--space-2);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .matched {
    display: grid;
    gap: var(--space-1);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .matched > li {
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
  }
  .matched > li.differs {
    border-color: var(--warn);
  }
  .match-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1) var(--space-2);
    font-size: var(--text-sm);
  }
  .match-row .muted {
    overflow-wrap: anywhere;
  }
  .by {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    color: var(--text-muted);
    font-size: var(--text-xs);
  }
  .toggle,
  .more {
    margin-left: auto;
    padding: 2px var(--space-2);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text);
    font: inherit;
    font-size: var(--text-xs);
    cursor: pointer;
  }
  .more {
    margin: var(--space-2) 0 0;
  }
  .why {
    margin: var(--space-2) 0 0;
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
</style>
