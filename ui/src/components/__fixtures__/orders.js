// SPDX-License-Identifier: MPL-2.0

import { flushSync } from 'svelte';
import { describe, it } from 'vitest';

/** Time for what follows an answer or an event. */
export const settle = async () => {
  await new Promise((done) => setTimeout(done, 40));
  flushSync();
};

/**
 * A save has an answer and a live event, and they come in any order: also when
 * nobody looks any more, or again. Every kind of save goes through all of them.
 * @param {string} what
 * @param {{ send: () => Promise<any>, answer: () => any, event?: () => any, leave?: () => any, back?: () => Promise<any>,
 *   saved: () => any, gone?: () => any, more?: () => Promise<any>, rest?: () => any, replace?: () => Promise<any>, kept?: () => any }} save
 *   `send` writes and sends; `answer` and `event` let the server speak; `leave`
 *   and `back` are the ways out and in. Then: `saved`, it is there once and
 *   nothing is unsaved; `gone`, no draft of it is left; `rest`, only what
 *   `more` wrote meanwhile is unsaved; `kept`, what `replace` wrote is.
 */
export function inAnyOrder(what, { send, answer, event, leave, back, saved, gone, more, rest, replace, kept }) {
  const after = async (...steps) => {
    for (const step of steps) {
      await step();
      await settle();
    }
  };
  describe(`${what}: whatever comes first`, () => {
    if (event) {
      it('the answer', () => after(send, answer, saved, event, saved));
      it('the event', () => after(send, event, answer, saved));
      if (more) it('the event, while one writes on', () => after(send, more, event, answer, rest));
    }
    if (leave) it('the way out', () => after(send, leave, answer, gone));
    if (back) {
      it('the way out and back in', () => after(send, leave, back, answer, event ?? (() => {}), saved));
      if (event) it('the way out and back in, and the event', () => after(send, leave, event, back, answer, saved));
      if (replace) it('the way out and back in, and other words', () => after(send, leave, back, replace, answer, kept));
    }
  });
}
