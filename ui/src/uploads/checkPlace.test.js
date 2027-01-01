// SPDX-License-Identifier: MPL-2.0
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { checkedPlace, LIMIT } from './checkPlace.js';

/** @type {any[]} */ let workers;
beforeEach(() => {
  workers = [];
  vi.useFakeTimers();
  vi.stubGlobal(
    'Worker',
    class {
      constructor(url, options) {
        Object.assign(this, { url: String(url), options, asked: [], ended: 0 });
        workers.push(this);
      }
      postMessage(what, transfer) {
        this.asked.push({ ...what, transfer });
      }
      terminate() {
        this.ended++;
      }
    },
  );
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});
const soon = () => vi.advanceTimersByTimeAsync(0);
const photo = (n = 1) => async () => Uint8Array.of(n);

describe('the check in a worker', () => {
  it('gives its answer, and the worker ends', async () => {
    const answer = checkedPlace(photo(), 'png');
    await soon();
    const [worker] = workers;
    // A file of ours: the page lets no other script run.
    expect([worker.url, worker.options]).toEqual([expect.stringMatching(/\/placeWorker\.js\b/), { type: 'module' }]);
    expect(worker.asked).toEqual([{ bytes: Uint8Array.of(1), kind: 'png', transfer: [expect.any(ArrayBuffer)] }]);
    worker.onmessage({ data: { place: 'none' } });
    expect(await answer).toEqual({ place: 'none' });
    expect(worker.ended).toBe(1);
  });
  it('asks when it takes too long or breaks, and never tries it in the page', async () => {
    // Someone waits for it.
    expect(LIMIT).toBe(20_000);
    const slow = checkedPlace(photo(), 'png');
    await vi.advanceTimersByTimeAsync(LIMIT - 1);
    expect(workers[0].ended).toBe(0);
    await vi.advanceTimersByTimeAsync(1);
    expect([await slow, workers[0].ended]).toEqual([{ place: 'unsure' }, 1]);
    const broken = checkedPlace(photo(), 'png');
    await soon();
    workers[1].onerror(new Event('error'));
    expect([await broken, workers[1].ended]).toEqual([{ place: 'unsure' }, 1]);
  });
  it('looks at one at a time, and each has all of the time', async () => {
    const answers = [1, 2, 3].map((n) => checkedPlace(photo(n), 'png'));
    await vi.advanceTimersByTimeAsync(LIMIT - 1);
    expect(workers).toHaveLength(1);
    workers[0].onmessage({ data: { place: 'none' } });
    await vi.advanceTimersByTimeAsync(LIMIT - 1);
    expect(workers).toHaveLength(2);
    workers[1].onmessage({ data: { place: 'none' } });
    await soon();
    workers[2].onmessage({ data: { place: 'none' } });
    expect(await Promise.all(answers)).toEqual(Array(3).fill({ place: 'none' }));
  });
  it('stops when the upload is canceled, before and after its turn', async () => {
    const [first, second] = [new AbortController(), new AbortController()];
    const answers = [checkedPlace(photo(), 'png', first.signal), checkedPlace(photo(), 'png', second.signal), checkedPlace(photo(3), 'png')].map((a) => a.catch((e) => e.name));
    await soon();
    second.abort();
    first.abort();
    await soon();
    expect([await answers[0], await answers[1], workers[0].ended]).toEqual(['AbortError', 'AbortError', 1]);
    // The third one had not to wait.
    expect([workers.length, workers[1].asked[0].bytes[0]]).toEqual([2, 3]);
    workers[1].onmessage({ data: { place: 'none' } });
    await answers[2];
  });
  it('tells when the file cannot be read, and goes on', async () => {
    await expect(checkedPlace(() => Promise.reject(new DOMException('x', 'NotReadableError')), 'png')).rejects.toThrow('x');
    const next = checkedPlace(photo(), 'png');
    await soon();
    workers[0].onmessage({ data: { place: 'none' } });
    expect(await next).toEqual({ place: 'none' });
  });
});
