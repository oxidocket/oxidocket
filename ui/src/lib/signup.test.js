// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { domainsPhrase, emailAllowed } from './signup.js';

describe('emailAllowed', () => {
  it('matches exact domains and wildcard subdomains like the server', () => {
    const list = ['acme.com', '*.example.org'];
    expect(emailAllowed('Ann@ACME.com', list)).toBe(true);
    expect(emailAllowed('ann@eu.example.org', list)).toBe(true);
    expect(emailAllowed('ann@example.org', list)).toBe(false); // *.x does not include x
    expect(emailAllowed('ann@notacme.com', list)).toBe(false);
    expect(emailAllowed('ann@acme.com.evil.test', list)).toBe(false);
    expect(emailAllowed('', list)).toBe(false);
    expect(emailAllowed('no-at-sign', list)).toBe(false);
  });
  it('allows anything when there is no list', () => {
    expect(emailAllowed('a@b.co', [])).toBe(true);
  });
});

describe('domainsPhrase', () => {
  it('reads naturally', () => {
    expect(domainsPhrase(['acme.com'])).toBe('acme.com');
    expect(domainsPhrase(['acme.com', '*.example.org'])).toBe('acme.com or any subdomain of example.org');
    expect(domainsPhrase(['a.com', 'b.com', 'c.com'])).toBe('a.com, b.com or c.com');
  });
});
