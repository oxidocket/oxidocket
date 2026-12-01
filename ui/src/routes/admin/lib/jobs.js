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
export const canCancel = (job) => job?.status === 'queued';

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
