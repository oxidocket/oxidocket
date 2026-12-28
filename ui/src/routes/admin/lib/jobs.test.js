// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { canCancel, canRetry, jobKind, jobState, jobOrigin, JOB_FILTERS, JOB_STATUSES, payloadNote, progressPercent, STATUS_META } from './jobs.js';
import { apiParams, parseFilters } from './filters.js';

describe('job actions', () => {
  it('offers retry only for failed or cancelled jobs and cancel only for queued ones', () => {
    expect(['queued', 'running', 'failed', 'succeeded', 'cancelled'].filter((s) => canRetry({ status: s }))).toEqual(['failed', 'cancelled']);
    expect(['queued', 'running', 'failed', 'succeeded', 'cancelled'].filter((s) => canCancel({ status: s }))).toEqual(['queued']);
  });
});

describe('jobKind', () => {
  it('uses the server’s words for the job, then for its kind, else the kind itself', () => {
    expect(jobKind({ kind: 'portability.export', kind_label: 'Export', label: 'Project export (WR)' })).toBe('Project export (WR)');
    expect(jobKind({ kind: 'portability.cleanup', kind_label: 'Clean up expired archives' })).toBe('Clean up expired archives');
    expect(jobKind({ kind: 'ldap.sync' })).toBe('ldap.sync');
  });
});

describe('job state vocabulary', () => {
  it('has one word per status, the same in filters, stats, rows and the drawer', () => {
    expect(JOB_STATUSES.map((s) => STATUS_META[s].label)).toEqual(['Waiting', 'Running', 'Failed', 'Done', 'Canceled']);
  });
});

describe('jobState', () => {
  const now = Date.parse('2026-12-01T10:00:00Z');
  it('keeps the status word and says why a job is waiting', () => {
    expect(jobState({ status: 'queued', attempts: 0, run_at: '2026-12-02T10:00:00Z' }, now)).toEqual({ label: 'Waiting', tone: 'neutral', note: 'Next run in 24 h' });
    expect(jobState({ status: 'queued', attempts: 1, max_attempts: 3, run_at: '2026-12-01T10:05:00Z' }, now)).toEqual({ label: 'Waiting', tone: 'warn', note: 'Attempt 2 of 3 in 5 min' });
    expect(jobState({ status: 'queued', attempts: 0, run_at: '2026-12-01T09:00:00Z' }, now)).toEqual({ label: 'Waiting', tone: 'neutral', note: 'For a free worker' });
    expect(jobState({ status: 'succeeded' }, now)).toEqual({ label: 'Done', tone: 'accent', note: '' });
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

describe('jobs that keep to themselves what they are about', () => {
  const job = (more) => ({ kind: 'export.project', payload: {}, attempts: 1, max_attempts: 5, status: 'succeeded', ...more });
  it('say so instead of showing an empty payload', () => {
    expect(payloadNote(job({ kind: 'notifications.fanout' }))).toContain('who mentions whom');
    expect(payloadNote(job())).toBe('This job needs none.');
    expect(payloadNote(job({ payload: null }))).toBe('This job needs none.');
    expect(payloadNote(job({ payload: { project: 'x' } }))).toBeNull();
  });
  it('do not pass for jobs of the system', () => {
    expect(jobOrigin(job({ kind: 'notifications.fanout' }))).toBe('');
    expect(jobOrigin(job({ kind: 'notifications.fanout', status: 'failed', attempts: 5 }))).toBe('Attempt 5 of 5');
    expect(jobOrigin(job())).toBe('System');
    expect(jobOrigin(job({ creator: { username: 'ada' }, attempts: 2 }))).toBe('by ada, attempt 2 of 5');
  });
});

describe('job filters', () => {
  it('round-trips status and kind to API parameters', () => {
    const f = parseFilters({ status: 'failed', kind: 'export.project' }, JOB_FILTERS);
    expect(apiParams(f, JOB_FILTERS).toString()).toBe('status=failed&kind=export.project');
    expect(parseFilters({ status: 'exploded' }, JOB_FILTERS).status).toBe('');
  });
});
