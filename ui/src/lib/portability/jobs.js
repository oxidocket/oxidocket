// SPDX-License-Identifier: MPL-2.0

// Following an export or import job (`GET /jobs/{id}`) until it finishes,
// and saying where it is in words. The jobs API has no live events, so the
// job is polled: briskly while it runs, more slowly while it waits.

import { progressPercent } from '../../routes/admin/lib/jobs.js';

const DONE = new Set(['succeeded', 'failed', 'cancelled']);

// "portability.export 0192… (40% done)" → "an export (40% done)" (what
// administrators see). Others see a count ("2 other export/import job(s)"),
// shown as it is.
function waitingText(raw) {
  if (!/^portability\./.test(raw)) return `Waiting for ${raw}`;
  const parts = raw.split(/,\s*(?=portability\.)/).map((p) => p.replace(/^portability\.(export|import)\S*\s+\S+/, (_, k) => (k === 'export' ? 'an export' : 'an import')));
  const first = parts[0].match(/^(an \w+)\s*(\(.*\))?$/);
  return first && parts.length === 1 ? `Waiting for ${first[1]} to finish${first[2] ? ` ${first[2]}` : ''}` : `Waiting for other exports or imports to finish (${parts.join(', ')})`;
}

/** @returns {{ state: string, percent: number|null, text: string, done: boolean }} */
export function jobView(job) {
  const state = job?.status ?? 'queued';
  const done = DONE.has(state);
  const percent = state === 'running' ? (progressPercent(job) ?? 0) : progressPercent(job);
  let text;
  if (state === 'queued') text = job?.waiting_for ? waitingText(job.waiting_for) : 'Queued: starting in a moment…';
  else if (state === 'running') text = percent ? `Working… ${percent}%` : 'Working…';
  else if (state === 'succeeded') text = 'Done';
  else if (state === 'failed') text = job?.last_error || 'It failed.';
  else text = 'Cancelled';
  return { state, percent, text, done };
}

/**
 * Poll a job until it is done. `promise` resolves with the finished job
 * (rejects if the job is gone or not visible); `stop()` stops polling.
 * @param {{ api: any, id: string, onUpdate: (job: any) => void, interval?: number }} opts
 */
export function watchJob({ api, id, onUpdate, interval = 700 }) {
  const ctrl = new AbortController();
  let timer = null;
  let stopped = false;
  let resolve, reject;
  const promise = new Promise((a, b) => ((resolve = a), (reject = b)));
  const later = (ms) => {
    if (!stopped) timer = setTimeout(tick, ms);
  };
  async function tick() {
    try {
      const job = await api.get(`/jobs/${encodeURIComponent(id)}`, { signal: ctrl.signal });
      if (stopped) return;
      onUpdate(job);
      if (DONE.has(job.status)) return resolve(job);
      later(job.status === 'queued' ? interval * 3 : interval);
    } catch (e) {
      if (stopped || e?.name === 'AbortError') return;
      // Gone or not ours: stop. Anything else (network): try again shortly.
      if (e?.status === 404 || e?.status === 403) return reject(e);
      later(interval * 3);
    }
  }
  tick();
  return {
    promise,
    stop() {
      stopped = true;
      clearTimeout(timer);
      ctrl.abort();
    },
  };
}

// The latest export per user and panel (`instance`, `project-<id>`), kept in
// local storage so it is offered again on the next visit, in any tab, until
// its archive expires. A convenience: blocked storage just means no reminder.
const exportKey = (userId, key) => `oxidocket.export.${userId}.${key}`;

/** `localStorage`, or null where reading it throws (site data blocked). */
export function localStore() {
  try {
    return localStorage;
  } catch {
    return null;
  }
}

/** Forget every export remembered for a user (on sign-out: shared computers). */
export function forgetExports(storage, userId) {
  try {
    const prefix = exportKey(userId, '');
    const keys = [];
    for (let i = 0; i < storage.length; i++) if (storage.key(i)?.startsWith(prefix)) keys.push(storage.key(i));
    for (const k of keys) storage.removeItem(k);
  } catch {
    /* nothing to forget */
  }
}

/** Remember (or with `null`, forget) the export a panel started. */
export function rememberExport(storage, userId, key, value) {
  try {
    if (value) storage.setItem(exportKey(userId, key), JSON.stringify(value));
    else storage.removeItem(exportKey(userId, key));
  } catch {
    /* not remembered */
  }
}

/** The remembered export, unless its archive has expired. */
export function recallExport(storage, userId, key, now = Date.now()) {
  try {
    const saved = JSON.parse(storage.getItem(exportKey(userId, key)) ?? 'null');
    if (!saved?.job_id) return null;
    if (saved.expires_at && Date.parse(saved.expires_at) <= now) {
      storage.removeItem(exportKey(userId, key));
      return null;
    }
    return saved;
  } catch {
    return null;
  }
}
