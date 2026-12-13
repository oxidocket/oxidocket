// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { reasonPhrase } from './http.js';

describe('reasonPhrase', () => {
  it('names common statuses, accepting numbers or OpenAPI string keys', () => {
    expect(reasonPhrase(201)).toBe('Created');
    expect(reasonPhrase('422')).toBe('Unprocessable Content');
    expect(reasonPhrase(299)).toBe('');
  });
});
