// SPDX-License-Identifier: MPL-2.0

// The files PDF.js fetches by name while it reads a document: character maps,
// the 14 standard fonts, a color profile, and the image decoders that work
// without WebAssembly, which our CSP forbids. They are served from our own
// origin, under the version so that they can be cached forever.
import { readdirSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('./node_modules/pdfjs-dist/', import.meta.url));
const { version } = JSON.parse(readFileSync(`${root}package.json`, 'utf8'));
const WANTED = { cmaps: /./, standard_fonts: /./, iccs: /./, wasm: /_nowasm_fallback\.js$|^LICENSE_(?!QCMS|QUICKJS|PDFJS_Q)/ };

/** Adds them to a build, and says where they are: `__PDFJS_FILES__` ends with a slash. */
export function pdfjsFiles() {
  const base = `assets/pdfjs-${version}/`;
  return {
    name: 'pdfjs-files',
    config: (_, { command }) => ({ define: { __PDFJS_FILES__: JSON.stringify(command === 'build' ? `/${base}` : '/node_modules/pdfjs-dist/') } }),
    generateBundle() {
      this.emitFile({ type: 'asset', fileName: `${base}LICENSE`, source: readFileSync(`${root}LICENSE`) });
      for (const [folder, wanted] of Object.entries(WANTED)) {
        for (const name of readdirSync(root + folder).filter((n) => wanted.test(n))) {
          this.emitFile({ type: 'asset', fileName: `${base}${folder}/${name}`, source: readFileSync(`${root}${folder}/${name}`) });
        }
      }
    },
  };
}
