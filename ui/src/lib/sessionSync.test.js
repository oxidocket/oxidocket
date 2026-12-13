// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it, vi } from 'vitest';
import { createSessionSync, noteSignedInUser } from './sessionSync.js';

describe('noteSignedInUser', () => {
  const memory = () => {
    const m = new Map();
    return { getItem: (k) => m.get(k) ?? null, setItem: (k, v) => m.set(k, String(v)) };
  };

  it('says when this browser now shows someone other than last time (an SSO login, a fresh page load)', () => {
    const storage = memory();
    expect(noteSignedInUser('alice', storage)).toBe(true);
    expect(noteSignedInUser('alice', storage)).toBe(false);
    expect(noteSignedInUser('bob', storage)).toBe(true);
    expect(noteSignedInUser('bob', storage)).toBe(false);
  });

  it('copes with storage being unavailable', () => {
    const broken = {
      getItem: () => { throw new Error('blocked'); },
      setItem: () => { throw new Error('blocked'); },
    };
    expect(noteSignedInUser('alice', broken)).toBe(true);
    expect(noteSignedInUser('alice', null)).toBe(true);
  });
});

/** BroadcastChannels in one "browser": a message reaches every other instance. */
function fakeChannels() {
  const all = new Set();
  class Channel {
    constructor(name) {
      this.name = name;
      this.onmessage = null;
      all.add(this);
    }
    postMessage(data) {
      for (const c of all) if (c !== this && c.name === this.name) c.onmessage?.({ data });
    }
    close() {
      all.delete(this);
    }
  }
  return Channel;
}

/** Windows sharing localStorage: setItem fires `storage` in the other windows only. */
function fakeWindows() {
  const store = new Map();
  const wins = [];
  const make = () => {
    const listeners = new Set();
    const win = {
      localStorage: {
        getItem: (k) => store.get(k) ?? null,
        setItem: (k, v) => {
          store.set(k, v);
          for (const w of wins) if (w !== win) w.fire({ key: k, newValue: v });
        },
      },
      addEventListener: (t, fn) => t === 'storage' && listeners.add(fn),
      removeEventListener: (t, fn) => listeners.delete(fn),
      fire: (e) => listeners.forEach((fn) => fn(e)),
    };
    wins.push(win);
    return win;
  };
  return make;
}

describe('createSessionSync', () => {
  it('tells other tabs about sign-in and sign-out (BroadcastChannel)', () => {
    const Channel = fakeChannels();
    const a = createSessionSync({ BroadcastChannel: Channel });
    const b = createSessionSync({ BroadcastChannel: Channel });
    const heard = vi.fn();
    const mine = vi.fn();
    b.listen(heard);
    a.listen(mine);
    a.announce('signin', 'user-2');
    a.announce('signout');
    expect(heard.mock.calls.map((c) => c[0])).toEqual([
      { type: 'signin', userId: 'user-2' },
      { type: 'signout', userId: null },
    ]);
    expect(mine).not.toHaveBeenCalled();
  });

  it('falls back to storage events without BroadcastChannel', () => {
    const make = fakeWindows();
    const a = createSessionSync({ BroadcastChannel: undefined, win: make() });
    const b = createSessionSync({ BroadcastChannel: undefined, win: make() });
    const heard = vi.fn();
    b.listen(heard);
    a.announce('signin', 'u1');
    a.announce('signin', 'u1'); // repeated announcements still arrive
    expect(heard).toHaveBeenCalledTimes(2);
    expect(heard).toHaveBeenLastCalledWith({ type: 'signin', userId: 'u1' });
  });

  it('ignores malformed messages and stops listening', () => {
    const Channel = fakeChannels();
    const a = createSessionSync({ BroadcastChannel: Channel });
    const b = createSessionSync({ BroadcastChannel: Channel });
    const heard = vi.fn();
    const stop = b.listen(heard);
    new Channel('oxidocket.session').postMessage({ type: 'nonsense' });
    stop();
    a.announce('signout');
    expect(heard).not.toHaveBeenCalled();
  });
});
