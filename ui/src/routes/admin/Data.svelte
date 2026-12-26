<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Import and export (/admin/data[/<import id>]): bring in a project or
  // instance archive or a Jira project, and export the whole instance.
  // Project exports live in each project's settings.
  import Icon from '../../components/Icon.svelte';
  import ExportPanel from '../../portability/ExportPanel.svelte';
  import ImportWizard from '../../portability/ImportWizard.svelte';
  import { api } from '../../lib/api.js';
  import { navigate } from '../../state/nav.svelte.js';

  /** @type {{ params: { id?: string }, query: Record<string,string> }} */
  let { params, query } = $props();

  const importId = $derived(params.id ?? null);
  const go = (href, opts) => navigate(href, { scroll: false, ...opts });
  // From the palette (#import, #export): bring that part into view.
  $effect(() => {
    if (location.hash) queueMicrotask(() => document.getElementById(location.hash.slice(1))?.scrollIntoView({ block: 'start' }));
  });
</script>

<div class="data">
  <header>
    <h2 class="title">Import &amp; export</h2>
    <p class="lede">Your data is yours: export it in an open format, and bring archives or Jira projects in. Imports run a dry run first, so you see exactly what will happen before anything is written.</p>
  </header>

  <section class="card" aria-labelledby="import-h" id="import">
    <h3 id="import-h"><Icon name="download" size={18} />Import</h3>
    <ImportWizard {importId} jobId={query.job ?? null} {go} />
  </section>

  {#if !importId}
    <section class="card" aria-labelledby="export-h" id="export">
      <h3 id="export-h"><Icon name="server" size={18} />Export the whole instance</h3>
      <p class="lede">Every user, project, issue, page, file and saved filter, the instance settings and the sign-on providers (without their secrets). A logical backup you can restore here or on another server. To export one project, use the Export section of its settings.</p>
      <p class="lede"><strong>Keep the server’s secret key with it.</strong> Personal spaces are sealed in the archive: it shows whose they are, not what is in them. Only a server with the same <code>OXIDOCKET_SECRET_KEY</code> can bring them back; on any other they are left out. Before you move to a server with another key, ask the owners to export their own spaces: they are not told that theirs were left out.</p>
      <ExportPanel
        storageKey="instance"
        buttonLabel="Export instance"
        options={[{ id: 'include_password_hashes', label: 'Include password hashes', hint: 'Keeps local passwords working after a restore. Anyone with the file can try to guess weak passwords offline: store it like a database backup.', sensitive: true }]}
        start={(o) => api.post(`/admin/export${o.include_password_hashes ? '?include_password_hashes=true' : ''}`)}
      />
    </section>
  {/if}
</div>

<style>
  .data {
    display: grid;
    gap: var(--space-5);
  }
  .title {
    margin: 0;
    font-size: var(--text-2xl);
  }
  .lede {
    margin: var(--space-1) 0 0;
    max-width: 70ch;
    color: var(--text-muted);
  }
  .card {
    display: grid;
    gap: var(--space-3);
    padding: var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    background: var(--surface);
  }
  .card h3 {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin: 0;
    font-size: var(--text-lg);
  }
  .card .lede {
    margin: 0 0 var(--space-1);
  }
  @media (max-width: 560px) {
    .card {
      padding: var(--space-4);
    }
  }
</style>
