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
  // Component tests (`// @vitest-environment jsdom`) mount Svelte's client
  // build, so Vitest resolves the `browser` entry points.
  resolve: process.env.VITEST ? { conditions: ['browser'] } : undefined,
  test: { environment: 'node' },
  // Tests use Svelte's browser build (as the app does), so runes and
  // effects behave as in the browser (the server build never runs effects).
  resolve: process.env.VITEST ? { conditions: ['browser'] } : undefined,
});
