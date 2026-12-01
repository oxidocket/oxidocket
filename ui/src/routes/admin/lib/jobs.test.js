import { describe, expect, it } from 'vitest';
import { canCancel, canRetry, JOB_FILTERS, progressPercent } from './jobs.js';
import { apiParams, parseFilters } from './filters.js';

describe('job actions', () => {
  it('offers retry only for failed or cancelled jobs and cancel only for queued ones', () => {
    expect(['queued', 'running', 'failed', 'succeeded', 'cancelled'].filter((s) => canRetry({ status: s }))).toEqual(['failed', 'cancelled']);
    expect(['queued', 'running', 'failed', 'succeeded', 'cancelled'].filter((s) => canCancel({ status: s }))).toEqual(['queued']);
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
