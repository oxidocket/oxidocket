// SPDX-License-Identifier: MPL-2.0

import { expect } from 'vitest';

/**
 * Check that the time `run(make(n))` takes grows about as fast as `n`. Eight
 * times the text takes 8 times as long when it is read once, and 64 times when
 * every character looks at all others. (No limit in milliseconds: those depend
 * on the machine.)
 */
export async function expectLinear(make, run, n) {
  const best = async (input) => {
    let least = Infinity;
    for (let i = 0; i < 3; i++) {
      const start = performance.now();
      await run(input);
      least = Math.min(least, performance.now() - start);
    }
    return least;
  };
  const small = make(n);
  const large = make(8 * n);
  await run(small);
  // Under half a millisecond, the clock and not the work decides.
  expect((await best(large)) / Math.max(0.5, await best(small))).toBeLessThan(30);
}
