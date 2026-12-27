// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it, vi } from 'vitest';
import { ApiError } from '../lib/api.js';
import { openFile, PART } from './rangeFile.js';

const URL = '/api/v1/attachments/a/content';
const bytes = Uint8Array.from({ length: PART + 1000 }, (_, i) => i % 251);
/** A server with `content`, and what it was asked. */
function server(content = bytes, { ranges = true, etag = '"one"' } = {}) {
  const state = { content, etag, fail: [], asked: [] };
  const request = vi.fn(async (path, { headers, signal }) => {
    signal.throwIfAborted();
    state.asked.push([path, headers]);
    const failure = state.fail.shift();
    if (failure) throw failure;
    const [, begin, end] = /bytes=(\d+)-(\d+)/.exec(headers.Range).map(Number);
    const whole = !ranges || (headers['If-Range'] && headers['If-Range'] !== state.etag);
    const part = whole ? state.content : state.content.slice(begin, end + 1);
    return { data: part.buffer, etag: state.etag, headers: new Headers(whole ? {} : { 'content-range': `bytes ${begin}-${begin + part.length - 1}/${state.content.length}` }) };
  });
  return Object.assign(state, { request });
}
const wait = () => Promise.resolve();
const lost = () => new ApiError(0, {});

describe('openFile', () => {
  it('ends when the document is closed before its start is there', async () => {
    const leaving = new AbortController();
    const removed = vi.spyOn(leaving.signal, 'removeEventListener');
    const asked = [];
    const request = (_, { signal }) => (asked.push(signal), new Promise((_resolve, reject) => signal.addEventListener('abort', () => reject(signal.reason))));
    const file = openFile(URL, { request, wait, signal: leaving.signal });
    leaving.abort();
    await expect(file).rejects.toMatchObject({ name: 'AbortError' });
    expect(asked.map((signal) => signal.aborted)).toEqual([true]);
    await openFile(URL, { ...server(), signal: new AbortController().signal });
    expect(removed).toHaveBeenCalledTimes(1);
  });

  it('reads the start, and then the parts it is asked for', async () => {
    const s = server();
    const file = await openFile(URL, s);
    expect([file.size, file.start.length]).toEqual([bytes.length, PART]);
    expect(await file.read(PART, bytes.length)).toEqual(bytes.slice(PART));
    expect(s.asked).toEqual([
      ['/attachments/a/content', { Range: `bytes=0-${PART - 1}` }],
      ['/attachments/a/content', { Range: `bytes=${PART}-${bytes.length - 1}`, 'If-Range': '"one"' }],
    ]);
  });

  it('takes the whole file from a server without ranges', async () => {
    const file = await openFile(URL, server(bytes, { ranges: false }));
    expect([file.size, file.start.length]).toEqual([bytes.length, bytes.length]);
  });

  it('asks nobody but our own server', async () => {
    for (const url of ['https://evil.example/a.pdf', '//evil.example/api/v1/a', '/api/v10/a', 'data:application/pdf,a']) {
      const s = server();
      await expect(openFile(url, s)).rejects.toMatchObject({ reason: 'gone' });
      expect(s.request).not.toHaveBeenCalled();
    }
  });

  it('tries again when the connection breaks, and says when it gives up', async () => {
    const s = server();
    const delays = [];
    const problems = [];
    const file = await openFile(URL, { ...s, wait: async (ms) => void delays.push(ms), onproblem: (p) => problems.push(p.reason) });
    s.fail.push(lost(), new ApiError(503, {}));
    expect(await file.read(0, 10)).toHaveLength(10);
    expect(delays).toHaveLength(2);
    s.fail.push(...Array.from({ length: 6 }, lost));
    expect(await file.read(0, 10)).toBeNull();
    expect(problems).toEqual(['offline']);
    expect(await file.read(0, 10)).toBeNull();
    expect(problems).toHaveLength(1);
  });

  it.each([
    [404, 'gone'],
    [410, 'gone'],
    [401, 'signedOut'],
    [403, 'refused'],
    [400, 'refused'],
    [416, 'changed'],
  ])('knows that %i means %s, at once', async (status, reason) => {
    const s = server();
    const onproblem = vi.fn();
    const file = await openFile(URL, { ...s, wait, onproblem });
    s.fail.push(new ApiError(status, {}));
    expect(await file.read(0, 10)).toBeNull();
    expect(onproblem.mock.calls).toEqual([[expect.objectContaining({ reason })]]);
    s.fail.push(new ApiError(status, {}));
    await expect(openFile(URL, { ...s, wait })).rejects.toMatchObject({ reason });
  });

  it('takes maintenance for what it is, and asks again after a timeout of the server', async () => {
    const s = server();
    s.fail.push(new ApiError(503, { type: 'maintenance' }));
    await expect(openFile(URL, { ...s, wait })).rejects.toMatchObject({ reason: 'maintenance' });
    s.fail.push(new ApiError(408, {}));
    expect((await openFile(URL, { ...s, wait })).size).toBe(bytes.length);
  });

  it('never mixes the parts of two files', async () => {
    const s = server();
    const onproblem = vi.fn();
    const file = await openFile(URL, { ...s, wait, onproblem });
    s.etag = '"two"';
    expect(await file.read(0, 10)).toBeNull();
    expect(onproblem.mock.calls[0][0].reason).toBe('changed');
  });

  it('is quiet once it is closed', async () => {
    const s = server();
    const onproblem = vi.fn();
    const file = await openFile(URL, { ...s, wait, onproblem });
    const reading = file.read(0, 10);
    expect(file.waiting).toBe(true);
    file.close();
    await reading;
    expect(file.waiting).toBe(false);
    expect(await file.read(0, 10)).toBeNull();
    expect(onproblem).not.toHaveBeenCalled();
  });
});
