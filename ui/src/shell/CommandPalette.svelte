<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // ⌘K / Ctrl-K command palette: fuzzy search over actions, navigation,
  // issues, projects, pages and API operations. ARIA combobox + listbox pattern.
  import Dialog from '../components/Dialog.svelte';
  import Icon from '../components/Icon.svelte';
  import Kbd from '../components/Kbd.svelte';
  import { highlight } from '../lib/fuzzy.js';
  import { searchCommands, pushRecent } from '../lib/palette.js';
  import { adminOnly, operations, plainText } from '../lib/openapi.js';
  import { session } from '../state/session.svelte.js';
  import { loadOpenApi } from '../lib/openapiDoc.js';
  import { paletteCommands } from '../state/commands.js';
  import { navigate } from '../state/nav.svelte.js';
  import { ui } from '../state/ui.svelte.js';
  import { loadProjects } from '../state/projects.svelte.js';
  import { loadSpaces } from '../state/spaces.svelte.js';
  import { issueJumpCommand } from '../issues/jump.js';
  import { paletteSearch } from '../search/palette.svelte.js';
  import { loadPageCommands, pageCommands } from '../pages/actions.svelte.js';
  import { looksLikeEndpoint, paletteOrder } from '../lib/oql/quick.js';

  const RECENTS_KEY = 'oxidocket.palette.recent';
  let uid = $props.id();

  let query = $state('');
  /** The entry the arrow keys or the pointer chose, by id: results come in above and below it. */
  let chosen = $state(/** @type {string|null} */ (null));
  let recents = $state(readRecents());
  let apiCommands = $state([]);
  /** @type {HTMLInputElement} */ let input = $state();
  /** @type {HTMLElement} */ let listEl = $state();

  function readRecents() {
    try {
      return JSON.parse(localStorage.getItem(RECENTS_KEY) ?? '[]');
    } catch {
      return [];
    }
  }

  // Endpoints you can't call aren't offered (the server still authorises everything).
  const visibleApi = $derived(apiCommands.filter((c) => !c.adminOnly || session.user?.is_admin));

  // Typing an issue key (OXI-42, or just 42 inside a project) offers it first.
  const jump = $derived(issueJumpCommand(query));
  const localPages = $derived(pageCommands(query));
  // Search adds starred filters as commands, what you viewed last, and the issues, projects and pages it finds.
  const found = $derived(paletteSearch.sections(query, { jumpKey: jump ? jump.id.replace(/^jump-/, '') : null, knownPages: new Set(localPages.map((c) => c.pageId)) }));
  const apiFirst = $derived(!query.trim() || looksLikeEndpoint(query));
  const sections = $derived(
    paletteOrder({
      jump: jump ? { group: 'Issue', items: [{ command: jump, indices: [] }] } : null,
      // Endpoints rank with the commands when the query names one (or is empty),
      // otherwise after the issues found.
      commands: searchCommands(query, paletteCommands([...(apiFirst ? visibleApi : []), ...found.commands, ...localPages]), recents),
      api: apiFirst ? [] : searchCommands(query, visibleApi, []).map((s) => ({ ...s, group: 'API endpoints' })),
      viewed: found.viewed,
      quick: found.sections,
    }),
  );
  const flat = $derived(sections.flatMap((s) => s.items));
  const active = $derived(Math.max(0, flat.findIndex((i) => i.command.id === chosen)));
  const choose = (index) => (chosen = flat[index]?.command.id ?? null);

  $effect(() => {
    if (!ui.paletteOpen) return;
    query = '';
    chosen = null;
    loadProjects();
    loadSpaces();
    paletteSearch.opened();
    loadPageCommands();
    if (!apiCommands.length) {
      loadOpenApi()
        .then((doc) => {
          apiCommands = operations(doc).map((op) => ({
            id: `api-${op.id}`,
            title: `${op.method} ${op.apiPath}`,
            group: 'API',
            icon: 'api',
            weight: -3,
            keywords: `${plainText(op.summary)} ${op.id} ${op.tag}`,
            subtitle: plainText(op.summary),
            adminOnly: adminOnly(op),
            run: () => navigate(`/explorer/${encodeURIComponent(op.id)}`),
          }));
        })
        .catch(() => {});
    }
    queueMicrotask(() => input?.focus());
  });

  $effect(() => {
    paletteSearch.request(query);
    chosen = null;
  });

  $effect(() => {
    if (!listEl) return;
    listEl.querySelector(`#${CSS.escape(`${uid}-opt-${active}`)}`)?.scrollIntoView({ block: 'nearest' });
  });

  function run(item) {
    if (!item) return;
    ui.paletteOpen = false;
    if (!item.command.transient) recents = pushRecent(recents, item.command.id);
    try {
      localStorage.setItem(RECENTS_KEY, JSON.stringify(recents));
    } catch {
      /* not persisted */
    }
    // Let the dialog close (and restore focus) before the command runs.
    setTimeout(() => item.command.run(), 0);
  }

  function onKey(e) {
    if (e.isComposing || e.keyCode === 229) return;
    const n = flat.length;
    if (e.key === 'ArrowDown' || (e.ctrlKey && e.key === 'n')) choose((active + 1) % n);
    else if (e.key === 'ArrowUp' || (e.ctrlKey && e.key === 'p')) choose((active - 1 + n) % n);
    else if (e.key === 'Home' && e.ctrlKey) choose(0);
    else if (e.key === 'End' && e.ctrlKey) choose(n - 1);
    else if (e.key === 'Enter') run(flat[active]);
    else return;
    e.preventDefault();
  }
</script>

{#snippet marked(parts)}{#each parts as part}{#if part.match}<mark>{part.text}</mark>{:else}{part.text}{/if}{/each}{/snippet}

<Dialog bind:open={ui.paletteOpen} title="Command palette" bare class="palette-dialog" size="lg">
  <div class="palette">
    <div class="field">
      <Icon name="search" size={18} />
      <input
        bind:this={input}
        bind:value={query}
        type="text"
        role="combobox"
        aria-expanded="true"
        aria-controls="{uid}-list"
        aria-activedescendant={flat.length ? `${uid}-opt-${active}` : undefined}
        aria-autocomplete="list"
        aria-label="Search issues, pages, projects, commands and API endpoints"
        placeholder="Search issues and pages, or type a command…"
        autocomplete="off"
        spellcheck="false"
        onkeydown={onKey}
      />
      <Kbd keys="escape" subtle />
    </div>

    <div class="results" id="{uid}-list" role="listbox" aria-label="Results" bind:this={listEl}>
      {#if !flat.length}
        <p class="none">{found.looking ? 'Searching…' : `No matches for “${query}”. Try fewer letters.`}</p>
      {/if}
      {#each sections as section, si (section.group)}
        {@const base = sections.slice(0, si).reduce((n, s) => n + s.items.length, 0)}
        <div role="group" aria-labelledby="{uid}-g-{si}">
          <div class="group-title" id="{uid}-g-{si}" role="presentation">{section.group}</div>
          {#each section.items as item, i (item.command.id)}
            {@const index = base + i}
            <div
              id="{uid}-opt-{index}"
              role="option"
              tabindex="-1"
              aria-selected={index === active}
              class="option"
              onpointermove={() => choose(index)}
              onclick={() => run(item)}
              onkeydown={() => {}}
            >
              <span class="opt-icon"><Icon name={item.command.icon ?? 'arrow-right'} size={16} /></span>
              <span class="text">
                <span class="title" class:mono={item.command.group === 'API'}>
                  {@render marked(highlight(item.command.title, item.indices))}
                </span>
                {#if item.command.subtitle}<span class="subtitle">{item.command.subtitle}</span>{/if}
                {#if item.command.snippet?.length}<span class="snippet" dir="auto">{@render marked(item.command.snippet)}</span>{/if}
              </span>
              {#if item.command.hint}<span class="hint" class:mono={item.command.group === 'Projects'}>{item.command.hint}</span>{/if}
              {#if item.command.keys}<Kbd keys={item.command.keys} subtle />{/if}
            </div>
          {/each}
        </div>
      {/each}
    </div>

    <p class="note" role="status">{found.note}</p>
    <footer>
      <span><Kbd keys="arrowup" subtle /><Kbd keys="arrowdown" subtle /> to move</span>
      <span><Kbd keys="enter" subtle /> to run</span>
    </footer>
  </div>
</Dialog>

<style>
  :global(.palette-dialog) {
    margin-top: 12vh;
  }
  .palette {
    display: flex;
    flex-direction: column;
    max-height: min(70vh, 560px);
  }
  .field {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: 0 var(--space-4);
    border-bottom: 1px solid var(--border);
    color: var(--text-muted);
  }
  input {
    flex: 1;
    height: 54px;
    border: 0;
    background: none;
    font-size: var(--text-lg);
    color: var(--text);
  }
  input:focus-visible {
    outline: none;
  }
  .results {
    flex: 1;
    overflow-y: auto;
    padding: var(--space-2);
    overscroll-behavior: contain;
  }
  .group-title {
    padding: var(--space-2) var(--space-2-5) var(--space-1);
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    color: var(--text-muted);
  }
  .option {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    min-height: 38px;
    padding: 0 var(--space-2-5);
    border-radius: var(--radius-sm);
    cursor: pointer;
    color: var(--text);
  }
  .option[aria-selected='true'] {
    background: var(--surface-3);
    box-shadow: inset 2px 0 0 var(--accent);
  }
  .opt-icon {
    display: grid;
    place-items: center;
    width: 26px;
    height: 26px;
    border-radius: var(--radius-sm);
    background: var(--surface-2);
    color: var(--text-muted);
  }
  .option[aria-selected='true'] .opt-icon {
    color: var(--accent);
    background: var(--accent-soft);
  }
  .text {
    flex: 1;
    min-width: 0;
    display: grid;
    padding: var(--space-1) 0;
  }
  .subtitle {
    font-size: var(--text-xs);
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .snippet {
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
    margin-top: 2px;
    font-size: var(--text-sm);
    line-height: 1.4;
    overflow-wrap: anywhere;
  }
  .note {
    margin: 0;
    padding: var(--space-2) var(--space-4);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .note:empty {
    padding: 0;
  }
  .title {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  mark {
    background: none;
    color: var(--accent);
    font-weight: var(--weight-bold);
  }
  .hint {
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
  .none {
    padding: var(--space-8) var(--space-4);
    text-align: center;
    color: var(--text-muted);
  }
  footer {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    padding: var(--space-2) var(--space-4);
    border-top: 1px solid var(--border);
    background: var(--surface-2);
    font-size: var(--text-xs);
    color: var(--text-muted);
  }
  footer span {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
  }
  @media (max-width: 560px) {
    footer {
      display: none;
    }
  }
</style>
