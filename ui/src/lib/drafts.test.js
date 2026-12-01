import { beforeEach, describe, expect, it } from 'vitest';
import { clearAllDrafts, clearDraft, loadDraft, saveDraft, setDraftOwner } from './drafts.js';

function memoryStorage() {
  const m = new Map();
  return {
    getItem: (k) => (m.has(k) ? m.get(k) : null),
    setItem: (k, v) => m.set(k, String(v)),
    removeItem: (k) => m.delete(k),
    key: (i) => [...m.keys()][i] ?? null,
    get length() {
      return m.size;
    },
  };
}

describe('drafts', () => {
  beforeEach(() => {
    globalThis.sessionStorage = memoryStorage();
    setDraftOwner('ada');
  });

  it('keeps unsaved text per user, issue and field', () => {
    saveDraft('OXI-1', 'description', 'half a thought');
    saveDraft('OXI-1', 'comment', 'reply');
    expect(loadDraft('oxi-1', 'description')).toBe('half a thought');
    expect(loadDraft('OXI-1', 'comment')).toBe('reply');
    expect(loadDraft('OXI-2', 'comment')).toBeNull();
  });

  it('never shows one account the drafts of another', () => {
    saveDraft('OXI-1', 'comment', 'ada’s private reply');
    // Grace signs in in the same tab: Ada's drafts are gone, not just hidden.
    setDraftOwner('grace');
    expect(loadDraft('OXI-1', 'comment')).toBeNull();
    setDraftOwner('ada');
    expect(loadDraft('OXI-1', 'comment')).toBeNull();
  });

  it('keeps drafts when the same person signs in again (re-authentication)', () => {
    saveDraft('OXI-1', 'comment', 'still mine');
    setDraftOwner('ada');
    expect(loadDraft('OXI-1', 'comment')).toBe('still mine');
  });

  it('clears every draft on sign-out, and nothing without an owner', () => {
    saveDraft('OXI-1', 'comment', 'x');
    saveDraft('OXI-2', 'description', 'y');
    sessionStorage.setItem('unrelated', 'keep');
    setDraftOwner(null); // sign-out
    expect(loadDraft('OXI-1', 'comment')).toBeNull();
    expect(loadDraft('OXI-2', 'description')).toBeNull();
    expect(sessionStorage.getItem('unrelated')).toBe('keep');
    saveDraft('OXI-1', 'comment', 'after sign-out');
    expect(loadDraft('OXI-1', 'comment')).toBeNull();
  });

  it('clearAllDrafts empties every draft but keeps the owner', () => {
    saveDraft('OXI-1', 'comment', 'x');
    clearAllDrafts();
    expect(loadDraft('OXI-1', 'comment')).toBeNull();
    saveDraft('OXI-1', 'comment', 'y');
    expect(loadDraft('OXI-1', 'comment')).toBe('y');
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
    expect(() => setDraftOwner('ada')).not.toThrow();
    expect(() => saveDraft('OXI-1', 'comment', 'x')).not.toThrow();
    expect(loadDraft('OXI-1', 'comment')).toBeNull();
    expect(() => clearAllDrafts()).not.toThrow();
  });
});
