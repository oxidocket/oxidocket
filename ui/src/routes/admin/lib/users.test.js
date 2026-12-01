import { describe, expect, it } from 'vitest';
import { explainUserError, sentence } from './users.js';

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
