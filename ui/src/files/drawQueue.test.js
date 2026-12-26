// SPDX-License-Identifier: MPL-2.0

import { expect, it } from 'vitest';
import { COSTLY, createDrawQueue } from './drawQueue.js';

/** Jobs that end when told to, and the order in which they began. */
function setup(atOnce) {
  const enqueue = createDrawQueue(atOnce);
  const began = [];
  const ends = {};
  const add = (name, distance, signal = new AbortController().signal) =>
    enqueue(distance, () => (began.push(name), new Promise((resolve, reject) => (ends[name] = { resolve, reject }))), signal);
  return { began, ends, add };
}
const settle = () => new Promise((done) => setTimeout(done));

it('draws one at a time, the nearest first, as it is when the turn comes', async () => {
  const { began, ends, add } = setup();
  let reader = 1;
  const pages = [1, 5, 2].map((n) => add(n, () => Math.abs(n - reader)));
  await settle();
  expect(began).toEqual([1]);
  reader = 5;
  ends[1].resolve('one');
  expect(await pages[0]).toBe('one');
  await settle();
  expect(began).toEqual([1, 5]);
  ends[5].resolve();
  await settle();
  expect(began).toEqual([1, 5, 2]);
});

it('draws no more at once than it may', async () => {
  const { began, ends, add } = setup(() => 2);
  for (const n of [1, 2, 3, 4]) add(n, () => n);
  await settle();
  expect(began).toEqual([1, 2]);
  ends[2].resolve();
  await settle();
  expect(began).toEqual([1, 2, 3]);
});

it('draws one at a time of the same owner, and others meanwhile', async () => {
  const enqueue = createDrawQueue(() => 2);
  const began = [];
  const ends = {};
  for (const [name, owner] of [['a1', 'a'], ['a2', 'a'], ['b1', 'b']]) {
    enqueue(() => 0, () => new Promise((resolve) => (began.push(name), (ends[name] = resolve))), new AbortController().signal, owner);
  }
  await settle();
  expect(began).toEqual(['a1', 'b1']);
  ends.b1();
  await settle();
  expect(began).toEqual(['a1', 'b1']);
  ends.a1();
  await settle();
  expect(began).toEqual(['a1', 'b1', 'a2']);
});

it('goes on after a page that failed', async () => {
  const { began, ends, add } = setup();
  const first = add('bad', () => 0);
  add('good', () => 1);
  await settle();
  ends.bad.reject(new Error('damaged'));
  await expect(first).rejects.toThrow('damaged');
  await settle();
  expect(began).toEqual(['bad', 'good']);
});

it('drops a page that left before its turn', async () => {
  const { began, ends, add } = setup();
  const leaving = new AbortController();
  add('here', () => 0);
  const gone = add('gone', () => 1, leaving.signal);
  await settle();
  leaving.abort();
  await expect(gone).rejects.toMatchObject({ name: 'AbortError' });
  await expect(add('late', () => 0, leaving.signal)).rejects.toMatchObject({ name: 'AbortError' });
  ends.here.resolve();
  await settle();
  expect(began).toEqual(['here']);
});

it('draws one costly page at a time, and others meanwhile', async () => {
  const enqueue = createDrawQueue(() => 2);
  const began = [];
  const ends = {};
  const add = (name, distance, signal = new AbortController().signal) =>
    enqueue(() => distance, (permit, crowded) => (began.push([name, permit, crowded()]), new Promise((resolve, reject) => (ends[name] = { resolve, reject }))), signal, name);
  const leaving = new AbortController();
  const first = add('hog 1', 0);
  const second = add('hog 2', 1);
  const gone = add('hog 3', 2, leaving.signal);
  add('honest', 3);
  await settle();
  expect(began).toEqual([['hog 1', true, true], ['hog 2', false, true]]);
  ends['hog 2'].reject(COSTLY);
  await settle();
  ends['hog 3'].reject(COSTLY);
  await settle();
  expect(began.slice(2)).toEqual([['hog 3', false, true], ['honest', false, true]]);
  // One that left while it waited again is gone.
  leaving.abort();
  await expect(gone).rejects.toMatchObject({ name: 'AbortError' });
  ends.honest.resolve();
  await settle();
  expect(began).toHaveLength(4);
  // A new one does not get the permit before the one that waits for it.
  add('new', 0);
  await settle();
  expect(began.at(-1)).toEqual(['new', false, true]);
  ends['hog 1'].resolve('drawn');
  expect(await first).toBe('drawn');
  await settle();
  expect(began.at(-1)).toEqual(['hog 2', true, false]);
  ends['hog 2'].resolve('drawn, too');
  expect(await second).toBe('drawn, too');
});
