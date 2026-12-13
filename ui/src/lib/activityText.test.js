// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { describeChange, fieldsPhrase } from './activityText.js';

const ada = { display_name: 'Ada Lovelace', username: 'ada' };
const bob = { display_name: '', username: 'bob' };

describe('describeChange', () => {
  it('names status and type moves with before and after', () => {
    expect(describeChange({ field: 'status', old: { name: 'To Do' }, new: { name: 'Done' } })).toEqual({ text: 'changed the status', from: 'To Do', to: 'Done' });
    expect(describeChange({ field: 'priority', old: 'low', new: 'highest' })).toMatchObject({ from: 'Low', to: 'Highest' });
  });

  it('phrases assignment', () => {
    expect(describeChange({ field: 'assignee', old: null, new: ada }).text).toBe('assigned Ada Lovelace');
    expect(describeChange({ field: 'assignee', old: ada, new: bob }).text).toBe('reassigned from Ada Lovelace to bob');
    expect(describeChange({ field: 'assignee', old: bob, new: null }).text).toBe('unassigned bob');
  });

  it('lists added and removed labels', () => {
    expect(describeChange({ field: 'labels', old: ['ui'], new: ['api', 'db'] }).text).toBe('added labels api, db and removed label ui');
  });

  it('covers descriptions, parents, estimates and links', () => {
    expect(describeChange({ field: 'description', old: '', new: 'x' }).text).toBe('added a description');
    expect(describeChange({ field: 'description', old: 'x', new: 'y' }).text).toBe('edited the description');
    expect(describeChange({ field: 'parent', old: null, new: { key: 'OXI-1' } }).text).toBe('moved it under OXI-1');
    expect(describeChange({ field: 'parent', old: { key: 'OXI-1' }, new: null }).text).toBe('detached it from OXI-1');
    expect(describeChange({ field: 'estimate', old: null, new: 1 }).text).toBe('estimated 1 point');
    expect(describeChange({ field: 'estimate', old: 3, new: null }).text).toBe('cleared the estimate');
    expect(describeChange({ field: 'links', old: null, new: { kind: 'is_blocked_by', issue: 'OXI-9' } }).text).toBe('linked: is blocked by OXI-9');
    expect(describeChange({ field: 'due_date', old: '2026-01-01', new: null }).text).toBe('cleared the due date');
  });
});

describe('fieldsPhrase', () => {
  it('joins field names for announcements', () => {
    expect(fieldsPhrase(['status'])).toBe('status');
    expect(fieldsPhrase(['status', 'due_date', 'priority'])).toBe('status, due date and priority');
    expect(fieldsPhrase(['rank'])).toBe('its position');
    expect(fieldsPhrase([])).toBe('it');
  });
});
