import { beforeEach, describe, expect, it } from 'vitest';
import { clearDraft, loadDraft, saveDraft } from './drafts.js';

function memoryStorage() {
  const m = new Map();
  return { getItem: (k) => (m.has(k) ? m.get(k) : null), setItem: (k, v) => m.set(k, String(v)), removeItem: (k) => m.delete(k) };
}

describe('drafts', () => {
  beforeEach(() => {
    globalThis.sessionStorage = memoryStorage();
  });

  it('keeps unsaved text per issue and field', () => {
    saveDraft('OXI-1', 'description', 'half a thought');
    saveDraft('OXI-1', 'comment', 'reply');
    expect(loadDraft('oxi-1', 'description')).toBe('half a thought');
    expect(loadDraft('OXI-1', 'comment')).toBe('reply');
    expect(loadDraft('OXI-2', 'comment')).toBeNull();
  });

  it('forgets a draft once saved, and treats empty text as no draft', () => {
    saveDraft('OXI-1', 'comment', 'x');
    clearDraft('OXI-1', 'comment');
    expect(loadDraft('OXI-1', 'comment')).toBeNull();
    saveDraft('OXI-1', 'comment', '   ');
    expect(loadDraft('OXI-1', 'comment')).toBeNull();
  });

  it('works without storage (private mode)', () => {
    globalThis.sessionStorage = {
      getItem() {
        throw new Error('denied');
      },
      setItem() {
        throw new Error('denied');
      },
      removeItem() {
        throw new Error('denied');
      },
    };
    expect(() => saveDraft('OXI-1', 'comment', 'x')).not.toThrow();
    expect(loadDraft('OXI-1', 'comment')).toBeNull();
    expect(() => clearDraft('OXI-1', 'comment')).not.toThrow();
  });
});
