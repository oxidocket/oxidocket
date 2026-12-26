// SPDX-License-Identifier: MPL-2.0

// A request belongs to the person who sent it. Once they have signed out,
// nothing after its `await` may run: not with the answer, not with an error.
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { api, onBeforeWrite, onIdentityChanged, onMaintenance, onUnauthorized, setDisplayedUser } from './api.js';

const json = (status, body) => new Response(status === 204 ? null : JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });
const settle = () => new Promise((done) => setTimeout(done, 5));
/** What the promise has come to: nothing, as long as it is pending. */
function watch(promise) {
  const seen = vi.fn();
  promise.then(seen, seen).finally(seen);
  return seen;
}

/** Everything that sends a request. */
const SENDS = {
  get: () => api.get('/things'),
  'get, in full': () => api.get('/things', { full: true }),
  'get, a file': () => api.get('/things', { blob: true }),
  list: () => api.list('/things'),
  post: () => api.post('/things', { a: 1 }),
  'post, a refusal expected': () => api.post('/things', { a: 1 }, { auth: false }),
  put: () => api.put('/things', { a: 1 }),
  patch: () => api.patch('/things', { a: 1 }),
  delete: () => api.delete('/things'),
  send: () => api.send('GET', '/things'),
  upload: () => api.upload('/things', new FormData()),
};
const READS = ['get', 'get, in full', 'get, a file', 'list', 'send'];
/** Every way it can end. */
const ENDS = {
  'an answer': json.bind(null, 200, { items: [], next_cursor: 'more' }),
  'nothing to say': json.bind(null, 204),
  refused: json.bind(null, 422, { type: 'validation_failed' }),
  'signed out': json.bind(null, 401, {}),
  maintenance: json.bind(null, 503, { type: 'maintenance' }),
  'someone else': json.bind(null, 409, { type: 'identity_changed' }),
  'no connection': () => {
    throw new TypeError('failed');
  },
};
const LEAVE = {
  'signs out': () => setDisplayedUser(null),
  'makes way for another': () => setDisplayedUser('jonas'),
  'signs out and on again': () => (setDisplayedUser(null), setDisplayedUser('mara')),
};

/** The requests that arrived: `{ signal, answer(make) }`, whether sent by fetch or by XMLHttpRequest. */
let sent;
const told = vi.fn();
class FakeXhr {
  upload = {};
  headers = {};
  open() {}
  setRequestHeader() {}
  send() {
    sent.push({
      answer: async (make) => {
        let res;
        try {
          res = make();
        } catch {
          return this.onerror();
        }
        Object.assign(this, { status: res.status, responseText: await res.text(), getResponseHeader: (k) => res.headers.get(k) });
        this.onload();
      },
    });
  }
}
beforeEach(() => {
  sent = [];
  told.mockClear();
  vi.stubGlobal('XMLHttpRequest', FakeXhr);
  vi.stubGlobal('fetch', (_, init) => {
    const { promise, resolve, reject } = Promise.withResolvers();
    init.signal?.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')));
    sent.push({ signal: init.signal, answer: async (make) => { try { resolve(make()); } catch (e) { reject(e); } } });
    return promise;
  });
  for (const on of [onUnauthorized, onIdentityChanged, onMaintenance]) on(told);
  setDisplayedUser('mara');
});
afterEach(() => {
  vi.unstubAllGlobals();
  for (const on of [onUnauthorized, onIdentityChanged, onMaintenance, onBeforeWrite]) on(null);
  setDisplayedUser(null);
});

for (const [leaving, leave] of Object.entries(LEAVE)) {
  it.each(Object.keys(SENDS))(`%s: silent once the person ${leaving}, however it ends`, async (name) => {
    for (const end of Object.values(ENDS)) {
      sent = [];
      setDisplayedUser('mara');
      const seen = watch(SENDS[name]());
      await settle();
      expect(sent).toHaveLength(1);
      leave();
      await sent[0].answer(end);
      await settle();
      expect(seen).not.toHaveBeenCalled();
      expect(told).not.toHaveBeenCalled();
      // Nor is the next page of a list asked for.
      expect(sent).toHaveLength(1);
    }
  });
}

it.each(Object.keys(SENDS))('%s: tells the person who is still there', async (name) => {
  for (const end of [ENDS['nothing to say'], ENDS['no connection']]) {
    sent = [];
    const seen = watch(SENDS[name]());
    await settle();
    // Refreshing who they are changes nobody.
    setDisplayedUser('mara');
    await sent[0].answer(end);
    await settle();
    expect(seen).toHaveBeenCalled();
  }
});

it.each(['get', 'send'])('%s: drops an answer whose text is still arriving', async (name) => {
  const body = Promise.withResolvers();
  const seen = watch(SENDS[name]());
  await settle();
  await sent[0].answer(() => Object.assign(json(200, {}), { json: () => body.promise, text: () => body.promise }));
  await settle();
  setDisplayedUser('jonas');
  body.resolve('"Private plan"');
  await settle();
  expect(seen).not.toHaveBeenCalled();
});

it.each(Object.keys(SENDS))('%s: stops a read of someone who left, never a save', async (name) => {
  watch(SENDS[name]());
  await settle();
  setDisplayedUser(null);
  expect(!!sent[0].signal?.aborted).toBe(READS.includes(name));
});

it('stops a read that has a signal of its own, too', async () => {
  const ctrl = new AbortController();
  watch(api.get('/things', { signal: ctrl.signal }));
  await settle();
  expect(sent[0].signal.aborted).toBe(false);
  setDisplayedUser(null);
  expect(sent[0].signal.aborted).toBe(true);
});

it('lets a screen cancel its upload, and hear of it only while the person is here', async () => {
  vi.stubGlobal('XMLHttpRequest', class extends FakeXhr { abort() { this.onabort(); } });
  const start = async () => {
    const ctrl = new AbortController();
    const seen = watch(api.upload('/things', new FormData(), { signal: ctrl.signal }));
    await settle();
    return [ctrl, seen];
  };
  const [stop, here] = await start();
  stop.abort();
  const [later, gone] = await start();
  setDisplayedUser('jonas');
  later.abort();
  await settle();
  expect(here).toHaveBeenCalledWith(expect.objectContaining({ name: 'AbortError' }));
  expect(gone).not.toHaveBeenCalled();
});

it('still lets a screen cancel its own read, and hear of it', async () => {
  const ctrl = new AbortController();
  const read = api.get('/things', { signal: ctrl.signal });
  await settle();
  ctrl.abort();
  await expect(read).rejects.toMatchObject({ name: 'AbortError' });
});

it('never sends a write that waited while the person changed', async () => {
  const check = Promise.withResolvers();
  onBeforeWrite(() => check.promise);
  const seen = [api.post('/things', {}), api.upload('/things', new FormData())].map(watch);
  setDisplayedUser('jonas');
  check.resolve(null);
  await settle();
  expect(sent).toEqual([]);
  for (const s of seen) expect(s).not.toHaveBeenCalled();
});

it('says nothing of an upload that is stopped once the person has left', async () => {
  let xhr;
  vi.stubGlobal('XMLHttpRequest', class extends FakeXhr {
    constructor() {
      super();
      xhr = this;
    }
    abort() {
      this.onabort();
    }
  });
  const own = new AbortController();
  const here = watch(api.upload('/things', new FormData(), { signal: own.signal }));
  await settle();
  setDisplayedUser('jonas');
  own.abort();
  await settle();
  expect(xhr).toBeDefined();
  expect(here).not.toHaveBeenCalled();
});

it('says nothing more of the progress of an upload', async () => {
  let xhr;
  vi.stubGlobal('XMLHttpRequest', class extends FakeXhr { constructor() { super(); xhr = this; } });
  const progress = vi.fn();
  watch(api.upload('/things', new FormData(), { onProgress: progress }));
  await settle();
  xhr.upload.onprogress({ lengthComputable: true, loaded: 1, total: 2 });
  setDisplayedUser('jonas');
  xhr.upload.onprogress({ lengthComputable: true, loaded: 2, total: 2 });
  expect(progress.mock.calls).toEqual([[0.5]]);
});

it('keeps what was asked before anyone signed on, and what is the same for everyone', async () => {
  setDisplayedUser(null);
  const early = watch(api.get('/auth/providers'));
  await settle();
  setDisplayedUser('mara');
  const shared = watch(api.get('/instance', { anyone: true }));
  await settle();
  setDisplayedUser('jonas');
  for (const s of sent) await s.answer(ENDS['an answer']);
  await settle();
  expect(early).toHaveBeenCalled();
  expect(shared).toHaveBeenCalled();
});

it('reads with a signal of its own in a browser that cannot join signals', async () => {
  vi.stubGlobal('fetch', async () => new Response('{"ok":true}', { headers: { 'content-type': 'application/json' } }));
  const any = AbortSignal.any;
  AbortSignal.any = undefined;
  try {
    setDisplayedUser('u1');
    await expect(api.get('/me', { signal: new AbortController().signal })).resolves.toEqual({ ok: true });
  } finally {
    AbortSignal.any = any;
  }
});
