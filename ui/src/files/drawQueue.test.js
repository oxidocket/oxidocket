// SPDX-License-Identifier: MPL-2.0

import { afterEach, describe, expect, it, vi } from 'vitest';
import { BRIEF, COSTLY, createDrawQueue, TURN } from './drawQueue.js';

/** Jobs that end when told to, and the order in which they began. */
function setup(atOnce) {
  const enqueue = createDrawQueue(atOnce);
  const began = [];
  const ends = {};
  const add = (name, distance, signal = new AbortController().signal) =>
    enqueue(distance, () => (began.push(name), { done: new Promise((resolve, reject) => (ends[name] = { resolve, reject })) }), signal);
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
    enqueue(() => 0, () => ({ done: new Promise((resolve) => (began.push(name), (ends[name] = resolve))) }), new AbortController().signal, owner);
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

describe('costly pages', () => {
  afterEach(() => void vi.useRealTimers());

  /** Pages that say what happens to them. They are held at once when asked, unless `slow`. */
  function pages(atOnce = () => 2) {
    vi.useFakeTimers();
    const enqueue = createDrawQueue(atOnce);
    const log = [];
    const ends = {};
    const add = (name, { distance = 0, signal = new AbortController().signal, owner = name, slow = false } = {}) =>
      enqueue(
        () => distance,
        (permit) => {
          log.push(`${name} ${permit ? 'permit' : 'cheap'}`);
          return {
            done: new Promise((resolve, reject) => {
              ends[name] = { resolve, reject };
              signal.addEventListener('abort', () => reject(signal.reason));
            }),
            hold: () => (log.push(`${name} hold`), slow ? new Promise((held) => (ends[name].held = held)) : Promise.resolve()),
            go: () => log.push(`${name} go`),
          };
        },
        signal,
        owner,
      );
    const after = async (ms) => {
      await vi.advanceTimersByTimeAsync(ms);
      return log.splice(0);
    };
    return { add, ends, after };
  }

  it('are drawn one at a time, and others meanwhile', async () => {
    const { add, ends, after } = pages();
    const first = add('hog 1');
    const second = add('hog 2', { distance: 1 });
    add('honest', { distance: 2 });
    expect(await after(0)).toEqual(['hog 1 permit', 'hog 2 cheap']);
    ends['hog 2'].reject(COSTLY);
    expect(await after(0)).toEqual(['honest cheap']);
    ends.honest.resolve();
    // One that waits for the permit gets it before one that may not need it.
    ends['hog 1'].resolve('drawn');
    add('new');
    expect(await after(0)).toEqual(['new cheap', 'hog 2 permit']);
    expect(await first).toBe('drawn');
    ends['hog 2'].resolve('drawn, too');
    expect(await second).toBe('drawn, too');
  });

  it('take turns, and nobody begins again', async () => {
    const { add, ends, after } = pages();
    for (const name of ['a', 'b']) add(name).catch(() => {});
    await after(0);
    ends.b.reject(COSTLY);
    expect(await after(TURN - 1)).toEqual([]);
    expect(await after(1)).toEqual(['a hold', 'b permit']);
    expect(await after(TURN)).toEqual(['b hold', 'a go']);
    expect(await after(TURN)).toEqual(['a hold', 'b go']);
    ends.b.resolve();
    expect(await after(0)).toEqual(['a go']);
    // Nobody waits any more.
    expect(await after(20 * TURN)).toEqual([]);
  });

  it('that have worked least go first, then the nearest', async () => {
    const { add, ends, after } = pages();
    add('old');
    await after(4 * TURN);
    add('far', { distance: 2 });
    add('near', { distance: 1 });
    await after(0);
    ends.near.reject(COSTLY);
    await after(0);
    ends.far.reject(COSTLY);
    expect(await after(TURN)).toEqual(['old hold', 'near permit']);
    expect(await after(TURN)).toEqual(['near hold', 'far permit']);
    expect(await after(TURN)).toEqual(['far hold', 'near go']);
    ends.near.resolve();
    // It has worked for one turn, and the old one for five.
    expect(await after(3 * TURN)).toEqual(['far go']);
    ends.far.resolve();
    expect(await after(0)).toEqual(['old go']);
  });

  it('go on only when the one before them has really stopped', async () => {
    const { add, ends, after } = pages();
    add('a', { slow: true });
    add('b');
    await after(0);
    ends.b.reject(COSTLY);
    expect(await after(5 * TURN)).toEqual(['a hold']);
    ends.a.held();
    expect(await after(0)).toEqual(['b permit']);
    // One that ends instead of stopping is over.
    add('c', { slow: true }).catch(() => {});
    await after(0);
    ends.b.resolve();
    ends.a.resolve();
    ends.c.reject(COSTLY);
    expect(await after(0)).toEqual(['c permit']);
    add('d');
    await after(0);
    ends.d.reject(COSTLY);
    expect(await after(TURN)).toEqual(['c hold']);
    ends.c.resolve();
    expect(await after(0)).toEqual(['d permit']);
    ends.c.held();
    ends.d.resolve();
    expect(await after(TURN)).toEqual([]);
  });

  it('that do not stop at once have worked for all that time', async () => {
    const { add, ends, after } = pages();
    add('slow', { slow: true });
    add('map');
    await after(0);
    ends.map.reject(COSTLY);
    // Nothing can interrupt what it has ordered.
    expect(await after(10 * TURN)).toEqual(['slow hold']);
    ends.slow.held();
    expect(await after(0)).toEqual(['map permit']);
    expect(await after(9 * TURN)).toEqual([]);
    ends.map.resolve();
    expect(await after(0)).toEqual(['slow go']);
  });
  it('give up their place when they left while others had their turn', async () => {
    const { add, ends, after } = pages();
    const leaving = new AbortController();
    const gone = add('a', { signal: leaving.signal });
    gone.catch(() => {});
    add('b');
    await after(0);
    ends.b.reject(COSTLY);
    await after(TURN);
    leaving.abort();
    await expect(gone).rejects.toMatchObject({ name: 'AbortError' });
    expect(await after(3 * TURN)).toEqual([]);
    ends.b.resolve();
    expect(await after(0)).toEqual([]);
  });

  it('keep their document from drawing another page', async () => {
    const { add, ends, after } = pages();
    add('a1', { owner: 'a' });
    add('b');
    add('a2', { owner: 'a' });
    await after(0);
    ends.b.reject(COSTLY);
    expect(await after(TURN)).toEqual(['a1 hold', 'b permit']);
    expect(await after(TURN)).toEqual(['b hold', 'a1 go']);
    ends.a1.resolve();
    // It has not worked yet.
    expect(await after(0)).toEqual(['a2 cheap', 'b go']);
  });

  it('are those, too, that take long without the permit while others wait', async () => {
    const { add, ends, after } = pages();
    add('hog', { slow: true });
    add('slow', { distance: 1 });
    expect(await after(2 * BRIEF)).toEqual(['hog permit', 'slow cheap']);
    add('plain', { distance: 2 });
    expect(await after(BRIEF - 1)).toEqual(['hog hold']);
    expect(await after(1)).toEqual(['slow hold', 'plain cheap']);
    ends.plain.resolve();
    // It does not go on without the permit.
    expect(await after(BRIEF)).toEqual([]);
    ends.hog.resolve();
    expect(await after(0)).toEqual(['slow go']);
  });

  it('make room for others where only one is drawn at a time', async () => {
    const { add, ends, after } = pages(() => 1);
    add('hog');
    add('plain');
    expect(await after(TURN)).toEqual(['hog permit', 'hog hold', 'plain cheap']);
    ends.plain.resolve();
    expect(await after(0)).toEqual(['hog go']);
  });
});
