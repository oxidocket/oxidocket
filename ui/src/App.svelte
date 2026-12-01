<script>
  import { api } from './lib/api.js';
  let meta = $state(null);
  api.get('/meta').then((m) => (meta = m));
</script>

<main>
  <h1>OxiDocket</h1>
  {#if meta}<p>API {meta.api_version} · v{meta.version}</p>{/if}
</main>
