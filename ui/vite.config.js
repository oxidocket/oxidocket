// SPDX-License-Identifier: MPL-2.0

import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { reviewedSinks } from './sinks.js';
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

// A file for each shared component is slow to load: a browser asks for few at
// a time over HTTP/1.1. So the first screen comes in few files: what every
// screen needs, small parts that many share, and all it takes to read and write
// a text. The first group that wants a module gets it, with what it imports.
const chunks = [
  { name: 'main', tags: ['$initial'] },
  {
    name: 'parts',
    minShareCount: 2,
    test: /\/src\/(components\/(AreaSwitches|Badge|ColorSwatches|DialogError|DocsLink|EmptyState|Lozenge|PausedNote|Select|Tabs|Textarea)\.|issues\/TypeIcon\.|routes\/projects\/(AreaSwitches|TicketsOff)\.|lib\/(colors|home|text|total)\.|uploads\/bytes\.|state\/arrival\.|spaces\/words\.)/,
  },
  { name: 'texts', test: /\/src\/issues\/IssueDetail\.svelte/ },
  { name: 'texts', test: /\/src\//, minShareCount: 4 },
].map((group, i, { length }) => ({ ...group, priority: length - i }));

export default defineConfig({
  plugins: [svelte(), pdfjsFiles(), pdfjsTurns(), reviewedSinks(), fontLicenses],
  server: {
    port: Number(process.env.UI_PORT ?? 5173),
    proxy: { '/api': { target: api, changeOrigin: false } },
  },
  // Most of what is bundled asks for its license to come along.
  build: { outDir: 'dist', sourcemap: true, license: { fileName: 'licenses.md' }, rolldownOptions: { output: { codeSplitting: { groups: chunks } } } },
  worker: { format: 'es', plugins: () => [pdfjsTurns(), reviewedSinks()] },
  // Bundled ahead for development, it would not be changed.
  optimizeDeps: { exclude: ['pdfjs-dist'] },
  // The time limit is for what hangs: some tests take seconds, and three times
  // as long on a slow computer.
  test: { environment: 'node', testTimeout: 30_000, server: { deps: { inline: [/pdfjs-dist/] } } },
  // Tests use Svelte's browser build (as the app does), so runes and effects
  // behave as in the browser and component tests (`// @vitest-environment
  // jsdom`) can mount; the server build never runs effects.
  resolve: {
    alias: { 'decode-named-character-reference': fileURLToPath(new URL('./src/editor/namedReference.js', import.meta.url)) },
    ...(process.env.VITEST && { conditions: ['browser'] }),
  },
});
