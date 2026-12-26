// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { affected, changedText, expireConfirm, overText } from './tokenPolicy.js';

describe('tokens over the maximum, in words', () => {
  it('counts tokens and people', () => {
    expect(affected({ tokens: 1, owners: 1 })).toBe('1 API token of 1 person');
    expect(affected({ tokens: 1200, owners: 2 })).toBe('1,200 API tokens of 2 people');
    expect(overText({ tokens: 1, owners: 1 }, 30)).toBe('1 API token of 1 person is over the maximum of 30 days.');
    expect(overText({ tokens: 3, owners: 2 }, 90)).toBe('3 API tokens of 2 people are over the maximum of 90 days.');
    expect(overText({ tokens: 0, owners: 0 }, 365)).toBe('No API token is over the maximum of 1 year right now.');
  });
  it('names them before they expire', () => {
    const c = expireConfirm({ tokens: 3, owners: 2 }, 90);
    expect(c.title).toBe('Expire 3 API tokens now?');
    expect(c.body).toContain('3 API tokens of 2 people are over the maximum of 90 days.');
    expect(c.danger).toBe(true);
    expect(expireConfirm({ tokens: 0, owners: 0 }, 365).body).toMatch(/^No API token is over the maximum of 1 year right now/);
  });
  it('says what the server did, only if it says so', () => {
    expect(changedText({ action: 'expire_now' }, 2)).toBe('2 API tokens expired.');
    expect(changedText({ action: 'grace', days: 30 }, 1)).toBe('1 API token got an earlier expiry.');
    expect(changedText({ action: 'grace', days: 30 }, 0)).toBe('No API token needed an earlier expiry.');
    expect(changedText({ action: 'expire_now' }, 0)).toBe('No API token was over the maximum.');
    expect(changedText({ action: 'keep' }, 0)).toBe('Existing API tokens keep their expiry.');
    expect(changedText({ action: 'expire_now' }, undefined)).toBe('');
    expect(changedText(undefined, undefined)).toBe('');
  });
});
