// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { plainText } from './markdownText.js';

describe('plainText', () => {
  it('strips Markdown to readable text', () => {
    expect(plainText('Export the audit log, honouring\n`GET /admin/audit` filters. **Fast**, _quiet_ and [linked](https://x.test).')).toBe('Export the audit log, honouring GET /admin/audit filters. Fast, quiet and linked.');
    expect(plainText('__Bold__ start and **two words** end')).toBe('Bold start and two words end');
    expect(plainText(null)).toBe('');
  });

  it('keeps underscores that are part of names, in code and in words', () => {
    expect(plainText('Set `OXIDOCKET_ALLOW_SIGNUP` to allow it')).toBe('Set OXIDOCKET_ALLOW_SIGNUP to allow it');
    expect(plainText('Set OXIDOCKET_ALLOW_SIGNUP or OXIDOCKET_FORCE_LOCAL_LOGIN')).toBe('Set OXIDOCKET_ALLOW_SIGNUP or OXIDOCKET_FORCE_LOCAL_LOGIN');
    expect(plainText('see snake__case__name and a_b_c')).toBe('see snake__case__name and a_b_c');
    expect(plainText('`**not bold**` stays as written')).toBe('**not bold** stays as written');
  });

  it('leaves lone markers alone', () => {
    expect(plainText('a lone ** stays')).toBe('a lone ** stays');
    expect(plainText('2 * 3 * 4')).toBe('2 * 3 * 4');
  });
});
