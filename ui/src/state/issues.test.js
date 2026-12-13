// SPDX-License-Identifier: MPL-2.0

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

  it('offers Retry when trying again may work, and runs it', () => {
    const spy = vi.spyOn(toast, 'error').mockImplementation(() => 0);
    const retry = vi.fn();
    failToast("OXI-1 wasn't updated", { status: 0, message: 'Could not reach the server.' }, retry);
    const [, opts] = spy.mock.calls[0];
    expect(opts.action.label).toBe('Retry');
    opts.action.run();
    expect(retry).toHaveBeenCalled();
    // A refusal would fail the same way again: no Retry.
    failToast("OXI-1 wasn't updated", { status: 422, fieldErrors: { summary: ['is too long'] } }, retry);
    expect(spy.mock.calls[1]).toHaveLength(1);
  });

  it('capitalises server fragments', () => {
    expect(errorText({ message: 'a project must keep at least one admin' })).toBe('A project must keep at least one admin');
  });
});
