// SPDX-License-Identifier: MPL-2.0

import { expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import { pdfjsFiles, pdfjsTurns } from '../../vite-pdfjs.js';

it('ships the licenses of PDF.js and of what comes with it, and no WebAssembly', () => {
  const files = new Map();
  pdfjsFiles().generateBundle.call({ emitFile: ({ fileName, source }) => files.set(fileName.replace(/^assets\/pdfjs-[\d.]+\//, ''), String(source)) });
  expect(files.get('LICENSE')).toContain('Apache License');
  for (const name of ['cmaps/LICENSE', 'standard_fonts/LICENSE_FOXIT', 'standard_fonts/LICENSE_LIBERATION', 'iccs/LICENSE', 'wasm/LICENSE_OPENJPEG', 'wasm/LICENSE_JBIG2']) expect([...files.keys()]).toContain(name);
  expect([...files.keys()].filter((name) => name.endsWith('.wasm'))).toEqual([]);
});

it('has PDF.js look at the clock after each order when it draws', () => {
  const file = 'node_modules/pdfjs-dist/legacy/build/pdf.renderer.mjs';
  const { code } = pdfjsTurns().transform(readFileSync(file, 'utf8'), `/x/${file}`);
  expect(code).toContain('const EXECUTION_STEPS = 0;');
  expect(() => pdfjsTurns().transform('', `/x/${file}`)).toThrow('PDF.js has changed');
});
