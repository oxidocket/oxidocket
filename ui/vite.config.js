import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

// Dev: `npm run dev` proxies the API to a local `oxidocket serve`
// (OXIDOCKET_API, default http://localhost:8080). Prod: `npm run build`
// emits ui/dist, which the server serves via OXIDOCKET_UI_DIR.
const api = process.env.OXIDOCKET_API ?? 'http://localhost:8080';

export default defineConfig({
  plugins: [svelte()],
  server: {
    port: Number(process.env.UI_PORT ?? 5173),
    proxy: { '/api': { target: api, changeOrigin: false } },
  },
  build: { outDir: 'dist', sourcemap: true },
  test: { environment: 'node' },
});
