// SPDX-License-Identifier: MPL-2.0

// The single gateway from the UI to the server. The UI talks ONLY to the
// documented /api/v1 endpoints: anything the UI can do, an API client can do.
import { noteServerTime } from './clock.js';

export const BASE = '/api/v1';
const MAX_PAGES = 50;

/** "in about 5 minutes" for a Retry-After in seconds (null: unknown). */
export function retryPhrase(secs) {
  if (secs == null) return 'in a few minutes';
  const mins = Math.round(secs / 60);
  if (mins <= 1) return 'in about a minute';
  if (mins < 60) return `in about ${mins} minutes`;
  const hours = Math.round(mins / 60);
  return hours === 1 ? 'in about an hour' : `in about ${hours} hours`;
}

let instanceName = 'OxiDocket';
/** The instance's name, for messages written by the client (set from GET /instance). */
export function setInstanceName(name) {
  instanceName = name || 'OxiDocket';
}

/** Join sentences, adding the full stop a fragment is missing. */
const sentences = (...parts) =>
  parts
    .map((p) => String(p ?? '').trim())
    .filter(Boolean)
    .map((p) => (/[.!?]$/.test(p) ? p : `${p}.`))
    .join(' ');

/** Retry-After as seconds: delta-seconds or an HTTP date. */
function parseRetryAfter(value) {
  if (!value) return null;
  if (/^\d+$/.test(value.trim())) return Number(value);
  const at = Date.parse(value);
  return Number.isNaN(at) ? null : Math.max(0, Math.round((at - Date.now()) / 1000));
}

/** Error carrying an RFC 9457 problem body from the API. */
export class ApiError extends Error {
  /** @param {number} status @param {any} problem @param {Headers} [headers] */
  constructor(status, problem, headers) {
    const maintenance = status === 503 && problem?.type === 'maintenance';
    const retryAfter = parseRetryAfter(headers?.get('retry-after'));
    super(
      maintenance
        ? // The server's detail already says when to retry; only our fallback needs it.
          problem.detail?.trim()
          ? sentences(problem.detail)
          : sentences(`${instanceName} is in maintenance mode, so changes are paused`, `Try again ${retryPhrase(retryAfter)}`)
        : problem?.detail || problem?.title || `HTTP ${status}`,
    );
    this.name = 'ApiError';
    this.status = status;
    this.problem = problem;
    /** field -> messages, for validation_failed */
    this.fieldErrors = problem?.errors ?? {};
    /** Writes are paused by maintenance mode (503 `maintenance`). */
    this.maintenance = maintenance;
    /** Seconds the server asked us to wait, or null. */
    this.retryAfter = retryAfter;
    /** The response's ETag (a 409 carries the current version's). */
    this.etag = headers?.get('etag') ?? null;
  }
}

let unauthorized = null;
let beforeWrite = null;

/**
 * Register a check run before every write (anything but GET). Returning a
 * message refuses the write: e.g. while another tab has switched accounts,
 * nothing is sent as the wrong person. Calls with `auth: false` (sign-in,
 * sign-out) always go through.
 * The check may return a promise: the write then waits for it.
 * @param {(() => string|null|Promise<string|null>) | null} check
 */
export function onBeforeWrite(check) {
  beforeWrite = check;
}
/** Register a handler for 401s on authenticated calls (session expired). */
export function onUnauthorized(handler) {
  unauthorized = handler;
}

// The user this page shows. Sent on writes so the server refuses them (409
// `identity_changed`) if this browser's session now belongs to someone
// else (another tab or an SSO login switched accounts).
/** @type {{ id: string, left: AbortController } | null} a new object each time someone signs on */
let person = null;
let identityChanged = null;
/** @param {string|null} id the signed-in user this page shows */
export function setDisplayedUser(id) {
  if (id === (person?.id ?? null)) return;
  person?.left.abort();
  person = id ? { id, left: new AbortController() } : null;
}

/**
 * A request belongs to the person who sent it. Once they have signed out,
 * nobody waits for it any more: its promise never settles, so no code after
 * the `await` runs, not even a `finally`, for whoever signs on next. Reads are
 * canceled; a write on its way is left to arrive. State that outlives the
 * screens and remembers that something is on its way must forget that with
 * `onForget` (lib/forget.js).
 *
 * What was asked before anyone signed on, or is the same for everyone
 * (`anyone: true`), belongs to nobody and is always answered.
 */
function sender({ anyone = false } = {}) {
  const me = anyone ? null : person;
  const here = () => !me || me === person;
  return {
    id: me?.id,
    here,
    /**
     * The signal for a request: a read ends when the person leaves. Safari before 17.4
     * cannot join signals; there the read goes on, and `keep` drops its answer.
     */
    signal: (method, own) => (method !== 'GET' || !me ? own : own ? (AbortSignal.any?.([own, me.left.signal]) ?? own) : me.left.signal),
    /** The outcome of a step, as long as the person is here. @template T @param {Promise<T>} step @returns {Promise<T>} */
    keep: (step) =>
      new Promise((resolve, reject) => {
        step.then(
          (value) => here() && resolve(value),
          (error) => here() && reject(error),
        );
      }),
  };
}
/** Register a handler for writes refused because the account changed (409 `identity_changed`). */
export function onIdentityChanged(handler) {
  identityChanged = handler;
}

let maintenanceHandler = null;
/** Register a handler for writes refused by maintenance mode (503 `maintenance`). */
export function onMaintenance(handler) {
  maintenanceHandler = handler;
}

function buildInit(method, body, raw, { signal, headers } = {}) {
  const init = {
    method,
    signal,
    credentials: 'same-origin',
    // Required on unsafe methods for cookie sessions (CSRF protection).
    headers: { 'X-Requested-With': 'oxidocket', Accept: 'application/json', ...headers },
  };
  if (raw !== undefined) {
    init.headers['Content-Type'] = 'application/json';
    init.body = raw;
  } else if (body instanceof FormData || body instanceof Blob) {
    init.body = body;
  } else if (body !== undefined) {
    init.headers['Content-Type'] = 'application/json';
    init.body = JSON.stringify(body);
  }
  return init;
}

async function readBody(res) {
  if (res.status === 204) return null;
  const type = res.headers.get('content-type') ?? '';
  return type.includes('json') ? res.json() : res.text();
}

let reachability = null;
/** Register a handler told whether each request reached the server (offline notice). */
export function onReachability(handler) {
  reachability = handler;
}

let answered = null;
/** Register a handler given each successful JSON answer (what it says of files, state/references.svelte.js). */
export function onAnswer(handler) {
  answered = handler;
}

async function doFetch(path, init) {
  const asked = Date.now();
  try {
    const res = await fetch(BASE + path, init);
    noteServerTime(res.headers?.get('date'), asked);
    reachability?.(true);
    return res;
  } catch (e) {
    if (e?.name === 'AbortError') throw e;
    reachability?.(false);
    throw new ApiError(0, { title: 'Network error', detail: 'Could not reach the server. Check your connection and try again.' });
  }
}

/**
 * @param {string} method
 * @param {string} path  path under /api/v1, with query string
 * @param {any} [body]
 * @param {{ signal?: AbortSignal, headers?: Record<string,string>, auth?: boolean, full?: boolean, blob?: boolean, bytes?: boolean, anyone?: boolean }} [opts]
 *   `auth: false` marks calls where a 401 is an expected answer (login).
 *   `anyone: true` marks what is the same for everyone (see `sender`).
 *   `blob: true` resolves to the content of a file, as a Blob; `bytes: true` as an ArrayBuffer.
 *   `full: true` resolves to `{ data, etag, headers }` instead of the body
 *   (`{ data: null, notModified: true, etag }` for a 304).
 */
/**
 * Before any write: the write guard, then the headers that name the user
 * this page shows. Returns the request's headers.
 */
async function prepare(method, opts, from) {
  const write = method !== 'GET' && opts.auth !== false;
  const refusal = write ? await beforeWrite?.() : null;
  if (refusal) throw Object.assign(new ApiError(0, { title: 'Not sent', detail: refusal }), { blocked: true });
  return write && from.id ? { ...opts.headers, 'X-Oxidocket-User': from.id } : opts.headers;
}

/** The error for a failed response, after telling the app-wide handlers (session, maintenance, account switch). */
function failure(status, data, headers, opts) {
  if (status === 401 && opts.auth !== false) unauthorized?.();
  const err = new ApiError(status, typeof data === 'object' && data ? data : { detail: data }, headers);
  if (err.maintenance) maintenanceHandler?.(err);
  if (status === 409 && err.problem?.type === 'identity_changed') {
    err.identityChanged = true;
    identityChanged?.(err);
  }
  return err;
}

async function request(method, path, body, opts = {}) {
  const from = sender(opts);
  const headers = await from.keep(prepare(method, opts, from));
  const res = await from.keep(doFetch(path, buildInit(method, body, undefined, { signal: from.signal(method, opts.signal), headers })));
  // A conditional read (`If-None-Match`) whose answer hasn't changed.
  if (res.status === 304 && opts.full) return { data: null, notModified: true, etag: res.headers.get('etag'), headers: res.headers };
  const data = await from.keep(res.ok && opts.blob ? res.blob() : res.ok && opts.bytes ? res.arrayBuffer() : readBody(res));
  if (!res.ok) throw failure(res.status, data, res.headers, opts);
  if (!opts.blob) answered?.(data);
  return opts.full ? { data, etag: res.headers.get('etag'), headers: res.headers } : data;
}

/**
 * POST a form or a file with upload progress (fetch cannot report it, so this uses
 * XMLHttpRequest), with the same guard, headers and errors as `request`.
 * @param {string} path
 * @param {FormData | Blob} form
 * @param {{ onProgress?: (fraction: number) => void, signal?: AbortSignal, headers?: Record<string, string> }} [opts]
 */
async function upload(path, form, { onProgress, signal, headers: more } = {}) {
  const from = sender();
  const headers = await from.keep(prepare('POST', { headers: more }, from));
  return new Promise((resolve, reject) => {
    if (signal?.aborted) return reject(new DOMException('The upload was canceled', 'AbortError'));
    const xhr = new XMLHttpRequest();
    xhr.open('POST', BASE + path);
    for (const [k, v] of Object.entries({ 'X-Requested-With': 'oxidocket', Accept: 'application/json', ...headers })) xhr.setRequestHeader(k, v);
    xhr.upload.onprogress = (e) => e.lengthComputable && from.here() && onProgress?.(e.loaded / e.total);
    xhr.onload = () => {
      if (!from.here()) return;
      const type = xhr.getResponseHeader('content-type') ?? '';
      let data = xhr.responseText;
      try {
        if (type.includes('json') && data) data = JSON.parse(data);
      } catch {
        /* keep the text */
      }
      if (xhr.status >= 200 && xhr.status < 300) resolve(data || null);
      else reject(failure(xhr.status, data, { get: (k) => xhr.getResponseHeader(k) }, {}));
    };
    xhr.onerror = () => from.here() && reject(new ApiError(0, { title: 'Network error', detail: 'The upload did not reach the server. Check your connection and try again.' }));
    xhr.onabort = () => from.here() && reject(new DOMException('The upload was canceled', 'AbortError'));
    signal?.addEventListener('abort', () => xhr.abort(), { once: true });
    xhr.send(form);
  });
}

/** Normalise a list response: bare array or `Page<T>` (`{items, next_cursor}`). */
export const itemsOf = (data) => (Array.isArray(data) ? data : (data?.items ?? []));

async function list(path, opts) {
  const out = [];
  let cursor = null;
  for (let page = 0; page < MAX_PAGES; page++) {
    const sep = path.includes('?') ? '&' : '?';
    const data = await request('GET', cursor ? `${path}${sep}cursor=${encodeURIComponent(cursor)}` : path, undefined, opts);
    out.push(...itemsOf(data));
    cursor = Array.isArray(data) ? null : data?.next_cursor;
    if (!cursor) break;
  }
  return out;
}

/**
 * Raw request for the API explorer: never throws on HTTP errors.
 * @param {string} method
 * @param {string} path
 * @param {{ raw?: string, headers?: Record<string,string>, signal?: AbortSignal }} [opts]
 */
async function send(method, path, { raw, headers, signal } = {}) {
  const from = sender();
  const started = performance.now();
  const res = await from.keep(doFetch(path, buildInit(method, undefined, raw || undefined, { headers, signal: from.signal(method, signal) })));
  const text = res.status === 204 ? '' : await from.keep(res.text());
  let data = text;
  try {
    data = text ? JSON.parse(text) : null;
  } catch {
    /* not JSON: keep text */
  }
  return {
    ok: res.ok,
    status: res.status,
    statusText: res.statusText,
    headers: Object.fromEntries(res.headers.entries()),
    data,
    text,
    ms: Math.round(performance.now() - started),
  };
}

export const api = {
  get: (path, opts) => request('GET', path, undefined, opts),
  post: (path, body, opts) => request('POST', path, body, opts),
  put: (path, body, opts) => request('PUT', path, body, opts),
  patch: (path, body, opts) => request('PATCH', path, body, opts),
  delete: (path, opts) => request('DELETE', path, undefined, opts),
  upload,
  list,
  send,
};
