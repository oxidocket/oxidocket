// SPDX-License-Identifier: MPL-2.0

import { readFileSync } from 'node:fs';
import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { pdfjsFiles, pdfjsTurns } from './vite-pdfjs.js';

// Dev: `npm run dev` proxies the API to a local `oxidocket serve`
// (OXIDOCKET_API, default http://localhost:8080). Prod: `npm run build`
// emits ui/dist, which the server serves via OXIDOCKET_UI_DIR.
const api = process.env.OXIDOCKET_API ?? 'http://localhost:8080';

/** The fonts come with a stylesheet, where `build.license` does not see them. */
const fontLicenses = {
  name: 'font-licenses',
  generateBundle() {
    const texts = ['bricolage-grotesque', 'hanken-grotesk'].map((font) => readFileSync(new URL(`./node_modules/@fontsource-variable/${font}/LICENSE`, import.meta.url), 'utf8'));
    this.emitFile({ type: 'asset', fileName: 'licenses-fonts.txt', source: texts.join('\n\n') });
  },
};

export default defineConfig({
  plugins: [svelte(), pdfjsFiles(), pdfjsTurns(), fontLicenses],
  server: {
    port: Number(process.env.UI_PORT ?? 5173),
    proxy: { '/api': { target: api, changeOrigin: false } },
  },
  // Most of what is bundled asks for its license to come along.
  build: { outDir: 'dist', sourcemap: true, license: { fileName: 'licenses.md' } },
  worker: { format: 'es', plugins: () => [pdfjsTurns()] },
  // Bundled ahead for development, it would not be changed.
  optimizeDeps: { exclude: ['pdfjs-dist'] },
  test: { environment: 'node', server: { deps: { inline: [/pdfjs-dist/] } } },
  // Tests use Svelte's browser build (as the app does), so runes and effects
  // behave as in the browser and component tests (`// @vitest-environment
  // jsdom`) can mount; the server build never runs effects.
  resolve: process.env.VITEST ? { conditions: ['browser'] } : undefined,
});
