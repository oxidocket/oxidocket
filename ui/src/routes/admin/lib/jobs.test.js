import { describe, expect, it } from 'vitest';
import { canCancel, canRetry, jobKind, jobState, JOB_FILTERS, progressPercent } from './jobs.js';
import { apiParams, parseFilters } from './filters.js';

describe('job actions', () => {
  it('offers retry only for failed or cancelled jobs and cancel only for queued ones', () => {
    expect(['queued', 'running', 'failed', 'succeeded', 'cancelled'].filter((s) => canRetry({ status: s }))).toEqual(['failed', 'cancelled']);
    expect(['queued', 'running', 'failed', 'succeeded', 'cancelled'].filter((s) => canCancel({ status: s }))).toEqual(['queued']);
  });
});

describe('jobKind', () => {
  it('names known kinds in words and keeps unknown ones', () => {
    expect(jobKind('portability.export')).toBe('Export');
    expect(jobKind('portability.import')).toBe('Import');
    expect(jobKind('portability.cleanup')).toBe('Clean up expired archives');
    expect(jobKind('ldap.sync')).toBe('ldap.sync');
  });
});

describe('jobState', () => {
  const now = Date.parse('2026-12-01T10:00:00Z');
  const later = '2026-12-02T10:00:00Z';
  it('calls a queued job waiting for its first run "Scheduled"', () => {
    expect(jobState({ status: 'queued', attempts: 0, run_at: later }, now)).toEqual({ label: 'Scheduled', tone: 'neutral', note: 'Next run in 24 h' });
  });
  it('tells a retry backoff apart', () => {
    expect(jobState({ status: 'queued', attempts: 1, run_at: '2026-12-01T10:05:00Z' }, now)).toEqual({ label: 'Retrying', tone: 'warn', note: 'Next attempt in 5 min' });
  });
  it('keeps other states', () => {
    expect(jobState({ status: 'queued', attempts: 0, run_at: '2026-12-01T09:00:00Z' }, now)).toEqual({ label: 'Queued', tone: 'neutral', note: '' });
    expect(jobState({ status: 'failed' }, now).label).toBe('Failed');
  });
});

describe('canCancel', () => {
  it('follows the server when it says (housekeeping jobs can’t be cancelled)', () => {
    expect(canCancel({ status: 'queued', cancellable: false })).toBe(false);
    expect(canCancel({ status: 'queued', cancellable: true })).toBe(true);
    expect(canCancel({ status: 'running', cancellable: undefined })).toBe(false);
  });
});

describe('progressPercent', () => {
  it('clamps and hides meaningless progress', () => {
    expect(progressPercent({ status: 'running', progress: 0.426 })).toBe(43);
    expect(progressPercent({ status: 'running', progress: 0 })).toBe(0);
    expect(progressPercent({ status: 'queued', progress: 0 })).toBeNull();
    expect(progressPercent({ status: 'succeeded', progress: 0.2 })).toBe(100);
    expect(progressPercent({ status: 'running', progress: 7 })).toBe(100);
  });
});

describe('job filters', () => {
  it('round-trips status and kind to API parameters', () => {
    const f = parseFilters({ status: 'failed', kind: 'export.project' }, JOB_FILTERS);
    expect(apiParams(f, JOB_FILTERS).toString()).toBe('status=failed&kind=export.project');
    expect(parseFilters({ status: 'exploded' }, JOB_FILTERS).status).toBe('');
  });
});
