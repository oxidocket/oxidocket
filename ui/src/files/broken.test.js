// SPDX-License-Identifier: MPL-2.0

import { expect, it } from 'vitest';
import { createBroken } from './broken.js';

it('keeps nothing of an answer once it is there, nor of one that failed', async () => {
  const broken = createBroken();
  const [good, bad] = [Promise.withResolvers(), Promise.withResolvers()];
  const waiting = [broken.or(good.promise), broken.or(bad.promise)];
  expect(broken.waiting).toBe(2);
  good.resolve('list');
  expect(await waiting[0]).toBe('list');
  expect(broken.waiting).toBe(1);
  bad.reject(new Error('canceled'));
  await expect(waiting[1]).rejects.toThrow('canceled');
  expect(broken.waiting).toBe(0);
});

it('tells all that wait, and everyone later at once, of the first problem', async () => {
  const broken = createBroken();
  const never = new Promise(() => {});
  const waiting = [broken.or(never), broken.or(never)];
  broken.reject(new Error('first'));
  broken.reject(new Error('second'));
  for (const each of waiting) await expect(each).rejects.toThrow('first');
  expect(broken.waiting).toBe(0);
  await expect(broken.or(never)).rejects.toThrow('first');
  await expect(broken.or(Promise.resolve('late'))).rejects.toThrow('first');
  // Nobody has to look after an answer that fails later.
  await expect(broken.or(Promise.reject(new Error('late')))).rejects.toThrow('first');
  expect(broken.waiting).toBe(0);
  expect((await broken.told).message).toBe('first');
});
