// SPDX-License-Identifier: MPL-2.0

/**
 * How long a document may take. It counts real time, and not how often a timer
 * ran: a document can flood the page with messages from its workers, and then
 * timers do not run. So `check` is also called for every such message.
 */
export function createPatience({ resting, now = () => performance.now() }) {
  const clocks = new Set();
  let last = now();

  function check() {
    const time = now();
    const passed = resting() ? 0 : time - last;
    last = time;
    for (const clock of [...clocks]) {
      clock.left -= passed;
      if (clock.left <= 0 && clocks.delete(clock)) clock.end();
    }
  }

  return {
    check,
    /**
     * Call `end` once `limit` ms of work have passed. Time that is not the
     * document's (`resting`) does not count.
     * @returns {() => void} stop
     */
    start(limit, end) {
      check();
      const clock = { left: limit, end };
      clocks.add(clock);
      const timer = setInterval(check, 500);
      return () => {
        clearInterval(timer);
        clocks.delete(clock);
      };
    },
  };
}
