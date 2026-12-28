<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The `?` overlay: keyboard shortcuts from the command registry, the keys
  // of the page you are on (board, backlog, open issue) first.
  import Dialog from '../components/Dialog.svelte';
  import Kbd from '../components/Kbd.svelte';
  import { baseCommands } from '../state/commands.js';
  import { contextCommands } from '../state/registry.svelte.js';
  import { ui } from '../state/ui.svelte.js';
  import { helpGroups } from '../lib/shortcutGroups.js';

  const extras = [
    { title: 'Move through a list or menu', keys: 'arrowdown', group: 'In lists and menus' },
    { title: 'Choose the highlighted item', keys: 'enter', group: 'In lists and menus' },
    { title: 'Close a dialog or menu', keys: 'escape', group: 'In lists and menus' },
    { title: 'Go to the formatting toolbar', keys: 'alt+f10', group: 'While writing' },
    { title: 'Back from the toolbar to the text', keys: 'escape', group: 'While writing' },
    { title: 'Save or send', keys: 'mod+enter', group: 'While writing' },
  ];

  const groups = $derived(helpGroups(contextCommands(), baseCommands(), extras));
</script>

<Dialog bind:open={ui.helpOpen} title="Keyboard shortcuts" description="Shortcuts work anywhere except while typing in a field. The command palette shortcut works everywhere." size="lg">
  <div class="grid">
    {#each groups as g (g.name)}
      <section class:current={g.current}>
        <h3>{g.name}{#if g.current}<span class="here">This page</span>{/if}</h3>
        <dl>
          {#each g.commands as c (c.title)}
            <div class="row">
              <dt>{c.title}</dt>
              <dd><Kbd keys={c.keys} /></dd>
            </div>
          {/each}
        </dl>
      </section>
    {/each}
  </div>
</Dialog>

<style>
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(280px, 1fr));
    gap: var(--space-6) var(--space-8);
  }
  h3 {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    font-size: var(--text-md);
    margin-bottom: var(--space-2);
    color: var(--text);
  }
  .here {
    padding: 1px 8px;
    border-radius: var(--radius-full);
    background: var(--accent-soft);
    color: var(--accent-soft-text);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
  }
  dl {
    margin: 0;
    display: grid;
  }
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-4);
    padding: var(--space-1-5) 0;
    border-bottom: 1px solid var(--border);
  }
  dt {
    color: var(--text-muted);
  }
  dd {
    margin: 0;
    flex: none;
  }
</style>
