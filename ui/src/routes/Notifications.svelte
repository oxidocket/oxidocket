<!-- SPDX-License-Identifier: MPL-2.0 -->

  <script>
    // Your inbox: what happened on issues you're involved in and to your personal space, and who mentions you, grouped by what it is about.
    // j/k (or ↓/↑) move between entries, Enter opens one, r marks it read.
    import Avatar from '../components/Avatar.svelte';
    import Button from '../components/Button.svelte';
    import Icon from '../components/Icon.svelte';
    import EmptyState from '../components/EmptyState.svelte';
    import Kbd from '../components/Kbd.svelte';
    import Skeleton from '../components/Skeleton.svelte';
    import Tabs from '../components/Tabs.svelte';
    import { formatCount, relativeTime, formatDateTime } from '../lib/format.js';
    import { describeNotification, groupBySubject } from '../lib/notificationText.js';
    import { tooltip } from '../lib/tooltip.js';
    import { placeOf, titleOf } from '../pages/cards.js';
    import { navigate, page } from '../state/nav.svelte.js';
    import { notifications, loadInbox, markRead, markAllRead } from '../state/notifications.svelte.js';
    import { loadSpaces, mySpace, spaces } from '../state/spaces.svelte.js';
  import { registerCommands } from '../state/registry.svelte.js';

    $effect(() => {
      page.title = notifications.unread ? `Notifications (${notifications.unread >= 1000 ? '1000+' : notifications.unread})` : 'Notifications';
    });

    const TABS = [
      { id: 'all', label: 'All' },
      { id: 'unread', label: 'Unread' },
    ];
    let tab = $state('all');

    $effect(() => {
      loadSpaces();
    });

    // Load on open, when the tab changes, and when something new arrives.
    $effect(() => {
      notifications.rev;
      load();
    });
    const load = (more = false) => loadInbox({ more, unreadOnly: tab === 'unread' });

    const groups = $derived(groupBySubject(notifications.items, spaces.status === 'ready' ? mySpace() : undefined));

    function open(n) {
      if (!n.read_at) markRead([n.id]);
      if (n.href) navigate(n.href);
    }
    const plainClick = (e) => !(e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0);

  /** @type {HTMLElement} */ let list = $state();
  const rows = () => [...(list?.querySelectorAll('[data-entry]') ?? [])];
  const current = () => rows().indexOf(/** @type {any} */ (document.activeElement));
  function step(by) {
    const all = rows();
    if (!all.length) return;
    const at = current();
    all[Math.max(0, Math.min(all.length - 1, at < 0 ? 0 : at + by))].focus();
  }
  function markFocused() {
    const row = rows()[current()];
    if (row) markRead([row.dataset.entry]);
  }

  // j/k/r work anywhere on the page (Enter opens the focused entry: it is a link).
  $effect(() =>
    registerCommands([
      { id: 'inbox-next', title: 'Next notification', group: 'Notifications', icon: 'arrow-down', keys: 'j', palette: false, run: () => step(1) },
      { id: 'inbox-prev', title: 'Previous notification', group: 'Notifications', icon: 'arrow-up', keys: 'k', palette: false, run: () => step(-1) },
      { id: 'inbox-read', title: 'Mark notification read', group: 'Notifications', icon: 'check', keys: 'r', palette: false, run: markFocused },
    ]),
  );
  // Arrow keys move too, while focus is in the list.
  function onKey(e) {
    if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      step(e.key === 'ArrowDown' ? 1 : -1);
    }
  }
</script>

{#snippet retry(what, more = false)}
  <p class="failed" role="alert">{what} <Button size="sm" loading={notifications.loading} onclick={() => load(more)}>Try again</Button></p>
{/snippet}

<div class="page">
  <header class="page-header">
    <div>
      <h1>Notifications</h1>
      <p>Mentions in issues and pages, assignments, and comments and changes on issues you watch. <a href="/settings/notifications">Choose what you get</a>.</p>
    </div>
    <Button icon="check" disabled={!notifications.unread} onclick={markAllRead}>Mark all read</Button>
  </header>

  <Tabs tabs={TABS} bind:value={tab} label="Notifications">
    {#snippet panel()}
      <p class="keys muted" aria-hidden="true"><Kbd keys="j" subtle /><Kbd keys="k" subtle /> move · <Kbd keys="enter" subtle /> open · <Kbd keys="r" subtle /> mark read</p>
      {#if notifications.failed === 'list' && notifications.loaded}{@render retry('The newest notifications didn’t load.')}{/if}
      {#if notifications.failed && !notifications.loaded}
        <EmptyState level={2} icon="alert" title="Notifications didn’t load">Nothing is lost: they are still there.{#snippet actions()}<Button icon="refresh" loading={notifications.loading} onclick={() => load()}>Try again</Button>{/snippet}</EmptyState>
      {:else if !notifications.loaded}
        <div class="groups" aria-busy="true" aria-label="Loading notifications">
          {#each { length: 3 } as _, i (i)}
            <div class="group sk"><Skeleton width="30%" /><Skeleton lines={2} /></div>
          {/each}
        </div>
      {:else if !groups.length}
        {#if tab === 'unread'}
          <EmptyState level={2} icon="check-circle" title="You're all caught up">Nothing unread.{#snippet actions()}<Button onclick={() => (tab = 'all')}>Show all</Button>{/snippet}</EmptyState>
        {:else}
          <EmptyState level={2} icon="bell" title="No notifications yet">
            You'll hear about mentions in issues and pages, issues assigned to you, and comments and changes on issues you watch. You watch the issues you report, are assigned or comment on.
          </EmptyState>
        {/if}
      {:else}
        <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
        <div class="groups" bind:this={list} onkeydown={onKey} role="feed" aria-label="Notifications by subject" aria-busy={notifications.loading}>
          {#each groups as g (g.subject.id)}
            <article class="group" aria-labelledby="g-{g.subject.id}">
              <header class="ghead">
                <h2 id="g-{g.subject.id}">
                  {#if g.subject.home}<a href={g.subject.home}>{#if g.subject.page}<span class="kind"><Icon name="page" size={15} /></span>{/if}{#if g.subject.key}<span class="mono key">{g.subject.key}</span>{' '}{/if}{g.subject.title}</a>{:else}{g.subject.title}{/if}
                </h2>
                {#if g.subject.page}<span class="place">{placeOf(g.subject.page)}</span>{/if}
                {#if g.unread}
                  <Button size="sm" variant="ghost" onclick={() => markRead(g.items.filter((n) => !n.read_at).map((n) => n.id))}>Mark read</Button>
                {/if}
              </header>
              <ul role="list">
                {#each g.items as n (n.id)}
                  {@const d = describeNotification(n)}
                  <li>
                    <!-- Without a page to open, it can still be marked read. -->
                    <svelte:element
                      this={n.href ? 'a' : 'button'}
                      class="entry"
                      class:unread={!n.read_at}
                      href={n.href ?? undefined}
                      type={n.href ? undefined : 'button'}
                      data-entry={n.id}
                      onclick={(e) => {
                        if (!plainClick(e)) return;
                        e.preventDefault();
                        open(n);
                      }}
                    >
                      <span class="dot" aria-hidden="true"></span>
                      <Avatar user={n.actor} size={24} decorative />
                      <span class="what">
                        <span><strong>{d.who}</strong> {d.text}</span>
                        {#if d.quote}<span class="quote" dir="auto">{d.quote}</span>{/if}
                        {#if d.more}<span class="more">{d.more}</span>{/if}
                      </span>
                      <time datetime={n.updated_at} {@attach tooltip(formatDateTime(n.updated_at))}>{relativeTime(n.updated_at)}</time>
                      <span class="visually-hidden">{n.read_at ? '' : ', unread'}</span>
                    </svelte:element>
                    {#if n.more_pages?.length}
                      <details class="others">
                        <summary>Other pages</summary>
                        <ul role="list">
                          {#each n.more_pages as p (p.id)}
                            <li><a href={p.path} onclick={(e) => plainClick(e) && markRead([n.id])}>{titleOf(p)}</a> <span class="place">{placeOf(p)}</span></li>
                          {/each}
                        </ul>
                        {#if n.more_pages_count > n.more_pages.length}<p>and {formatCount(n.more_pages_count - n.more_pages.length)} more {n.more_pages_count - n.more_pages.length === 1 ? 'mention' : 'mentions'}</p>{/if}
                      </details>
                    {/if}
                  </li>
                {/each}
              </ul>
            </article>
          {/each}
        </div>
        {#if notifications.next}
          {#if notifications.failed === 'older'}{@render retry('Older notifications didn’t load.', true)}{:else}
            <div class="more-wrap"><Button variant="ghost" size="sm" loading={notifications.loading} onclick={() => load(true)}>Show older</Button></div>
          {/if}
        {/if}
      {/if}
    {/snippet}
  </Tabs>
</div>

<style>
  .quote {
    padding-left: var(--space-2-5);
    border-left: 2px solid var(--border-strong);
    color: var(--text);
    overflow-wrap: anywhere;
    white-space: pre-line;
  }
  .keys {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    margin: var(--space-3) 0;
    font-size: var(--text-xs);
  }
  .groups {
    display: grid;
    gap: var(--space-4);
  }
  .group {
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    background: var(--surface);
    overflow: hidden;
  }
  .group.sk {
    display: grid;
    gap: var(--space-3);
    padding: var(--space-4);
  }
  .ghead {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-2) var(--space-2) var(--space-4);
    border-bottom: 1px solid var(--border);
    background: var(--surface-2);
  }
  .ghead h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-medium);
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .ghead a {
    color: var(--text);
    text-decoration: none;
  }
  .ghead a:hover {
    text-decoration: underline;
  }
  .kind {
    display: inline-block;
    margin-right: var(--space-1-5);
    color: var(--text-muted);
    vertical-align: -2px;
  }
  .place {
    min-width: 0;
    overflow: hidden;
    color: var(--text-muted);
    font-size: var(--text-sm);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .ghead .place {
    flex: 1;
  }
  /* In line with the words above it. */
  .others {
    padding: 0 var(--space-4) var(--space-3) calc(var(--space-3) * 3 + 32px);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .others summary {
    width: fit-content;
    cursor: pointer;
    border-radius: var(--radius-xs);
  }
  .others summary:hover {
    color: var(--text);
  }
  .others li {
    display: flex;
    flex-wrap: wrap;
    column-gap: var(--space-2);
    padding: var(--space-1) 0;
    border: 0;
    overflow-wrap: anywhere;
  }
  .others p {
    margin: var(--space-1) 0 0;
  }
  .key {
    color: var(--text-muted);
    margin-right: var(--space-1);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  li + li {
    border-top: 1px solid var(--border);
  }
  .entry {
    display: grid;
    grid-template-columns: 8px auto minmax(0, 1fr) auto;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3) var(--space-4) var(--space-3) var(--space-3);
    color: var(--text-muted);
    text-decoration: none;
  }
  button.entry {
    width: 100%;
    border: 0;
    background: none;
    font: inherit;
    text-align: start;
  }
  .failed {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: center;
    gap: var(--space-2);
    margin: var(--space-3) 0;
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .entry:hover {
    background: var(--surface-2);
  }
  .entry:focus-visible {
    outline: 2px solid var(--focus-ring, var(--accent));
    outline-offset: -2px;
  }
  .entry.unread {
    color: var(--text);
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: var(--radius-full);
  }
  .unread .dot {
    background: var(--accent-solid);
  }
  .what {
    display: grid;
    gap: 2px;
    min-width: 0;
  }
  .what strong {
    font-weight: var(--weight-semibold);
  }
  .more {
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
  time {
    font-size: var(--text-sm);
    color: var(--text-muted);
    white-space: nowrap;
  }
  .more-wrap {
    display: flex;
    justify-content: center;
    margin-top: var(--space-4);
  }
  @media (max-width: 720px) {
    .entry {
      grid-template-columns: 8px auto minmax(0, 1fr);
    }
    time {
      grid-column: 3;
    }
    .keys {
      display: none;
    }
  }
</style>
