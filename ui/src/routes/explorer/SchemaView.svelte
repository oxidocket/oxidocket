<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Markdown from '../../issues/Markdown.svelte';
  import SchemaView from './SchemaView.svelte';
  import { objectProps, resolve, typeLabel } from '../../lib/openapi.js';

  /** Recursive schema renderer: properties, types, required flags, enums. */
  /** @type {{ doc: any, schema: any, depth?: number, seen?: Set<string> }} */
  let { doc, schema, depth = 0, seen = new Set() } = $props();

  const nextSeen = $derived(schema?.$ref ? new Set(seen).add(schema.$ref) : seen);
  const props = $derived(objectProps(doc, schema, seen));
  const resolved = $derived(resolve(doc, schema));
  const arrayItems = $derived(resolved?.type === 'array' || (Array.isArray(resolved?.type) && resolved.type.includes('array')) ? resolved.items : null);

  /** The nested object schema worth expanding for a property, if any. */
  function nested(s) {
    const r = resolve(doc, s);
    const variant = (r?.oneOf ?? r?.anyOf)?.find((v) => resolve(doc, v)?.type !== 'null');
    const target = variant ?? (r?.type === 'array' || r?.type?.includes?.('array') ? r.items : s);
    if (target?.$ref && nextSeen.has(target.$ref)) return null;
    return objectProps(doc, target, nextSeen)?.length ? target : null;
  }
</script>

{#if props}
  <ul class="props" class:root={depth === 0} role="list">
    {#each props as p (p.name)}
      {@const r = resolve(doc, p.schema)}
      {@const child = depth < 4 ? nested(p.schema) : null}
      <li>
        <div class="line">
          <code class="name">{p.name}</code>
          <span class="type">{typeLabel(doc, p.schema)}</span>
          {#if p.required}<span class="req">required</span>{/if}
        </div>
        {#if r?.description}<div class="desc"><Markdown source={r.description} compact references={false} /></div>{/if}
        {#if r?.enum}<p class="enum">One of {#each r.enum as v, i}{#if i}, {/if}<code>{JSON.stringify(v)}</code>{/each}</p>{/if}
        {#if r?.pattern}<p class="enum">Pattern <code>{r.pattern}</code></p>{/if}
        {#if child}
          <details>
            <summary>{typeLabel(doc, p.schema)} fields</summary>
            <SchemaView {doc} schema={child} depth={depth + 1} seen={nextSeen} />
          </details>
        {/if}
      </li>
    {/each}
  </ul>
{:else if arrayItems}
  <p class="plain">Array of <code>{typeLabel(doc, arrayItems)}</code></p>
  <SchemaView {doc} schema={arrayItems} {depth} seen={nextSeen} />
{:else if schema}
  <p class="plain"><code>{typeLabel(doc, schema)}</code></p>
{/if}

<style>
  .desc :global(.markdown) {
    font-size: inherit;
    color: inherit;
  }
  .props {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .props:not(.root) {
    margin-top: var(--space-2);
    padding-left: var(--space-3);
    border-left: 1px dashed var(--border-strong);
  }
  li {
    padding: var(--space-2) 0;
    border-top: 1px solid var(--border);
  }
  li:first-child {
    border-top: 0;
  }
  .line {
    display: flex;
    align-items: baseline;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .name {
    color: var(--text);
    font-weight: var(--weight-semibold);
  }
  .type {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--info);
  }
  .req {
    font-size: var(--text-xs);
    color: var(--copper);
    font-weight: var(--weight-semibold);
  }
  .desc,
  .enum,
  .plain {
    font-size: var(--text-sm);
    color: var(--text-muted);
    margin-top: 2px;
  }
  .enum code {
    color: var(--text);
  }
  summary {
    margin-top: var(--space-1);
    font-size: var(--text-sm);
    color: var(--text-muted);
    cursor: pointer;
    width: fit-content;
    border-radius: var(--radius-xs);
  }
  summary:hover {
    color: var(--text);
  }
</style>
