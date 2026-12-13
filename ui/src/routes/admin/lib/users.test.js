// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { explainUserError, lockoutText, ROLE_LABELS, sentence } from './users.js';

describe('lockoutText', () => {
  const at = () => '3:45 PM';
  it('says who is blocked and until when', () => {
    expect(lockoutText({ everywhere: false, failed_attempts: 10, until: 'x' }, at)).toBe(
      '10 failed sign-ins. Blocked from the address they came from until 3:45 PM; they can still sign in from elsewhere.',
    );
    expect(lockoutText({ everywhere: true, failed_attempts: 100, until: 'x' }, at)).toBe(
      '100 failed sign-ins from many addresses. Nobody can sign in to this account until 3:45 PM.',
    );
    expect(lockoutText({ everywhere: false, failed_attempts: 1, until: 'x' }, at)).toMatch(/^1 failed sign-in\./);
  });
  it('names project roles', () => {
    expect(ROLE_LABELS.admin).toBe('Project admin');
  });
});

describe('explainUserError', () => {
  it('turns the server guard into a sentence', () => {
    const err = { status: 409, problem: { detail: 'this is the last active administrator; promote another user first' } };
    expect(explainUserError(err, 'change this account')).toBe('This is the last active administrator; promote another user first.');
  });
  it('covers missing accounts and other failures', () => {
    expect(explainUserError({ status: 404 }, 'x')).toBe('This account no longer exists.');
    expect(explainUserError({ status: 500, message: 'boom' }, 'x')).toBe('Boom.');
    expect(sentence('Done!')).toBe('Done!');
  });
});
