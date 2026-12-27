// SPDX-License-Identifier: MPL-2.0

import { expect, it, vi } from 'vitest';
import { answerFor } from './answers.js';
import { connection, openReal, pdf } from './pdfForTests.js';

// PDF.js takes as long as it takes on a busy computer.
vi.setConfig({ testTimeout: 60_000 });

const LONG = Array.from({ length: 9000 }, (_, i) => `${i} 0 m 9 9 l S`).join('\n');
const TEXT = `BT /T 9 Tf ${'(a) Tj 0 1 Td '.repeat(5000)} ET`;
const turn = () => new Promise((resolve) => setTimeout(resolve));
/** What was begun at PDF.js, and has to come to an end. */
const stages = {
  'it is opened': () => [],
  'it is open': async (doc) => (await doc(), []),
  'a page is asked for': async (doc) => [(await doc()).getPage(1)],
  'the links of a page are read': async (doc) => [(await (await doc()).getPage(1)).getAnnotations()],
  'a page is read': async (doc) => {
    // PDF.js itself never settles this one when its document is closed. The stream below it is what counts.
    (await (await doc()).getPage(1)).getOperatorList();
    return [];
  },
  'a text is asked for': async (doc) => [(await (await doc()).getPage(2)).streamTextContent().getReader().read()],
  'a text is read': async (doc) => {
    const reader = (await (await doc()).getPage(2)).streamTextContent().getReader();
    await reader.read();
    const all = async () => {
      while (!(await reader.read()).done);
    };
    return [all()];
  },
  'a text was canceled': async (doc) => {
    const reader = (await (await doc()).getPage(2)).streamTextContent().getReader();
    await reader.read();
    return [reader.cancel(new Error('left'))];
  },
};

it.each(Object.keys(stages))('leaves nothing at PDF.js without an answer when the worker ends while %s', async (stage) => {
  const [page, reader] = connection();
  const answers = answerFor(page);
  const task = openReal(pdf([LONG, TEXT]), [answers.port, reader]);
  const begun = [task.promise, ...(await stages[stage](() => task.promise))];
  const settled = Promise.allSettled(begun);
  if (stage !== 'it is open') expect(answers.open).toBeGreaterThan(0);
  answers.end();
  // Leaving a page cancels its text after that, too.
  await Promise.all([task.destroy(), settled]);
  await turn();
  expect(answers.open).toBe(0);
});

it('does not keep what the worker has answered', async () => {
  const [page, reader] = connection();
  const answers = answerFor(page);
  const task = openReal(pdf([LONG, TEXT]), [answers.port, reader]);
  const doc = await task.promise;
  await (await doc.getPage(1)).getOperatorList();
  await (await doc.getPage(2)).getTextContent();
  await (await doc.getPage(2)).getAnnotations();
  await turn();
  await turn();
  expect(answers.open).toBe(0);
  await task.destroy();
});

it('answers a text that is canceled only when the worker is gone', async () => {
  const [page, reader] = connection();
  const answers = answerFor(page);
  const task = openReal(pdf([LONG, TEXT]), [answers.port, reader]);
  const text = (await (await task.promise).getPage(2)).streamTextContent().getReader();
  await text.read();
  answers.end();
  await text.cancel(new Error('left'));
  await task.destroy();
  expect(answers.open).toBe(0);
});
