<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // "?" next to the editor: the fields, functions and a few examples, read
  // from /search/suggest so they match this server (contributed fields such
  // as `sprint` included), plus a link to this server's documentation when
  // one is configured (`docs_url`: the index of the docs for this version; the
  // page layout under it is the host's, so we link the index, not a guess).
  import Icon from '../components/Icon.svelte';
  import IconButton from '../components/IconButton.svelte';
  import { api } from '../lib/api.js';
  import { place, viewport } from '../lib/position.js';
  import Prose from './Prose.svelte';

  /** @type {{ onpick?: (oql: string) => void }} */
  let { onpick } = $props();

  const EXAMPLES = [
    ['Open work assigned to you', 'assignee = me() AND category != done ORDER BY priority DESC'],
    ['Bugs created this week', 'type = Bug AND created >= startOfWeek()'],
    ['Overdue', 'due < now() AND resolved IS EMPTY ORDER BY due'],
    ['Changed in the last day, by text', '"login timeout" AND updated >= -1d'],
    ['Unassigned and important', 'assignee IS EMPTY AND priority >= high'],
    ['In the current sprint', 'sprint IN openSprints() ORDER BY rank'],
  ];
  // Fields whose values have functions worth listing.
  const FUNCTION_PROBES = ['created > ', 'assignee = ', 'sprint = '];

  const uid = $props.id();
  let open = $state(false);
  let fields = $state.raw([]);
  let functions = $state.raw([]);
  let docs = $state(null);
  let loaded = false;
  /** @type {HTMLElement} */ let btnWrap = $state();
  /** @type {HTMLElement} */ let panel = $state();
  let pos = $state({ top: 0, left: 0 });

  async function load() {
    if (loaded) return;
    loaded = true;
    const get = (oql) => api.get(`/search/suggest?oql=${encodeURIComponent(oql)}`).then((r) => r.suggestions, () => []);
    const [f, meta, ...probes] = await Promise.all([get(''), api.get('/meta').catch(() => null), ...FUNCTION_PROBES.map(get)]);
    fields = f.filter((s) => s.kind === 'field');
    const seen = new Set();
    functions = probes.flat().filter((s) => s.kind === 'function' && !seen.has(s.label) && seen.add(s.label));
    const root = meta?.docs_url;
    docs = typeof root === 'string' && /^https?:\/\/[^/\\]/.test(root) ? root : null;
  }

  function toggle() {
    open = !open;
    if (open) {
      load();
      requestAnimationFrame(reposition);
    }
  }
  function reposition() {
    if (!panel || !btnWrap) return;
    const p = place(btnWrap.getBoundingClientRect(), { width: panel.offsetWidth, height: panel.offsetHeight }, 'bottom-end', viewport());
    pos = { top: p.top, left: p.left };
  }
  function onDocKey(e) {
    if (open && e.key === 'Escape') {
      // Only this closes: not the issue panel or anything else Escape is bound to.
      e.stopPropagation();
      open = false;
      btnWrap?.querySelector('button')?.focus();
    }
  }
  function onDocPointer(e) {
    if (open && !panel?.contains(e.target) && !btnWrap?.contains(e.target)) open = false;
  }
  function pick(oql) {
    open = false;
    onpick?.(oql);
  }

</script>

<svelte:document onkeydown={onDocKey} onpointerdown={onDocPointer} />
<svelte:window onresize={() => open && reposition()} />

<span class="wrap" bind:this={btnWrap}>
  <IconButton icon="help" label="How to write a query" aria-expanded={open} aria-controls="{uid}-help" onclick={toggle} pressed={open} />
</span>

{#if open}
  <div class="help" id="{uid}-help" role="dialog" aria-label="Query language help" bind:this={panel} style:top="{pos.top}px" style:left="{pos.left}px">
    <header>
      <h2>Query language</h2>
      <p>Combine conditions with <code>AND</code>, <code>OR</code>, <code>NOT</code> and parentheses; end with <code>ORDER BY</code>. Quote values with spaces.</p>
    </header>
    <div class="cols">
      <section aria-labelledby="{uid}-fields">
        <h3 id="{uid}-fields">Fields</h3>
        {#if !fields.length}<p class="muted">Loading…</p>{/if}
        <dl>
          {#each fields as f (f.label)}
            <dt><code class="field">{f.label}</code></dt>
            <dd><Prose text={f.detail} /></dd>
          {/each}
        </dl>
      </section>
      <div>
        <section aria-labelledby="{uid}-ex">
          <h3 id="{uid}-ex">Examples</h3>
          <ul class="examples">
            {#each EXAMPLES as [title, oql] (oql)}
              <li>
                <button type="button" onclick={() => pick(oql)}>
                  <span class="ex-title">{title}</span>
                  <code>{oql}</code>
                </button>
              </li>
            {/each}
          </ul>
        </section>
        <section aria-labelledby="{uid}-fn">
          <h3 id="{uid}-fn">Functions</h3>
          <dl>
            {#each functions as f (f.label)}
              <dt><code class="fn">{f.label}</code></dt>
              <dd><Prose text={f.detail} /></dd>
            {/each}
          </dl>
        </section>
      </div>
    </div>
    {#if docs}
      <footer><a href={docs} target="_blank" rel="noopener noreferrer">Documentation, including the full query language <Icon name="external" size={14} /></a></footer>
    {/if}
  </div>
{/if}

<style>
  .wrap {
    display: inline-flex;
  }
  .help {
    position: fixed;
    z-index: var(--z-popover);
    width: min(760px, calc(100vw - 32px));
    max-height: min(72vh, 640px);
    overflow-y: auto;
    overscroll-behavior: contain;
    background: var(--overlay);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow-3);
  }
  header {
    padding: var(--space-4) var(--space-5) var(--space-3);
    border-bottom: 1px solid var(--border);
  }
  h2 {
    font-size: var(--text-lg);
  }
  header p {
    margin-top: var(--space-1);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .cols {
    display: grid;
    grid-template-columns: 1.1fr 1fr;
    gap: var(--space-5);
    padding: var(--space-4) var(--space-5);
  }
  h3 {
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    color: var(--text-muted);
    margin-bottom: var(--space-2);
  }
  section + section {
    margin-top: var(--space-5);
  }
  dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: var(--space-1-5) var(--space-3);
    margin: 0;
    font-size: var(--text-sm);
  }
  dd {
    margin: 0;
    color: var(--text-muted);
  }
  code {
    font-family: var(--font-mono);
    font-size: 0.92em;
    color: var(--text);
  }
  .field {
    color: var(--accent);
  }
  .fn {
    color: var(--warn);
  }
  .muted {
    color: var(--text-faint);
    font-size: var(--text-sm);
  }
  .examples {
    display: grid;
    gap: var(--space-1);
    list-style: none;
    padding: 0;
    margin: 0;
  }
  .examples button {
    display: grid;
    gap: 2px;
    width: 100%;
    padding: var(--space-1-5) var(--space-2);
    border: 1px solid transparent;
    border-radius: var(--radius-sm);
    background: none;
    text-align: left;
    color: var(--text);
    cursor: pointer;
  }
  .examples button:hover,
  .examples button:focus-visible {
    background: var(--surface-2);
    border-color: var(--border);
  }
  .ex-title {
    font-size: var(--text-sm);
  }
  .examples code {
    font-size: var(--text-xs);
    color: var(--text-muted);
    overflow-wrap: anywhere;
  }
  footer {
    padding: var(--space-3) var(--space-5);
    border-top: 1px solid var(--border);
    font-size: var(--text-sm);
  }
  footer a {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
  }
  @media (max-width: 720px) {
    .cols {
      grid-template-columns: 1fr;
    }
  }
</style>
