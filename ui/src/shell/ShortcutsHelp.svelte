<script>
  // The `?` overlay: every keyboard shortcut, read from the command registry.
  import Dialog from '../components/Dialog.svelte';
  import Kbd from '../components/Kbd.svelte';
  import { baseCommands } from '../state/commands.js';
  import { ui } from '../state/ui.svelte.js';

  const extras = [
    { title: 'Move through a list or menu', keys: 'arrowdown', group: 'In lists and menus' },
    { title: 'Choose the highlighted item', keys: 'enter', group: 'In lists and menus' },
    { title: 'Close a dialog or menu', keys: 'escape', group: 'In lists and menus' },
  ];

  const groups = $derived.by(() => {
    const map = new Map();
    for (const c of [...baseCommands().filter((c) => c.keys), ...extras]) {
      if (!map.has(c.group)) map.set(c.group, []);
      map.get(c.group).push(c);
    }
    return [...map];
  });
</script>

<Dialog bind:open={ui.helpOpen} title="Keyboard shortcuts" description="Shortcuts work anywhere except while typing in a field. The command palette shortcut works everywhere." size="lg">
  <div class="grid">
    {#each groups as [group, cmds] (group)}
      <section>
        <h3>{group}</h3>
        <dl>
          {#each cmds as c (c.title)}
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
    font-size: var(--text-md);
    margin-bottom: var(--space-2);
    color: var(--text);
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
