// The single gateway from the UI to the server. The UI talks ONLY to the
// documented /api/v1 endpoints — anything the UI can do, an API client can do.

const BASE = '/api/v1';

/** Error carrying an RFC 9457 problem body from the API. */
export class ApiError extends Error {
  constructor(status, problem) {
    super(problem?.detail || problem?.title || `HTTP ${status}`);
    this.status = status;
    this.problem = problem;
    /** field -> messages, for validation_failed */
    this.fieldErrors = problem?.errors ?? {};
  }
}

async function request(method, path, body, { signal, headers } = {}) {
  const init = {
    method,
    signal,
    credentials: 'same-origin',
    // Required on unsafe methods for cookie sessions (CSRF protection).
    headers: { 'X-Requested-With': 'oxidocket', Accept: 'application/json', ...headers },
  };
  if (body instanceof FormData || body instanceof Blob) {
    init.body = body;
  } else if (body !== undefined) {
    init.headers['Content-Type'] = 'application/json';
    init.body = JSON.stringify(body);
  }
  const res = await fetch(BASE + path, init);
  if (res.status === 204) return null;
  const type = res.headers.get('content-type') ?? '';
  const data = type.includes('json') ? await res.json() : await res.text();
  if (!res.ok) throw new ApiError(res.status, typeof data === 'object' ? data : { detail: data });
  return data;
}

export const api = {
  get: (path, opts) => request('GET', path, undefined, opts),
  post: (path, body, opts) => request('POST', path, body, opts),
  put: (path, body, opts) => request('PUT', path, body, opts),
  patch: (path, body, opts) => request('PATCH', path, body, opts),
  delete: (path, opts) => request('DELETE', path, undefined, opts),
};
