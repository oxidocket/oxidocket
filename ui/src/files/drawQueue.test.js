// SPDX-License-Identifier: MPL-2.0

import { afterEach, describe, expect, it, vi } from 'vitest';
import { BRIEF, COSTLY, createDrawQueue, LARGE, TURN } from './drawQueue.js';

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
    const claims = {};
    const add = (name, { distance = 0, signal = new AbortController().signal, owner = name, slow = false } = {}) =>
      enqueue(
        () => distance,
        (permit, large, claim) => {
          claims[name] = claim;
          log.push(`${name} ${permit ? 'permit' : 'cheap'}${large ? ' large' : ''}`);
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
    return { add, ends, claims, after };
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
    for (const [name, distance] of [['old', 0], ['far', 2], ['near', 1]]) add(name, { distance });
    await after(0);
    ends.near.reject(COSTLY);
    await after(0);
    ends.far.reject(COSTLY);
    expect(await after(TURN)).toEqual(['old hold', 'near permit']);
    expect(await after(TURN)).toEqual(['near hold', 'far permit']);
    expect(await after(TURN)).toEqual(['far hold', 'old go']);
    ends.old.resolve();
    expect(await after(0)).toEqual(['near go']);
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

  it('that are new start level with what the others have worked until now', async () => {
    const { add, ends, after } = pages();
    add('hog');
    add('slow', { distance: 1 });
    // It has not been asked how long it worked, as its time is not over.
    await after(BRIEF - 100);
    add('new');
    ends.slow.resolve();
    await after(0);
    ends.new.reject(COSTLY);
    expect(await after(100)).toEqual(['hog hold', 'new permit']);
    expect(await after(TURN)).toEqual(['new hold', 'hog go']);
  });
  it('that are new start with the least, when the others have not worked the same', async () => {
    const { add, ends, after } = pages();
    add('long', { slow: true });
    add('map');
    await after(0);
    ends.map.reject(COSTLY);
    await after(10 * TURN);
    add('new', { distance: 1 });
    await after(0);
    ends.new.reject(COSTLY);
    ends.long.held();
    expect(await after(0)).toEqual(['map permit']);
    expect(await after(TURN)).toEqual(['map hold', 'new permit']);
  });

  it('are not charged for the time in which they are held', async () => {
    const { add, ends, after } = pages();
    const leaving = new AbortController();
    add('a1', { owner: 'a', signal: leaving.signal }).catch(() => {});
    add('a2', { owner: 'a', distance: 1 });
    add('b', { distance: 2 });
    await after(0);
    ends.b.reject(COSTLY);
    expect(await after(TURN + 400)).toEqual(['a1 hold', 'b permit']);
    leaving.abort();
    await after(0);
    ends.a2.reject(COSTLY);
    expect(await after(100)).toEqual(['b hold', 'a2 permit']);
  });
  it('that need much memory are drawn one after the other, and held ones keep it', async () => {
    const { add, ends, after } = pages();
    add('a');
    add('b', { distance: 1 });
    await after(0);
    ends.a.reject(LARGE);
    expect(await after(0)).toEqual(['a permit large']);
    ends.b.reject(LARGE);
    // It waits for the other one to be done, and not only to be held.
    expect(await after(10 * TURN)).toEqual([]);
    add('small');
    await after(0);
    ends.small.reject(COSTLY);
    expect(await after(TURN)).toEqual(['a hold', 'small permit']);
    expect(await after(TURN)).toEqual([]);
    ends.a.resolve();
    expect(await after(0)).toEqual(['b cheap large']);
    ends.b.reject(COSTLY);
    expect(await after(0)).toEqual([]);
    ends.small.resolve();
    expect(await after(0)).toEqual(['b permit large']);
  });
  it('that turn out to be large can go on when no other one is', async () => {
    const { add, ends, claims, after } = pages();
    add('a');
    add('b', { distance: 1 });
    await after(0);
    expect([claims.a(), claims.a(), claims.b()]).toEqual([true, true, false]);
    ends.b.reject(LARGE);
    expect(await after(0)).toEqual([]);
    ends.a.resolve();
    expect(await after(0)).toEqual(['b permit large']);
    expect(claims.b()).toBe(true);
  });
  it.each(['is left', 'fails', 'was cancelled'])('that are large make room when one %s', async (how) => {
    const { add, ends, claims, after } = pages(() => 3);
    const leaving = new AbortController();
    const first = add('a', { signal: leaving.signal });
    first.catch(() => {});
    add('b', { distance: 1 });
    add('c', { distance: 2 });
    await after(0);
    expect([claims.a(), claims.b(), claims.c()]).toEqual([true, false, false]);
    ends.b.reject(LARGE);
    ends.c.reject(LARGE);
    add('small', { distance: 3 });
    // It does not wait for any of them.
    expect(await after(0)).toEqual(['small cheap']);
    how === 'is left' ? leaving.abort() : ends.a.reject(new Error(how));
    expect(await after(0)).toEqual(['b permit large']);
    await expect(first).rejects.toThrow();
  });
  it('that are large go on after they were held', async () => {
    const { add, ends, after } = pages();
    add('a');
    await after(0);
    ends.a.reject(LARGE);
    await after(0);
    add('b');
    await after(0);
    ends.b.reject(COSTLY);
    expect(await after(TURN)).toEqual(['a hold', 'b permit']);
    ends.b.resolve();
    expect(await after(0)).toEqual(['a go']);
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

describe('documents', () => {
  afterEach(() => void vi.useRealTimers());

  /** Pages that work for `cost` milliseconds, and say when they are done. */
  function documents() {
    vi.useFakeTimers();
    const enqueue = createDrawQueue(() => 2);
    const start = performance.now();
    /** When each page was done. */
    const done = {};
    /** For each document, how long it has worked. */
    const worked = {};
    const running = new Map();
    /** Also what works just now. */
    const spent = (owner) => (worked[owner] ?? 0) + (running.has(owner) ? performance.now() - running.get(owner) : 0);
    const add = (owner, page, cost, { distance = page, signal = new AbortController().signal, cheap = 100 } = {}) =>
      enqueue(
        () => distance,
        (permit) => {
          const { promise, resolve, reject } = Promise.withResolvers();
          let [left, since, timer] = [cost, 0, 0];
          const stop = () => {
            clearTimeout(timer);
            left -= performance.now() - since;
            worked[owner] = spent(owner);
            running.delete(owner);
          };
          const go = () => {
            since = performance.now();
            running.set(owner, since);
            const price = permit ? Infinity : cheap;
            timer = setTimeout(() => (stop(), left > 0 ? reject(COSTLY) : resolve()), Math.min(left, price));
          };
          signal.addEventListener('abort', () => (clearTimeout(timer), running.delete(owner), reject(signal.reason)));
          go();
          return { done: promise, hold: async () => stop(), go };
        },
        signal,
        owner,
      ).then(() => (done[`${owner}${page}`] = performance.now() - start), () => {});
    const many = (owner, pages, cost, more) => {
      for (let page = 1; page <= pages; page++) add(owner, page, cost, more);
    };
    const after = (ms) => vi.advanceTimersByTimeAsync(ms);
    return { add, many, done, spent, after };
  }

  it.each([1, 3])('let an honest page wait for each of them (%i), not for each of their pages', async (others) => {
    for (const pages of [1, 8, 40]) {
      const { add, many, done, after } = documents();
      for (const name of ['x', 'y', 'z'].slice(0, others)) many(name, pages, 1800);
      add('map', 1, 2000);
      await after(300_000);
      // Its own 2 seconds, as long for each other one, and a turn.
      expect(done.map1).toBeLessThan(2000 * (others + 1) + TURN);
    }
  });

  it('share when one comes later', async () => {
    const { many, add, done, spent, after } = documents();
    many('old', 40, 1800);
    await after(20_000);
    add('new', 1, 60_000);
    const before = spent('old');
    await after(10_000);
    // Neither has to catch up with the other.
    expect(spent('old') - before).toBeGreaterThan(4000);
    expect(spent('old') - before).toBeLessThan(7000);
    expect(done.new1).toBeUndefined();
  });

  it('that come back share, too: neither far ahead of the others nor behind them', async () => {
    const { add, many, done, spent, after } = documents();
    many('reader', 10, 1800);
    await after(30_000);
    expect(done.reader10).toBeDefined();
    // It has worked for 18 seconds, and nothing is left. Another one comes.
    add('map', 1, 60_000);
    await after(5000);
    const [reader, map] = [spent('reader'), spent('map')];
    many('reader', 10, 1800);
    await after(10_000);
    expect(Math.abs(spent('reader') - reader - (spent('map') - map))).toBeLessThan(1200);
  });

  it('get no advantage from drawing their pages anew', async () => {
    const { add, many, done, after } = documents();
    add('map', 1, 4000);
    for (let i = 0; i < 20; i++) {
      const zoom = new AbortController();
      many('x', 8, 1800, { signal: zoom.signal, distance: -1 });
      await after(1000);
      zoom.abort();
      await after(0);
    }
    expect(done.map1).toBeLessThan(10_000);
  });

  it('get no advantage when their pages come one by one', async () => {
    const { add, done, spent, after } = documents();
    add('map', 1, 10_000);
    let coming = true;
    (async () => {
      for (let page = 1; coming; page++) {
        await add('x', page, 900, { distance: -1 });
        await new Promise((resolve) => setTimeout(resolve, 10));
      }
    })();
    await after(25_000);
    expect(spent('map')).toBeGreaterThan(7000);
    await after(15_000);
    expect(done.map1).toBeDefined();
    coming = false;
    await after(5000);
  });
  it('are charged for what they do without the permit', async () => {
    const { add, many, done, after } = documents();
    add('hog', 1, 100_000);
    // Nothing in them is costly at once.
    many('slow', 20, 2500, { cheap: Infinity });
    add('map', 1, 2000);
    await after(60_000);
    expect(done.map1).toBeLessThan(9000);
  });

  it('go on side by side, and each draws first what is in view', async () => {
    const { add, done, spent, after } = documents();
    for (const name of ['a', 'b']) for (const page of [1, 2, 3, 4]) add(name, page, 1500, { distance: Math.abs(page - 3) });
    await after(8000);
    expect(Math.abs(spent('a') - spent('b'))).toBeLessThan(1000);
    for (const name of ['a', 'b']) expect(done[`${name}3`]).toBeLessThan(done[`${name}1`] ?? Infinity);
    await after(8000);
    expect(Object.keys(done)).toHaveLength(8);
  });
});
