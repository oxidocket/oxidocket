// SPDX-License-Identifier: MPL-2.0

import { beforeEach, describe, expect, it } from 'vitest';
import { toast, toasts, dismiss, saved } from './toasts.svelte.js';

beforeEach(() => {
  for (const t of [...toasts.items]) dismiss(t.id);
});

describe('toast de-duplication', () => {
  it('shows the same tone and message once and renews its timer', () => {
    const a = toast.error('Saved failed');
    const before = toasts.items[0].renew;
    const b = toast.error('Saved failed');
    expect(b).toBe(a);
    expect(toasts.items).toHaveLength(1);
    expect(toasts.items[0].renew).toBe(before + 1);
  });

  it('keeps toasts with a different tone or an action', () => {
    toast.info('Archived');
    toast.error('Archived');
    toast.info('Archived', { action: { label: 'Undo', run() {} } });
    toast.info('Archived', { action: { label: 'Undo', run() {} } });
    expect(toasts.items).toHaveLength(4);
  });

  it('keeps toasts with an action up long enough to reach the button', () => {
    toast.info('Saved');
    toast.error('Failed');
    toast.info('Moved', { action: { label: 'Undo', run() {} } });
    toast.info('Custom', { duration: 2000, action: { label: 'Undo', run() {} } });
    expect(toasts.items.map((t) => t.duration)).toEqual([4500, 8000, 10000, 2000]);
  });

  it('lets a claimed message absorb the same text in any tone', () => {
    const id = toast.info('Writes are paused. Try again in about 5 minutes.', { claim: true });
    expect(toast.error('Writes are paused. Try again in about 5 minutes.')).toBe(id);
    expect(toasts.items).toHaveLength(1);
    expect(toasts.items[0].tone).toBe('info');
  });
});

describe('saved: the one save confirmation', () => {
  it('says what was saved, as a success toast', () => {
    saved('Profile');
    expect(toasts.items.at(-1)).toMatchObject({ tone: 'success', message: 'Profile saved', action: undefined });
    saved('Password', { verb: 'changed', detail: 'Your other sessions were signed out.' });
    expect(toasts.items.at(-1).message).toBe('Password changed. Your other sessions were signed out.');
  });
  it('offers Undo in the toast, and only there', async () => {
    let undone = 0;
    saved('Mia', { verb: 'deactivated', undo: () => undone++ });
    const t = toasts.items.at(-1);
    expect(t).toMatchObject({ tone: 'success', message: 'Mia deactivated', action: { label: 'Undo' } });
    expect(t.duration).toBeGreaterThanOrEqual(10000);
    await t.action.run();
    expect(undone).toBe(1);
  });
  it('a failed undo says so', async () => {
    saved('Mia', { verb: 'deactivated', undo: () => Promise.reject(new Error('Mia is the last administrator.')) });
    await toasts.items.at(-1).action.run();
    expect(toasts.items.at(-1)).toMatchObject({ tone: 'error', message: "Couldn't undo: Mia is the last administrator." });
  });
});
