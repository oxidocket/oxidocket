import { afterEach, describe, expect, it, vi } from 'vitest';
import { errorText, failToast } from './issues.svelte.js';
import { toast } from './toasts.svelte.js';

describe('failToast', () => {
  afterEach(() => vi.restoreAllMocks());

  it('explains a failed write, naming the field', () => {
    const spy = vi.spyOn(toast, 'error').mockImplementation(() => 0);
    failToast("OXI-1 wasn't updated", { fieldErrors: { due_date: ['must be a date between 1970 and 9999'] } });
    expect(spy).toHaveBeenCalledWith("OXI-1 wasn't updated: Due date must be a date between 1970 and 9999");
  });

  it('stays silent when maintenance mode refused the write (it has its own notice)', () => {
    const spy = vi.spyOn(toast, 'error').mockImplementation(() => 0);
    failToast("OXI-1 wasn't updated", { maintenance: true, message: 'Writes are paused' });
    expect(spy).not.toHaveBeenCalled();
  });

  it('stays silent when the account changed underneath (the switched-account dialog explains)', () => {
    const spy = vi.spyOn(toast, 'error').mockImplementation(() => 0);
    failToast("OXI-1 wasn't updated", { identityChanged: true, message: 'signed in as someone else' });
    expect(spy).not.toHaveBeenCalled();
  });

  it('capitalises server fragments', () => {
    expect(errorText({ message: 'a project must keep at least one admin' })).toBe('A project must keep at least one admin');
  });
});
