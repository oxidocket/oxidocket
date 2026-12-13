// SPDX-License-Identifier: MPL-2.0

// Screen-reader announcements for live updates, throttled: a lone change is
// read as it is; a burst becomes one summary ("4 updates by Ada and Grace"),
// so a busy project doesn't drown out everything else.

/**
 * @param {{ set: (text: string) => void, delay?: number, maxWait?: number,
 *           timers?: { setTimeout: Function, clearTimeout: Function } }} opts
 */
export function createAnnouncer({ set, delay = 1500, maxWait = 5000, timers = globalThis }) {
  let buffer = [];
  let timer = null;
  let firstAt = 0;

  function flush() {
    timer = null;
    if (!buffer.length) return;
    const items = buffer;
    buffer = [];
    if (items.length === 1) return set(items[0].text);
    const people = [...new Set(items.map((i) => i.who).filter(Boolean))];
    const names = people.length <= 2 ? people.join(' and ') : `${people.slice(0, 2).join(', ')} and ${people.length - 2} others`;
    set(`${items.length} updates${names ? ` by ${names}` : ''}`);
  }

  return {
    /** @param {string} text @param {string} [who] */
    say(text, who) {
      const now = Date.now();
      if (!buffer.length) firstAt = now;
      buffer.push({ text, who });
      timers.clearTimeout(timer);
      // Wait for a quiet moment, but never longer than maxWait.
      const wait = Math.max(0, Math.min(delay, firstAt + maxWait - now));
      timer = timers.setTimeout(flush, wait);
    },
    dispose() {
      timers.clearTimeout(timer);
      buffer = [];
    },
  };
}
