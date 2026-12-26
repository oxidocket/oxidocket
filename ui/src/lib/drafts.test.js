// SPDX-License-Identifier: MPL-2.0

import { beforeEach, describe, expect, it } from 'vitest';
import { clearAllDrafts, clearBasedDraft, clearDraft, clearSent, draftFields, hasDrafts, keepForPerson, keptForPerson, loadBasedDraft, loadDraft, loadSent, noteSent, restAfter, saveBasedDraft, saveDraft, setDraftOwner } from './drafts.js';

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

  it('knows what is left to send after a text that was sent', () => {
    expect(restAfter('One.', 'One.')).toBe('');
    expect(restAfter('One.\n', 'One. Two')).toBe('Two');
    expect(restAfter('One.', 'One.\n\nTwo\n\nThree')).toBe('Two\n\nThree');
    // Not a word cut in two, and nothing that changed before the end.
    expect(restAfter('some', 'something')).toBe('something');
    expect(restAfter('One.', 'Not one. Two')).toBe('Not one. Two');
  });
  it('names the fields of an issue that have a draft', () => {
    saveBasedDraft('OXI-1', 'description', 'a', { updatedAt: 'x', text: '' });
    saveDraft('OXI-1', 'comment-c1', 'b');
    saveDraft('OXI-12', 'comment', 'c');
    expect(draftFields('oxi-1')).toEqual(['description', 'comment-c1']);
    expect(hasDrafts()).toBe(true);
    clearAllDrafts();
    expect([draftFields('OXI-1'), hasDrafts()]).toEqual([[], false]);
  });
  it('remembers what was sent without an answer, which is no draft', () => {
    noteSent('OXI-1', 'comment', { text: 'hello', since: 5 });
    expect([loadSent('OXI-1', 'comment'), draftFields('OXI-1'), hasDrafts()]).toEqual([{ text: 'hello', since: 5 }, [], false]);
    setDraftOwner('grace');
    setDraftOwner('ada');
    expect(loadSent('OXI-1', 'comment')).toBeNull();
    noteSent('OXI-1', 'comment', { text: 'hello', since: 5 });
    clearSent('OXI-1', 'comment');
    expect(loadSent('OXI-1', 'comment')).toBeNull();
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

  it('keeps other things for a person in the same way', () => {
    setDraftOwner('ada');
    keepForPerson('tables.1', 'my words');
    expect(keptForPerson('tables.1')).toBe('my words');
    // The same person signs on again; then someone else.
    setDraftOwner('ada');
    expect(keptForPerson('tables.1')).toBe('my words');
    setDraftOwner('grace');
    expect(keptForPerson('tables.1')).toBeNull();
    setDraftOwner('ada');
    expect(keptForPerson('tables.1')).toBeNull();
    keepForPerson('tables.1', 'x');
    setDraftOwner(null);
    setDraftOwner('ada');
    expect(keptForPerson('tables.1')).toBeNull();
    keepForPerson('tables.1', 'x');
    keepForPerson('tables.1', null);
    expect(keptForPerson('tables.1')).toBeNull();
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

describe('drafts with a base version', () => {
  beforeEach(() => {
    globalThis.sessionStorage = memoryStorage();
    setDraftOwner('ada');
  });

  it('keeps the text with the version it started from', () => {
    const base = { updatedAt: '2026-11-30T10:00:00Z', text: 'old' };
    saveBasedDraft('OXI-1', 'description', 'new', base);
    expect(loadBasedDraft('OXI-1', 'description')).toEqual({ text: 'new', base });
    clearBasedDraft('OXI-1', 'description');
    expect(loadBasedDraft('OXI-1', 'description')).toBeNull();
    expect(loadDraft('OXI-1', 'description-base')).toBeNull();
  });

  it('ignores a draft without a usable base', () => {
    saveDraft('OXI-1', 'description', 'new');
    expect(loadBasedDraft('OXI-1', 'description')).toBeNull();
    saveDraft('OXI-1', 'description-base', '{not json');
    expect(loadBasedDraft('OXI-1', 'description')).toBeNull();
  });
});
