// SPDX-License-Identifier: MPL-2.0

import { afterEach, expect, it, vi } from 'vitest';
import { hasArrived, onItsWay, resetOutbox, sendNew, takeAnswers } from './outbox.svelte.js';

afterEach(resetOutbox);

it('sends once per draft, and says what is on its way', async () => {
  const answer = Promise.withResolvers();
  const request = vi.fn(() => answer.promise);
  const took = vi.fn();
  const sent = sendNew('a', 'one', request, took);
  sendNew('a', 'two', request, took);
  expect(onItsWay('a')).toBe('one');
  expect(onItsWay('b')).toBeNull();
  answer.resolve('made');
  await sent;
  expect(request).toHaveBeenCalledTimes(1);
  expect(took.mock.calls).toEqual([['made', 'one']]);
  expect(onItsWay('a')).toBeNull();
});
it('answers the screen that shows the draft now', async () => {
  const [first, second, otherwise] = [vi.fn(), vi.fn(), vi.fn()];
  const stop = takeAnswers('a', first);
  const answer = Promise.withResolvers();
  const sent = sendNew('a', 'one', () => answer.promise, otherwise);
  const stopSecond = takeAnswers('a', second);
  // The first one going does not take the second along.
  stop();
  answer.resolve('made');
  await sent;
  expect([first, otherwise].flatMap((f) => f.mock.calls)).toEqual([]);
  expect(second).toHaveBeenCalledWith('made', 'one');
  stopSecond();
  await sendNew('a', 'two', async () => 'more', otherwise);
  expect(otherwise).toHaveBeenCalledWith('more', 'two');
});
it('works in a browser that has no `Promise.withResolvers`', async () => {
  const took = vi.fn();
  const { withResolvers } = Promise;
  Promise.withResolvers = undefined;
  try {
    await sendNew('a', 'one', async () => 'made', took);
    const sent = sendNew('a', 'two', () => new Promise(() => {}), took);
    expect(hasArrived('a', 'seen')).toBe(true);
    await sent;
  } finally {
    Promise.withResolvers = withResolvers;
  }
  expect(took.mock.calls).toEqual([['made', 'one'], ['seen', 'two']]);
});
it('lets go of what is refused', async () => {
  await expect(sendNew('a', 'one', async () => { throw new Error('offline'); }, vi.fn())).rejects.toThrow('offline');
  expect(onItsWay('a')).toBeNull();
});
it('tells the next person nothing', async () => {
  const answer = Promise.withResolvers();
  const took = vi.fn();
  const sent = sendNew('a', 'one', () => answer.promise, took);
  resetOutbox();
  const theirs = Promise.withResolvers();
  const next = sendNew('a', 'theirs', () => theirs.promise, took);
  answer.resolve('made');
  await sent;
  expect(took).not.toHaveBeenCalled();
  expect(onItsWay('a')).toBe('theirs');
  theirs.resolve('mine');
  await next;
  expect(took).toHaveBeenCalledWith('mine', 'theirs');
});
