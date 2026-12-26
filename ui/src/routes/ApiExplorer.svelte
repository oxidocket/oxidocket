<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Button from '../components/Button.svelte';
  import Icon from '../components/Icon.svelte';
  import Input from '../components/Input.svelte';
  import Lozenge from '../components/Lozenge.svelte';
  import Tabs from '../components/Tabs.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import SchemaView from './explorer/SchemaView.svelte';
  import JsonView from './explorer/JsonView.svelte';
  import TryIt from './explorer/TryIt.svelte';
  import Markdown from '../issues/Markdown.svelte';
  import { BASE } from '../lib/api.js';
  import { reasonPhrase } from '../lib/http.js';
  import { filterList } from '../lib/fuzzy.js';
  import { exampleFor, groupByTag, operations, opTitle, refName, typeLabel } from '../lib/openapi.js';
  import { loadOpenApi } from '../lib/openapiDoc.js';
  import { navigate, page } from '../state/nav.svelte.js';

  /** @type {{ params: { op?: string } }} */
  let { params } = $props();

  let doc = $state.raw(null);
  let status = $state('loading');
  let error = $state('');
  let filter = $state('');
  let tab = $state('docs');

  // Wide screens show the reference and try-it side by side instead of tabs.
  let wide = $state(false);
  $effect(() => {
    const mq = matchMedia('(min-width: 1500px)');
    const sync = () => (wide = mq.matches);
    sync();
    mq.addEventListener('change', sync);
    return () => mq.removeEventListener('change', sync);
  });

  function load(force = false) {
    status = 'loading';
    loadOpenApi({ force })
      .then((d) => {
        doc = d;
        status = 'ready';
      })
      .catch((e) => {
        error = e.message;
        status = 'error';
      });
  }
  $effect(() => load());

  const ops = $derived(doc ? operations(doc) : []);
  const filtered = $derived(filterList(filter, ops, (o) => `${o.method} ${o.apiPath} ${o.id}`, (o) => `${o.summary} ${o.tag}`));
  const groups = $derived(doc ? groupByTag(doc, filtered) : []);
  const selected = $derived(ops.find((o) => o.id === params.op) ?? null);
  // The tab title and breadcrumb name the operation in words, not by its id.
  $effect(() => {
    if (selected) page.title = opTitle(selected);
  });
  const responses = $derived(selected ? Object.entries(selected.responses) : []);

  $effect(() => {
    params.op;
    tab = 'docs';
  });

  function onFilterKey(e) {
    if (e.key === 'Enter' && filtered[0]) navigate(`/explorer/${encodeURIComponent(filtered[0].id)}`);
    else if (e.key === 'Escape' && filter) {
      e.stopPropagation();
      filter = '';
    }
  }

  const schemaOf = (content) => content?.['application/json']?.schema ?? content?.['application/problem+json']?.schema;
  const statusTone = (s) => (s.startsWith('2') ? 'accent' : s.startsWith('4') ? 'warn' : s.startsWith('5') ? 'danger' : 'neutral');
</script>

<div class="explorer">
  <aside class="index" aria-label="Endpoints">
    <div class="index-head">
      <Input leadingIcon="search" bind:value={filter} label="Filter endpoints" hideLabel placeholder="Filter endpoints" type="search" onkeydown={onFilterKey} />
    </div>
    <div class="index-list">
      {#if status === 'loading'}
        {#each { length: 8 } as _}<div class="sk-row"><Skeleton width="44px" height="16px" /><Skeleton width="60%" /></div>{/each}
      {:else}
        {#each groups as g (g.tag)}
          <section>
            <h2 class="tag">{g.tag}</h2>
            <ul role="list">
              {#each g.ops as op (op.id)}
                <li>
                  <a href="/explorer/{encodeURIComponent(op.id)}" aria-current={selected?.id === op.id ? 'page' : undefined}>
                    <span class="m m-{op.method.toLowerCase()}">{op.method}</span>
                    <span class="path">{op.apiPath}</span>
                  </a>
                </li>
              {/each}
            </ul>
          </section>
        {:else}
          <p class="none">No endpoints match “{filter}”.</p>
        {/each}
      {/if}
    </div>
  </aside>

  <div class="detail">
    {#if status === 'error'}
      <div class="panel">
        <EmptyState level={1} icon="alert" title="The API description didn’t load">
          {error}
          {#snippet actions()}<Button icon="refresh" onclick={() => load(true)}>Try again</Button>{/snippet}
        </EmptyState>
      </div>
    {:else if status === 'loading'}
      <Skeleton width="50%" height="28px" />
      <div style="height:16px"></div>
      <Skeleton lines={4} />
    {:else if selected}
      <header class="op-head">
        <div class="op-line">
          <span class="m m-{selected.method.toLowerCase()} big">{selected.method}</span>
          <h1 class="mono">{selected.apiPath}</h1>
        </div>
        <div class="summary"><Markdown source={selected.summary} empty="No description." compact references={false} /></div>
        <div class="chips">
          <Lozenge tone={selected.isPublic ? 'info' : 'neutral'} dot={false}>
            <Icon name={selected.isPublic ? 'globe' : 'lock'} size={12} />{selected.isPublic ? 'Public' : 'Requires sign-on or token'}
          </Lozenge>
          <code class="opid">{selected.id}</code>
          {#if selected.deprecated}<Lozenge tone="warn">Deprecated</Lozenge>{/if}
        </div>
      </header>

      {#snippet reference()}
        <div class="ref">
          {#if selected.description}<Markdown source={selected.description} references={false} />{/if}
          {#if selected.parameters.length}
            <section>
              <h2>Parameters</h2>
              <ul class="params" role="list">
                {#each selected.parameters as p (p.in + p.name)}
                  <li>
                    <code class="pname">{p.name}</code>
                    <span class="pin">{p.in}</span>
                    <span class="ptype mono">{typeLabel(doc, p.schema)}</span>
                    {#if p.required}<span class="req">required</span>{/if}
                    {#if p.description}<div class="muted pdesc"><Markdown source={p.description} compact references={false} /></div>{/if}
                  </li>
                {/each}
              </ul>
            </section>
          {/if}
          {#if selected.requestBody}
            {@const s = schemaOf(selected.requestBody.content)}
            <section>
              <h2>Request body {#if s?.$ref}<code class="sref">{refName(s.$ref)}</code>{/if}</h2>
              <div class="two">
                <div class="panel pad"><SchemaView {doc} schema={s} /></div>
                <JsonView value={exampleFor(doc, s)} label="Example request body" />
              </div>
            </section>
          {/if}
          <section>
            <h2>Responses</h2>
            {#each responses as [code, r] (code)}
              {@const s = schemaOf(r.content)}
              <details class="resp" open={code.startsWith('2')}>
                <summary>
                  <Lozenge tone={statusTone(code)} dot={false}>{code}</Lozenge>
                  <span>{r.description || reasonPhrase(code)}</span>
                  {#if s}<code class="sref">{s.$ref ? refName(s.$ref) : s.type === 'array' && s.items?.$ref ? `${refName(s.items.$ref)}[]` : (s.type ?? '')}</code>{/if}
                </summary>
                {#if s}<div class="panel pad"><SchemaView {doc} schema={s} /></div>{/if}
              </details>
            {/each}
          </section>
        </div>
      {/snippet}

      {#if wide}
        <div class="split">
          <div class="col">{@render reference()}</div>
          <section class="col try-col" aria-labelledby="try-title">
            <h2 id="try-title" class="col-title">Try it</h2>
            <TryIt {doc} op={selected} />
          </section>
        </div>
      {:else}
        <Tabs label="Endpoint" tabs={[{ id: 'docs', label: 'Reference' }, { id: 'try', label: 'Try it' }]} bind:value={tab}>
          {#snippet panel(id)}
            {#if id === 'docs'}{@render reference()}{:else}<TryIt {doc} op={selected} />{/if}
          {/snippet}
        </Tabs>
      {/if}
    {:else if params.op}
      <div class="panel">
        <EmptyState level={1} icon="search" title="No endpoint called {params.op}">
          It may not exist on this server yet.
          {#snippet actions()}<Button href="/explorer">Browse all endpoints</Button>{/snippet}
        </EmptyState>
      </div>
    {:else}
      <header class="overview">
        <h1>{doc.info?.title ?? 'API'}</h1>
        <p class="summary">Everything the OxiDocket interface does goes through this API, so anything you can click, you can script.</p>
        <div class="stats">
          <div><strong>{ops.length}</strong><span>endpoints</span></div>
          <div><strong>{groupByTag(doc, ops).length}</strong><span>areas</span></div>
          <div><strong class="mono">{doc.info?.version}</strong><span>version</span></div>
        </div>
      </header>
      <div class="cards">
        <section class="panel pad">
          <h2><Icon name="key" size={18} /> Authenticate</h2>
          <p class="muted">Send a personal access token as <code>Authorization: Bearer odk_…</code>. In this explorer, requests use your browser session.</p>
          <Button size="sm" href="/settings/tokens?new=1">Create a token</Button>
        </section>
        <section class="panel pad">
          <h2><Icon name="braces" size={18} /> OpenAPI document</h2>
          <p class="muted">Generate a client in any language from the machine-readable description.</p>
          <Button size="sm" href="{BASE}/openapi.json" data-native target="_blank" iconEnd="external">openapi.json</Button>
        </section>
      </div>
      <p class="muted pick">Pick an endpoint on the left, or press <kbd>Enter</kbd> in the filter to open the first match.</p>
    {/if}
  </div>
</div>

<style>
  .explorer {
    display: grid;
    grid-template-columns: 300px minmax(0, 1fr);
    min-height: calc(100dvh - var(--topbar-height));
  }
  .index {
    position: sticky;
    top: var(--topbar-height);
    height: calc(100dvh - var(--topbar-height));
    display: flex;
    flex-direction: column;
    border-right: 1px solid var(--border);
    background: var(--surface);
  }
  .index-head {
    padding: var(--space-3);
    border-bottom: 1px solid var(--border);
  }
  .index-list {
    flex: 1;
    overflow-y: auto;
    padding: var(--space-2) var(--space-2) var(--space-6);
  }
  .tag {
    padding: var(--space-3) var(--space-2) var(--space-1);
    font-family: var(--font-sans);
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    color: var(--text-muted);
    text-transform: capitalize;
  }
  .index ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .index a {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: 5px var(--space-2);
    border-radius: var(--radius-sm);
    color: var(--text-muted);
    text-decoration: none;
  }
  .index a:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  .index a[aria-current='page'] {
    background: var(--surface-3);
    color: var(--text);
  }
  .path {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sk-row {
    display: flex;
    gap: var(--space-2);
    padding: 7px var(--space-2);
  }
  .none {
    padding: var(--space-4) var(--space-2);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .detail {
    min-width: 0;
    max-width: 980px;
    padding: var(--space-8);
  }
  .detail:has(.split) {
    max-width: 1500px;
  }
  .split {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    gap: var(--space-8);
    align-items: start;
  }
  .split > .col {
    min-width: 0;
  }
  .split .two {
    grid-template-columns: 1fr;
  }
  .try-col {
    position: sticky;
    top: calc(var(--topbar-height) + var(--space-6));
    padding: var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    background: var(--surface);
  }
  .col-title {
    font-size: var(--text-md);
    margin-bottom: var(--space-4);
  }
  .op-head {
    margin-bottom: var(--space-5);
  }
  .op-line {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .op-line h1 {
    font-family: var(--font-mono);
    font-size: var(--text-xl);
    font-weight: var(--weight-semibold);
    letter-spacing: 0;
    overflow-wrap: anywhere;
  }
  .m.big {
    font-size: var(--text-sm);
    padding: 4px 8px;
  }
  .summary {
    color: var(--text-muted);
    margin-top: var(--space-2);
    font-size: var(--text-lg);
    max-width: 68ch;
  }
  .chips {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    margin-top: var(--space-3);
  }
  .opid {
    font-size: var(--text-xs);
    color: var(--text-muted);
  }
  .ref {
    display: grid;
    gap: var(--space-6);
  }
  .ref h2 {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    font-size: var(--text-md);
    margin-bottom: var(--space-2);
  }
  .sref {
    font-size: var(--text-xs);
    font-weight: var(--weight-regular);
    color: var(--info);
  }
  .params {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .params li {
    display: flex;
    align-items: baseline;
    gap: var(--space-2);
    flex-wrap: wrap;
    padding: var(--space-2) 0;
    border-top: 1px solid var(--border);
  }
  .params li .pdesc {
    flex-basis: 100%;
    font-size: var(--text-sm);
  }
  /* Rendered Markdown takes the surrounding size and colour. */
  .summary :global(.markdown),
  .pdesc :global(.markdown) {
    font-size: inherit;
    color: inherit;
    max-width: none;
  }
  .pname {
    font-weight: var(--weight-semibold);
  }
  .pin {
    font-size: var(--text-xs);
    color: var(--text-muted);
    padding: 0 6px;
    border-radius: var(--radius-xs);
    background: var(--surface-2);
  }
  .ptype {
    font-size: var(--text-xs);
    color: var(--info);
  }
  .req {
    font-size: var(--text-xs);
    color: var(--copper);
    font-weight: var(--weight-semibold);
  }
  .two {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    gap: var(--space-3);
    align-items: start;
  }
  .pad {
    padding: var(--space-3) var(--space-4);
  }
  .resp {
    border-top: 1px solid var(--border);
    padding: var(--space-2) 0;
  }
  .resp summary {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    cursor: pointer;
    padding: var(--space-1) 0;
    border-radius: var(--radius-xs);
  }
  .resp summary span {
    color: var(--text-muted);
  }
  .resp .panel {
    margin-top: var(--space-2);
  }
  .overview h1 {
    font-size: var(--text-3xl);
    letter-spacing: -0.03em;
  }
  .stats {
    display: flex;
    gap: var(--space-8);
    margin: var(--space-6) 0;
  }
  .stats div {
    display: grid;
  }
  .stats strong {
    font-family: var(--font-display);
    font-size: var(--text-2xl);
    font-weight: var(--weight-bold);
  }
  /* Every value sits in the same box, bottom-aligned, so mono and display
     figures share a baseline row. */
  .stats strong {
    display: flex;
    align-items: flex-end;
    height: calc(var(--text-2xl) * 1.2);
    line-height: 1.2;
  }
  .stats strong.mono {
    font-family: var(--font-mono);
    font-size: var(--text-xl);
    padding-bottom: 0.12em;
  }
  .stats span {
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .cards {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
    gap: var(--space-3);
  }
  .cards section {
    display: grid;
    gap: var(--space-2);
    justify-items: start;
    padding: var(--space-5);
  }
  .cards h2 {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    font-size: var(--text-md);
  }
  .cards h2 :global(.icon) {
    color: var(--accent);
  }
  .pick {
    margin-top: var(--space-6);
  }
  kbd {
    font-family: var(--font-sans);
    font-size: 11px;
    padding: 1px 5px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-xs);
  }
  @media (max-width: 1100px) {
    .two {
      grid-template-columns: 1fr;
    }
  }
  @media (max-width: 900px) {
    .explorer {
      grid-template-columns: 1fr;
    }
    .index {
      position: static;
      height: auto;
      max-height: 40vh;
      border-right: 0;
      border-bottom: 1px solid var(--border);
    }
    .detail {
      padding: var(--space-5) var(--space-4);
    }
  }
</style>
