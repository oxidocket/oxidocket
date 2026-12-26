// SPDX-License-Identifier: MPL-2.0

import { readFileSync } from 'node:fs';
import { expect, it, vi } from 'vitest';

const imports = (name) => [...readFileSync(`src/files/${name}`, 'utf8').matchAll(/^import '(.+)';$/gm)].map((m) => m[1]);

it('is in both workers, and so are the budgets, all before PDF.js', () => {
  expect(imports('pdfReader.worker.js')).toEqual(['./pong.js', './readerLimits.js', 'pdfjs-dist/legacy/build/pdf.worker.min.mjs']);
  expect(imports('pdfPainter.worker.js')).toEqual(['./pace.js', './pong.js', 'pdfjs-dist/legacy/build/pdf.renderer.min.mjs']);
});

it('answers only its own question', async () => {
  const worker = Object.assign(new EventTarget(), { postMessage: vi.fn() });
  vi.stubGlobal('self', worker);
  await import('./pong.js');
  for (const data of [{ action: 'test' }, 'ping']) worker.dispatchEvent(new MessageEvent('message', { data }));
  expect(worker.postMessage.mock.calls).toEqual([['pong']]);
  vi.unstubAllGlobals();
});
