// SPDX-License-Identifier: MPL-2.0

// A file on the server, read in parts. PDF.js asks for the parts it needs, so
// the first page of a large file is there soon. We fetch them ourselves and
// not PDF.js, to try again when the connection breaks and to know why a
// document stops: access can end while someone reads.
import { api, BASE } from '../lib/api.js';
import { isRetryable } from '../lib/connection.js';
import { backoffDelay } from '../lib/live.js';

/** PDF.js asks for multiples of this. The server unseals 1 MiB at a time. */
export const PART = 2 ** 18;
const TRIES = 5;

/**
 * Why a file cannot be shown: `gone` (deleted, or no access any more),
 * `changed` (it is another file now), `offline`, `signedOut`, `maintenance`,
 * `refused` (for another reason); and from pdfDocument.js `password`,
 * `damaged`, `slow`, `browser` (it cannot draw in a worker), `code`.
 */
export class FileProblem extends Error {
  /** @param {string} reason */
  constructor(reason) {
    super(`The file cannot be shown: ${reason}`);
    this.name = 'FileProblem';
    this.reason = reason;
  }
}

/** Why the server refuses, when there is no use in trying again at once. */
function reasonOf({ status, maintenance }) {
  if (maintenance) return 'maintenance';
  return { 401: 'signedOut', 404: 'gone', 410: 'gone', 416: 'changed' }[status] ?? 'refused';
}

/**
 * Open the file at `url`, an address of our own API.
 * @param {string} url
 * @param {{ signal?: AbortSignal, request?: typeof api.get, wait?: (ms: number) => Promise<void>, onproblem?: (problem: FileProblem) => void }} [opts]
 *   `signal`: do not open it any more; once it is open, `close` ends it.
 *   `onproblem`: told once, when a part could not be read; nothing can be read after that.
 */
export async function openFile(url, { signal, request = api.get, wait = (ms) => new Promise((done) => setTimeout(done, ms)), onproblem } = {}) {
  if (!url.startsWith(`${BASE}/`)) throw new FileProblem('gone');
  const path = url.slice(BASE.length);
  const leaving = new AbortController();
  let etag = null;
  let pending = 0;

  /** The bytes from `begin` up to `end`, or the whole file where the server or a proxy does not know ranges. */
  async function fetchPart(begin, end) {
    const headers = { Range: `bytes=${begin}-${end - 1}`, ...(etag && { 'If-Range': etag }) };
    for (let attempt = 0; ; attempt++) {
      try {
        return await request(path, { headers, bytes: true, full: true, signal: leaving.signal });
      } catch (e) {
        if (leaving.signal.aborted) throw e;
        // 408: the server waited too long for us, or for itself.
        if (e.status !== 408 && !isRetryable(e)) throw new FileProblem(reasonOf(e));
        if (attempt === TRIES) throw new FileProblem('offline');
        await wait(backoffDelay(attempt));
        leaving.signal.throwIfAborted();
      }
    }
  }

  const close = () => leaving.abort();
  signal?.throwIfAborted();
  signal?.addEventListener('abort', close, { once: true });
  const first = await fetchPart(0, PART).finally(() => signal?.removeEventListener('abort', close));
  etag = first.etag;
  const total = /\/(\d+)$/.exec(first.headers.get('content-range') ?? '')?.[1];
  const start = new Uint8Array(first.data);

  return {
    size: total ? Number(total) : start.length,
    start,
    /** Whether we wait for the server, and not for PDF.js. */
    get waiting() {
      return pending > 0;
    },
    /** @returns {Promise<Uint8Array|null>} null after `close`, or after a problem */
    async read(begin, end) {
      pending++;
      try {
        const part = await fetchPart(begin, end);
        if (!part.headers.get('content-range')) throw new FileProblem('changed');
        return new Uint8Array(part.data);
      } catch (e) {
        if (leaving.signal.aborted) return null;
        leaving.abort();
        onproblem?.(e);
        return null;
      } finally {
        pending--;
      }
    },
    close,
  };
}
