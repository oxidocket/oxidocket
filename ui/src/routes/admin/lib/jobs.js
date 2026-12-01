// Background job vocabulary for the jobs console.

export const JOB_STATUSES = ['queued', 'running', 'failed', 'succeeded', 'cancelled'];

export const STATUS_META = {
  queued: { label: 'Queued', tone: 'neutral' },
  running: { label: 'Running', tone: 'info' },
  succeeded: { label: 'Succeeded', tone: 'accent' },
  failed: { label: 'Failed', tone: 'danger' },
  cancelled: { label: 'Cancelled', tone: 'warn' },
};

/** What an administrator may do to a job in this state (mirrors the API's 409 rules). */
export const canRetry = (job) => job?.status === 'failed' || job?.status === 'cancelled';
/** The server says (`cancellable`: queued and not housekeeping); older servers: queued. */
export const canCancel = (job) => (typeof job?.cancellable === 'boolean' ? job.cancellable : job?.status === 'queued');

const KINDS = {
  'portability.export': 'Export',
  'portability.import': 'Import',
  'portability.cleanup': 'Clean up expired archives',
  'export.project': 'Project export',
};
/** A job kind in words (unknown kinds as they are). */
export const jobKind = (kind) => KINDS[kind] ?? kind;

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
 * How a job's state reads: a queued job not due yet is "Scheduled" (first
 * run) or "Retrying" (backing off after a failed attempt), with when.
 * @returns {{ label: string, tone: string, note: string }}
 */
export function jobState(job, now = Date.now()) {
  const due = Date.parse(job?.run_at ?? '');
  if (job?.status === 'queued' && due > now) {
    return job.attempts > 0
      ? { label: 'Retrying', tone: 'warn', note: `Next attempt ${soon(due - now)}` }
      : { label: 'Scheduled', tone: 'neutral', note: `Next run ${soon(due - now)}` };
  }
  const meta = STATUS_META[job?.status] ?? { label: job?.status ?? '', tone: 'neutral' };
  return { label: meta.label, tone: meta.tone, note: '' };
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
