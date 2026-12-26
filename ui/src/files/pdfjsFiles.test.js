// SPDX-License-Identifier: MPL-2.0

import { expect, it } from 'vitest';
import { pdfjsFiles } from '../../vite-pdfjs.js';

it('ships the licenses of PDF.js and of what comes with it, and no WebAssembly', () => {
  const files = new Map();
  pdfjsFiles().generateBundle.call({ emitFile: ({ fileName, source }) => files.set(fileName.replace(/^assets\/pdfjs-[\d.]+\//, ''), String(source)) });
  expect(files.get('LICENSE')).toContain('Apache License');
  for (const name of ['cmaps/LICENSE', 'standard_fonts/LICENSE_FOXIT', 'standard_fonts/LICENSE_LIBERATION', 'iccs/LICENSE', 'wasm/LICENSE_OPENJPEG', 'wasm/LICENSE_JBIG2']) expect([...files.keys()]).toContain(name);
  expect([...files.keys()].filter((name) => name.endsWith('.wasm'))).toEqual([]);
});
