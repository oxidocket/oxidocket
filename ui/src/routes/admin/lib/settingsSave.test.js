// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it, vi } from 'vitest';
import { applyMaximum, openMaximum, saveForm } from './settingsSave.js';
import { chooseMaximum, toForm } from './settingsForm.js';

const settings = (max, more = {}) => ({ instance_name: 'OxiDocket', max_token_lifetime_days: max, maintenance: { enabled: false }, ...more });
const doc = (max, etag, more) => ({ settings: settings(max, more), etag });
const form = (d, max, decision) => {
  const f = toForm(d.settings);
  chooseMaximum(f, max);
  Object.assign(f.existing_tokens, decision);
  return f;
};
const EXPIRE = { action: 'expire_now' };

/** What the sequence uses, recording the order of its steps. */
function steps({ count = { tokens: 2, owners: 1 }, yes = true, fail } = {}) {
  const log = [];
  return {
    log,
    preview: vi.fn(async (days) => {
      log.push(`count ${days}`);
      if (fail) throw fail;
      return count;
    }),
    confirm: vi.fn(async (c) => {
      log.push('confirm');
      expect(c.body).toContain('of 1 person');
      return yes;
    }),
    save: vi.fn(async (_body, etag) => {
      log.push(`save ${etag}`);
      return { settings: settings(90), etag: '"9"', tokensChanged: 2 };
    }),
    busy: (on) => log.push(on ? 'busy' : 'idle'),
  };
}

describe('saving the form', () => {
  it('expires tokens only after a fresh count and a yes', async () => {
    const d = doc(null, '"1"');
    const s = steps();
    expect(await saveForm(form(d, '90', EXPIRE), d, d, s)).toMatchObject({ status: 'saved', action: EXPIRE, tokensChanged: 2 });
    expect(s.log).toEqual(['busy', 'count 90', 'idle', 'confirm', 'busy', 'save "1"', 'idle']);
    expect(s.save.mock.calls[0][0]).toEqual({ max_token_lifetime_days: 90, existing_tokens: EXPIRE });
  });
  it('saves nothing after a no, or without a count', async () => {
    const d = doc(null, '"1"');
    const no = steps({ yes: false });
    expect(await saveForm(form(d, '90', EXPIRE), d, d, no)).toEqual({ status: 'canceled' });
    const error = new Error('down');
    const uncounted = steps({ fail: error });
    expect(await saveForm(form(d, '90', EXPIRE), d, d, uncounted)).toEqual({ status: 'uncounted', error });
    expect(uncounted.confirm).not.toHaveBeenCalled();
    for (const s of [no, uncounted]) {
      expect(s.save).not.toHaveBeenCalled();
      expect(s.log.at(-1)).not.toBe('busy');
    }
  });
  it('asks nothing for the rest', async () => {
    const d = doc(null, '"1"');
    for (const decision of [{ action: 'grace', days: '5' }, { action: 'keep' }]) {
      const s = steps();
      await saveForm(form(d, '90', decision), d, d, s);
      expect(s.log).toEqual(['busy', 'save "1"', 'idle']);
    }
  });
  it('on top of a document with another maximum, saves nothing: the decision was for the old one', async () => {
    const d = doc(null, '"1"');
    const s = steps();
    expect(await saveForm(form(d, '30', EXPIRE), d, doc(90, '"2"'), s)).toEqual({ status: 'review' });
    expect(s.log).toEqual([]);
  });
  it('on top of a document with other changes, asks again and saves over that one', async () => {
    const d = doc(null, '"1"');
    const s = steps();
    await saveForm(form(d, '30', EXPIRE), d, doc(null, '"2"', { instance_name: 'Theirs' }), s);
    expect(s.log).toEqual(['busy', 'count 30', 'idle', 'confirm', 'busy', 'save "2"', 'idle']);
  });
  it('is idle again when the save fails', async () => {
    const d = doc(null, '"1"');
    const s = steps();
    s.save.mockRejectedValue(new Error('409'));
    await expect(saveForm(form(d, '90', { action: 'keep' }), d, d, s)).rejects.toThrow('409');
    expect(s.log.at(-1)).toBe('idle');
  });
});

describe('applying the maximum in force', () => {
  const opened = (doc_, decision) => {
    const dialog = openMaximum(doc_, { tokens: 2, owners: 1 });
    Object.assign(dialog.decision, decision);
    return dialog;
  };

  it('keeps the maximum, the version and the count it was opened with', () => {
    expect(openMaximum(doc(90, '"1"'), { tokens: 2, owners: 1 })).toEqual({
      maximum: 90,
      etag: '"1"',
      about: '2 API tokens of 1 person are over the maximum of 90 days.',
      decision: { action: '', days: '30' },
    });
  });
  it('counts and saves for what it was opened with, whatever arrives meanwhile', async () => {
    const live = doc(90, '"1"');
    const dialog = opened(live, EXPIRE);
    // Someone else's change reaches the page before the count, and again before the yes.
    Object.assign(live, doc(30, '"2"'));
    const s = steps();
    s.confirm.mockImplementation(async (c) => {
      expect(c.body).toContain('90 days');
      Object.assign(live, doc(30, '"3"'));
      return true;
    });
    expect(await applyMaximum(dialog, s)).toMatchObject({ status: 'saved', action: EXPIRE, tokensChanged: 2 });
    expect(s.preview).toHaveBeenCalledExactlyOnceWith(90);
    expect(s.save).toHaveBeenCalledExactlyOnceWith({ existing_tokens: EXPIRE }, '"1"');
  });
  it('sends a grace period for that version too, without a question', async () => {
    const s = steps();
    await applyMaximum(opened(doc(90, '"1"'), { action: 'grace', days: '5' }), s);
    expect(s.log).toEqual(['busy', 'save "1"', 'idle']);
    expect(s.save.mock.calls[0][0]).toEqual({ existing_tokens: { action: 'grace', days: 5 } });
  });
  it('changes nothing after a no, or without a count', async () => {
    for (const s of [steps({ yes: false }), steps({ fail: new Error('down') })]) {
      expect((await applyMaximum(opened(doc(90, '"1"'), EXPIRE), s)).status).not.toBe('saved');
      expect(s.save).not.toHaveBeenCalled();
    }
  });
});
