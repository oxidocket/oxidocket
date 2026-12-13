<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Button from '../../components/Button.svelte';
  import IconButton from '../../components/IconButton.svelte';
  import Input from '../../components/Input.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import Tabs from '../../components/Tabs.svelte';
  import Kbd from '../../components/Kbd.svelte';
  import JsonView from './JsonView.svelte';
  import { api, BASE } from '../../lib/api.js';
  import { reasonPhrase } from '../../lib/http.js';
  import { copyText } from '../../lib/clipboard.js';
  import { curlFor, fillPath, requestExample } from '../../lib/openapi.js';

  /** Build and send a request as the signed-in user, then show the response. */
  /** @type {{ doc: any, op: any }} */
  let { doc, op } = $props();

  const pathParams = $derived(op.parameters.filter((p) => p.in === 'path'));
  const queryParams = $derived(op.parameters.filter((p) => p.in === 'query'));
  // Header parameters (If-Match, If-None-Match, …); the browser supplies cookies.
  const headerParams = $derived(op.parameters.filter((p) => p.in === 'header' && p.name.toLowerCase() !== 'cookie'));
  const bodySchema = $derived(op.requestBody?.content?.['application/json']?.schema);

  let values = $state({});
  let body = $state('');
  let bodyError = $state('');
  let sending = $state(false);
  let confirmDestructive = $state(false);
  let response = $state(null);
  let view = $state('body');

  // Reset the form whenever the operation changes. Fields read through a
  // function binding (`?? ''`), so a newly shown operation never binds
  // `undefined` into Input before this effect runs.
  $effect(() => {
    op;
    values = {};
    const ex = requestExample(doc, bodySchema);
    body = ex === undefined ? '' : JSON.stringify(ex, null, 2);
    response = null;
    bodyError = '';
    confirmDestructive = false;
  });

  const pathValues = $derived(Object.fromEntries(pathParams.map((p) => [p.name, values[p.name] ?? ''])));
  const queryValues = $derived(Object.fromEntries(queryParams.map((p) => [p.name, values[p.name] ?? ''])));
  const url = $derived(fillPath(op.apiPath, pathValues, queryValues));
  const headers = $derived(Object.fromEntries(headerParams.map((p) => [p.name, (values[p.name] ?? '').trim()]).filter(([, v]) => v)));
  const missing = $derived(pathParams.filter((p) => !values[p.name]?.trim()).map((p) => p.name));
  const destructive = $derived(op.method === 'DELETE');
  const curl = $derived(curlFor({ method: op.method, url: `${location.origin}${BASE}${url}`, body: bodySchema ? body : '', headers }));

  async function send() {
    bodyError = '';
    if (missing.length) return;
    if (bodySchema && body.trim()) {
      try {
        JSON.parse(body);
      } catch (e) {
        bodyError = `The body isn't valid JSON: ${e.message}`;
        return;
      }
    }
    if (destructive && !confirmDestructive) {
      confirmDestructive = true;
      return;
    }
    sending = true;
    confirmDestructive = false;
    try {
      response = await api.send(op.method, url, { raw: bodySchema ? body : undefined, headers });
      view = 'body';
    } catch (e) {
      response = { ok: false, status: 0, statusText: 'Network error', headers: {}, data: e.message, text: e.message, ms: 0 };
    } finally {
      sending = false;
    }
  }

  function onBodyKey(e) {
    if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
      e.preventDefault();
      send();
    }
  }

  const tone = (s) => (s >= 200 && s < 300 ? 'accent' : s >= 500 || s === 0 ? 'danger' : s >= 400 ? 'warn' : 'info');
</script>

<div class="try">
  {#if pathParams.length || queryParams.length || headerParams.length}
    <div class="params">
      {#each [...pathParams, ...queryParams, ...headerParams] as p (p.in + p.name)}
        <Input
          label={p.name}
          bind:value={() => values[p.name] ?? '', (v) => (values[p.name] = v)}
          optional={!p.required}
          placeholder={p.in === 'path' ? 'required' : (p.schema?.type ?? '')}
          hint={p.description ?? ({ query: 'Query parameter', header: 'Header' }[p.in] ?? 'Path parameter')}
          spellcheck="false"
          class="mono-input"
        />
      {/each}
    </div>
  {/if}

  {#if bodySchema}
    <div class="body-field">
      <label for="try-body">Request body <span class="muted">JSON</span></label>
      <textarea id="try-body" class="code" bind:value={body} rows={Math.min(14, Math.max(4, body.split('\n').length + 1))} spellcheck="false" onkeydown={onBodyKey} aria-invalid={!!bodyError || undefined} aria-describedby={bodyError ? 'try-body-err' : undefined}></textarea>
      {#if bodyError}<p class="err" id="try-body-err" role="alert">{bodyError}</p>{/if}
    </div>
  {/if}

  <div class="send-row">
    <code class="url"><span class="m m-{op.method.toLowerCase()}">{op.method}</span>{BASE}{url}</code>
    <Button variant={confirmDestructive ? 'danger' : 'primary'} icon="send" loading={sending} disabled={missing.length > 0} onclick={send}>
      {confirmDestructive ? `Confirm ${op.method}` : 'Send request'}
    </Button>
  </div>
  <p class="note muted">
    {#if missing.length}Fill in {missing.join(', ')} to send.{:else if confirmDestructive}This changes real data as you. Click again to confirm.{:else}Runs against this server as you.{#if bodySchema} <Kbd keys="mod+enter" subtle /> sends from the body.{/if}{/if}
  </p>

  {#if response}
    <div class="response" aria-live="polite">
      <div class="status">
        <Lozenge tone={tone(response.status)}>{response.status || 'Error'} {response.statusText || reasonPhrase(response.status)}</Lozenge>
        <span class="muted">{response.ms} ms</span>
        {#if response.text}<span class="muted">{new Blob([response.text]).size.toLocaleString()} bytes</span>{/if}
        <span class="grow"></span>
        {#if response.text}<IconButton icon="copy" label="Copy response" size="sm" onclick={() => copyText(response.text, 'Response copied')} />{/if}
      </div>
      <Tabs label="Response" tabs={[{ id: 'body', label: 'Body' }, { id: 'headers', label: 'Headers', count: Object.keys(response.headers).length }]} bind:value={view}>
        {#snippet panel(id)}
          {#if id === 'body'}
            {#if response.data === null || response.data === ''}<p class="muted">No content.</p>{:else}<JsonView value={response.data} label="Response body" />{/if}
          {:else}
            <dl class="headers">
              {#each Object.entries(response.headers) as [k, v] (k)}<dt>{k}</dt><dd>{v}</dd>{/each}
            </dl>
          {/if}
        {/snippet}
      </Tabs>
    </div>
  {/if}

  <details class="curl">
    <summary>Call it from a terminal</summary>
    <div class="curl-box">
      <pre>{curl}</pre>
      <IconButton icon="copy" label="Copy curl command" size="sm" onclick={() => copyText(curl, 'Command copied')} />
    </div>
    <p class="muted small">Set <code>OXIDOCKET_TOKEN</code> to a token from <a href="/settings/tokens">API tokens</a>.</p>
  </details>
</div>

<style>
  .try {
    display: grid;
    gap: var(--space-4);
  }
  .params {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
    gap: var(--space-3);
  }
  .params :global(.mono-input input) {
    font-family: var(--font-mono);
    font-size: var(--text-sm);
  }
  .body-field {
    display: grid;
    gap: var(--space-1-5);
  }
  .body-field label {
    font-weight: var(--weight-medium);
    font-size: var(--text-sm);
  }
  .code {
    width: 100%;
    padding: var(--space-3);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-md);
    background: var(--surface-2);
    color: var(--text);
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    line-height: 1.6;
    resize: vertical;
    tab-size: 2;
  }
  .code:focus-visible {
    outline: none;
    border-color: var(--accent);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent) 28%, transparent);
  }
  .code[aria-invalid='true'] {
    border-color: var(--danger);
  }
  .err {
    color: var(--danger);
    font-size: var(--text-sm);
  }
  .send-row {
    display: flex;
    align-items: center;
    gap: var(--space-3);
  }
  .url {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: var(--space-2);
    height: var(--control-md);
    padding: 0 var(--space-3);
    border-radius: var(--radius-sm);
    background: var(--surface-2);
    border: 1px solid var(--border);
    font-size: var(--text-sm);
    overflow-x: auto;
    white-space: nowrap;
  }
  .note {
    font-size: var(--text-sm);
    margin-top: calc(var(--space-2) * -1);
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    flex-wrap: wrap;
  }
  .response {
    display: grid;
    gap: var(--space-2);
    padding-top: var(--space-4);
    border-top: 1px solid var(--border);
  }
  .status {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
  }
  .grow {
    flex: 1;
  }
  .headers {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: var(--space-1) var(--space-4);
    margin: 0;
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }
  .headers dt {
    color: var(--text-muted);
  }
  .headers dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .curl summary {
    cursor: pointer;
    color: var(--text-muted);
    font-weight: var(--weight-medium);
    width: fit-content;
  }
  .curl summary:hover {
    color: var(--text);
  }
  .curl-box {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    margin-top: var(--space-2);
    padding: var(--space-3);
    border-radius: var(--radius-md);
    background: var(--surface-2);
    border: 1px solid var(--border);
  }
  .curl-box pre {
    flex: 1;
    margin: 0;
    overflow-x: auto;
    font-size: var(--text-xs);
    line-height: 1.6;
  }
  .small {
    font-size: var(--text-sm);
    margin-top: var(--space-2);
  }
  @media (max-width: 640px) {
    .send-row {
      flex-direction: column;
      align-items: stretch;
    }
  }
</style>
