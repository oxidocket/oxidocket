// SPDX-License-Identifier: MPL-2.0

import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { createPatience } from './patience.js';

let time;
let resting;
let patience;
beforeEach(() => {
  vi.useFakeTimers();
  time = 0;
  resting = false;
  patience = createPatience({ resting: () => resting, now: () => time });
});
afterEach(() => vi.useRealTimers());

it('counts real time, also when no timer runs', () => {
  const end = vi.fn();
  patience.start(30_000, end);
  time = 29_999;
  patience.check();
  expect(end).not.toHaveBeenCalled();
  time = 30_000;
  patience.check();
  patience.check();
  expect(end).toHaveBeenCalledTimes(1);
});

it('looks by itself, and not after it was stopped', () => {
  const [end, never] = [vi.fn(), vi.fn()];
  patience.start(1000, end);
  patience.start(1000, never)();
  time = 1000;
  vi.advanceTimersByTime(500);
  expect(end).toHaveBeenCalledTimes(1);
  expect(never).not.toHaveBeenCalled();
});

it('does not count time that is not the document’s', () => {
  const end = vi.fn();
  patience.start(1000, end);
  resting = true;
  time = 60_000;
  patience.check();
  resting = false;
  time = 60_900;
  patience.check();
  expect(end).not.toHaveBeenCalled();
  time = 61_000;
  patience.check();
  expect(end).toHaveBeenCalled();
});

it('gives each piece of work its own time', () => {
  const end = vi.fn();
  time = 5000;
  patience.start(1000, end);
  patience.check();
  expect(end).not.toHaveBeenCalled();
});

it('has clocks that rest on their own', () => {
  let time = 0;
  const patience = createPatience({ resting: () => false, now: () => time });
  const [slow, other] = [vi.fn(), vi.fn()];
  let held = false;
  const stops = [patience.start(100, slow, () => held), patience.start(150, other)];
  time = 60;
  patience.check();
  held = true;
  time = 140;
  patience.check();
  expect(slow).not.toHaveBeenCalled();
  held = false;
  time = 170;
  patience.check();
  expect(slow).not.toHaveBeenCalled();
  expect(other).toHaveBeenCalledOnce();
  time = 180;
  patience.check();
  expect(slow).toHaveBeenCalledOnce();
  stops.forEach((stop) => stop());
});
