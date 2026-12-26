// SPDX-License-Identifier: MPL-2.0

import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { createRetry } from './retry.js';

let run;
let trouble;
let retry;
beforeEach(() => {
  vi.useFakeTimers();
  run = vi.fn();
  trouble = [];
  retry = createRetry(run, (on) => trouble.push(on));
});
afterEach(() => vi.useRealTimers());
const offline = { status: 0 };

it('tries again by itself after one failure, without a word', () => {
  retry.failed(offline);
  vi.advanceTimersByTime(1000);
  expect(run).toHaveBeenCalledTimes(1);
  expect(trouble).toEqual([]);
});
it('says so when it keeps failing, goes on trying, and takes it back once it works', () => {
  for (let i = 0; i < 4; i++) {
    retry.failed(offline);
    vi.advanceTimersByTime(30_000);
  }
  expect(run).toHaveBeenCalledTimes(4);
  expect(trouble.at(-1)).toBe(true);
  retry.worked();
  expect(trouble.at(-1)).toBe(false);
  vi.advanceTimersByTime(60_000);
  expect(run).toHaveBeenCalledTimes(4);
});
it('says so at once when trying again cannot help', () => {
  retry.failed({ status: 403 });
  vi.advanceTimersByTime(60_000);
  expect(trouble).toEqual([true]);
  expect(run).not.toHaveBeenCalled();
});
it('leaves an ended session to the sign-on dialog', () => {
  retry.failed({ status: 401 });
  vi.advanceTimersByTime(60_000);
  expect(trouble).toEqual([]);
  expect(run).not.toHaveBeenCalled();
});
it('stops when nobody looks any more', () => {
  retry.failed(offline);
  retry.stop();
  vi.advanceTimersByTime(60_000);
  expect(run).not.toHaveBeenCalled();
});
