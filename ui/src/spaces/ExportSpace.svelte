<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // For the settings of a space: its owner downloads it as an archive. It works
  // also while personal spaces are switched off.
  import ExportPanel from '../portability/ExportPanel.svelte';
  import { api } from '../lib/api.js';
</script>

<section class="panel card" aria-labelledby="export-h" id="export">
  <h2 id="export-h" tabindex="-1">Export</h2>
  <p class="lede">Download your personal project as an archive: its pages with all versions and the trash, their files, and whom you share it with. It is an open format you can read with standard tools or bring to another OxiDocket.</p>
  <p class="lede"><strong>The file is not encrypted.</strong> Only administrators can import it, and whoever does it for you can read everything in it.</p>
  <ExportPanel storageKey="space" buttonLabel="Export your personal project" start={() => api.post('/me/space/export')} />
</section>
