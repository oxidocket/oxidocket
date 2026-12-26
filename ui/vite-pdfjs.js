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

/**
 * PDF.js begins to unpack all images of a page at once: 40 scans in a file of
 * 500 KB need 16 GB then, and the tab crashes. So each one waits for its turn
 * (`imageTurn` in src/files/readerBudget.js). A new version of PDF.js that has
 * no such place ends the build, and not the protection.
 */
const CHANGES = [
  [
    '    PDFImage.buildImage({\n      xref: this.xref,\n',
    `    // Changed by OxiDocket: one large image after the other.
    if (globalThis.imageTurn && !(await globalThis.imageTurn(objId, dict))) {
      this._sendImgData(objId, null, cacheGlobally);
      return;
    }
`,
  ],
  // An image that is too large is left out without a word. The reader is told.
  ['      const msg = "Image exceeded maximum allowed size and was removed.";\n', '      globalThis.imageRemoved?.();\n'],
];
export function pdfjsTurns() {
  return {
    name: 'pdfjs-turns',
    transform(code, id) {
      if (!/pdfjs-dist\/legacy\/build\/pdf\.worker\.mjs/.test(id)) return null;
      const changed = CHANGES.reduce((text, [place, added]) => {
        if (text.split(place).length !== 2) throw new Error('PDF.js has changed: vite-pdfjs.js does not find the images of a page');
        return text.replace(place, () => added + place);
      }, code);
      return { code: changed, map: null };
    },
  };
}
