// SPDX-License-Identifier: MPL-2.0

import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { pdfjsFiles } from './vite-pdfjs.js';

// Dev: `npm run dev` proxies the API to a local `oxidocket serve`
// (OXIDOCKET_API, default http://localhost:8080). Prod: `npm run build`
// emits ui/dist, which the server serves via OXIDOCKET_UI_DIR.
const api = process.env.OXIDOCKET_API ?? 'http://localhost:8080';

export default defineConfig({
  plugins: [svelte(), pdfjsFiles()],
  server: {
    port: Number(process.env.UI_PORT ?? 5173),
    proxy: { '/api': { target: api, changeOrigin: false } },
  },
  build: { outDir: 'dist', sourcemap: true },
  worker: { format: 'es' },
  test: { environment: 'node' },
  // Tests use Svelte's browser build (as the app does), so runes and effects
  // behave as in the browser and component tests (`// @vitest-environment
  // jsdom`) can mount; the server build never runs effects.
  resolve: process.env.VITEST ? { conditions: ['browser'] } : undefined,
});
