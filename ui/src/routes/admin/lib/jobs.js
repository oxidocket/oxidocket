// SPDX-License-Identifier: MPL-2.0

// Background job vocabulary for the jobs console.

export const JOB_STATUSES = ['queued', 'running', 'failed', 'succeeded', 'cancelled'];

export const STATUS_META = {
  queued: { label: 'Waiting', tone: 'neutral' },
  running: { label: 'Running', tone: 'info' },
  succeeded: { label: 'Done', tone: 'accent' },
  failed: { label: 'Failed', tone: 'danger' },
  cancelled: { label: 'Canceled', tone: 'warn' },
};

/** What an administrator may do to a job in this state (mirrors the API's 409 rules). */
export const canRetry = (job) => job?.status === 'failed' || job?.status === 'cancelled';
/** The server says (`cancellable`: queued and not housekeeping); older servers: queued. */
export const canCancel = (job) => (typeof job?.cancellable === 'boolean' ? job.cancellable : job?.status === 'queued');

/** A job (or kind stats row) in words: the server's `kind_label`, else the kind. */
export const jobKind = (j) => j?.label || j?.kind_label || j?.kind || '';

/** Their payload, result and creator are kept from administrators, who may not see every page. */
const isPrivate = (job) => job.kind === 'notifications.fanout';

/** What to say instead of a payload, or null to show it. */
export function payloadNote(job) {
  if (Object.keys(job.payload ?? {}).length) return null;
  return isPrivate(job) ? 'Not shown, as it says who mentions whom and where, also in pages that administrators cannot open.' : 'This job needs none.';
}

/** Who started a job, and how often it was tried if that matters: "by Ada, attempt 2 of 5". */
export function jobOrigin(job) {
  const by = job.creator ? `by ${job.creator.display_name || job.creator.username}` : isPrivate(job) ? '' : 'System';
  if (!(job.attempts > 1 || job.status === 'failed')) return by;
  const tries = `ttempt ${job.attempts} of ${job.max_attempts}`;
  return by ? `${by}, a${tries}` : `A${tries}`;
}

/** "in 24 h", "in 5 min", "in 30 s". */
function soon(ms) {
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 60) return `in ${s} s`;
  const m = Math.round(s / 60);
  if (m < 60) return `in ${m} min`;
  const h = Math.round(m / 60);
  return h < 48 ? `in ${h} h` : `in ${Math.round(h / 24)} days`;
}

/**
 * How a job's state reads: always its status word (the filters' and
 * stats' word too), with why a waiting job waits and until when.
 * @returns {{ label: string, tone: string, note: string }}
 */
export function jobState(job, now = Date.now()) {
  const meta = STATUS_META[job?.status] ?? { label: job?.status ?? '', tone: 'neutral' };
  if (job?.status !== 'queued') return { label: meta.label, tone: meta.tone, note: '' };
  const due = Date.parse(job.run_at ?? '');
  if (!(due > now)) return { label: meta.label, tone: meta.tone, note: 'For a free worker' };
  return job.attempts > 0
    ? { label: meta.label, tone: 'warn', note: `Attempt ${job.attempts + 1} of ${job.max_attempts} ${soon(due - now)}` }
    : { label: meta.label, tone: meta.tone, note: `Next run ${soon(due - now)}` };
}

/** Progress as a whole percentage, or null when it says nothing (queued, or 0 while not running). */
export function progressPercent(job) {
  const p = Number(job?.progress);
  if (!Number.isFinite(p)) return null;
  if (job.status === 'succeeded') return 100;
  if (job.status !== 'running' && p <= 0) return null;
  return Math.max(0, Math.min(100, Math.round(p * 100)));
}

export const JOB_FILTERS = {
  status: { type: 'enum', values: ['', ...JOB_STATUSES], default: '' },
  kind: { type: 'text' },
};
