// The single gateway from the UI to the server. The UI talks ONLY to the
// documented /api/v1 endpoints: anything the UI can do, an API client can do.

export const BASE = '/api/v1';
const MAX_PAGES = 50;

/** Error carrying an RFC 9457 problem body from the API. */
export class ApiError extends Error {
  constructor(status, problem) {
    super(problem?.detail || problem?.title || `HTTP ${status}`);
    this.name = 'ApiError';
    this.status = status;
    this.problem = problem;
    /** field -> messages, for validation_failed */
    this.fieldErrors = problem?.errors ?? {};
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

async function doFetch(path, init) {
  try {
    return await fetch(BASE + path, init);
  } catch (e) {
    if (e?.name === 'AbortError') throw e;
    throw new ApiError(0, { title: 'Network error', detail: 'Could not reach the server. Check your connection and try again.' });
  }
}

/**
 * @param {string} method
 * @param {string} path  path under /api/v1, with query string
 * @param {any} [body]
 * @param {{ signal?: AbortSignal, headers?: Record<string,string>, auth?: boolean }} [opts]
 *   `auth: false` marks calls where a 401 is an expected answer (login).
 */
async function request(method, path, body, opts = {}) {
  const refusal = method !== 'GET' && opts.auth !== false ? await beforeWrite?.() : null;
  if (refusal) throw Object.assign(new ApiError(0, { title: 'Not sent', detail: refusal }), { blocked: true });
  const res = await doFetch(path, buildInit(method, body, undefined, opts));
  const data = await readBody(res);
  if (!res.ok) {
    if (res.status === 401 && opts.auth !== false) unauthorized?.();
    throw new ApiError(res.status, typeof data === 'object' && data ? data : { detail: data });
  }
  return data;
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
  const started = performance.now();
  const res = await doFetch(path, buildInit(method, undefined, raw || undefined, { headers, signal }));
  const text = res.status === 204 ? '' : await res.text();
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
  list,
  send,
};
