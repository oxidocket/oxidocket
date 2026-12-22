// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { actionOptions, actorName, AUDIT_FILTERS, exportHref, targetLabel, targetTitle } from './audit.js';
import { dayEndExclusive, dayStart, parseFilters } from './filters.js';

describe('actionOptions', () => {
  it('offers each family as a prefix, then its actions', () => {
    const opts = actionOptions([
      { value: 'user.update', count: 3 },
      { value: 'auth.login', count: 10 },
      { value: 'auth.login_failed', count: 2 },
    ]);
    expect(opts.map((o) => o.value)).toEqual(['', 'auth.', 'auth.login', 'auth.login_failed', 'user.', 'user.update']);
    expect(opts[1].label).toBe('auth.* (12)');
  });
  it('keeps a value from the URL that the facets do not list', () => {
    expect(actionOptions([], 'project.').at(-1)).toEqual({ value: 'project.', label: 'project.' });
  });
});

describe('exportHref', () => {
  it('exports with the same filters as the list', () => {
    const f = parseFilters({ actor: 'ada', action: 'user.', from: '2026-11-01', to: '2026-11-30' }, AUDIT_FILTERS);
    const url = new URL(exportHref(f, 'csv'), 'http://x');
    expect(url.pathname).toBe('/api/v1/admin/audit/export');
    expect(Object.fromEntries(url.searchParams)).toEqual({
      actor: 'ada',
      action: 'user.',
      from: dayStart('2026-11-01'),
      to: dayEndExclusive('2026-11-30'),
      format: 'csv',
    });
  });
});

describe('targetLabel', () => {
  it('names the target, with its kind', () => {
    expect(targetLabel({ target_type: 'board', target_id: 'b1', target_name: 'Roadmap' })).toBe('Board: Roadmap');
    expect(targetLabel({ target_type: 'user', target_id: 'u', target_name: 'jane.doe' })).toBe('jane.doe');
    expect(targetLabel({ target_type: 'project', target_id: 'p', target_name: 'Website Relaunch (WR)' })).toBe('Website Relaunch (WR)');
    expect(targetLabel({ target_type: 'instance', target_id: 'settings' })).toBe('Instance settings');
    expect(targetLabel({ target_type: 'saved_filter', target_id: 'x', target_name: 'Mine' })).toBe('Filter: Mine');
  });
  it('keeps the name at the time and says what it is called now', () => {
    expect(targetLabel({ target_type: 'workflow', target_id: 's', target_name: 'QA', target_current_name: 'Testing' })).toBe('Status: QA (now “Testing”)');
    expect(targetLabel({ target_type: 'sprint', target_id: 's', target_name: 'Q1', target_current_name: 'Q1 “Launch”' })).toBe('Sprint: Q1 (now “Q1 ‘Launch’”)');
  });
  it('names a project’s workflow edits after the project', () => {
    expect(targetLabel({ action: 'workflow.updated', target_type: 'workflow', target_id: '01a23281-0000-7000-8000-00000000aaa1', project_key: 'WR' })).toBe('Workflow of WR');
  });
});

describe('targetTitle', () => {
  it('says what the chip filters by in words, with the id when it is one', () => {
    expect(targetTitle({ target_type: 'workflow', target_id: '01a23281-0000-7000-8000-00000000aaa1' })).toBe('Show everything about this status (id 01a23281-0000-7000-8000-00000000aaa1)');
    expect(targetTitle({ target_type: 'api_token', target_id: '01a23281-0000-7000-8000-00000000aaa1' })).toBe('Show everything about this API token (id 01a23281-0000-7000-8000-00000000aaa1)');
    expect(targetTitle({ target_type: 'audit_log', target_id: 'export' })).toBe('Show everything about the audit log');
    expect(targetTitle({ target_type: 'user', target_id: 'unknown' })).toBe('Show everything about this account');
  });
  it('tells deleted targets apart by the end of their id (UUIDv7 starts with the time)', () => {
    const a = { target_type: 'board', target_id: '01a23281-0000-7000-8000-00000000aaa1', target_name: null };
    const b = { ...a, target_id: '01a23281-0000-7000-8000-00000000bbb2' };
    expect(targetLabel(a)).toBe('Deleted board 0000aaa1');
    expect(targetLabel(b)).not.toBe(targetLabel(a));
    expect(targetLabel({ target_type: 'api_token', target_id: '01a23281-0000-7000-8000-00000000aaa1' })).toBe('Deleted API token 0000aaa1');
  });
  it('does not call unnamed or unknown targets deleted', () => {
    expect(targetLabel({ target_type: 'export', target_id: '01a2329c-0000-7000-8000-0000000000c3' })).toBe('Export 000000c3');
    expect(targetLabel({ target_type: 'session', target_id: '5395e370-0000-7000-8000-0000000000d4' })).toBe('Session 000000d4');
    // A failed sign-in for a username nobody has.
    expect(targetLabel({ target_type: 'user', target_id: 'unknown', target_name: null })).toBe('Unknown account');
  });
});

describe('actorName', () => {
  it('names users, deleted users and anonymous events', () => {
    expect(actorName({ actor: { username: 'ada', display_name: 'Ada' } })).toBe('Ada');
    expect(actorName({ actor: null, actor_id: 'x' })).toBe('A deleted user');
    expect(actorName({ actor: null, actor_id: null })).toBe('Someone signed out');
    expect(actorName({ actor: null, actor_id: null, data: { via: 'master_key' } })).toBe('The master admin API key');
  });
});
