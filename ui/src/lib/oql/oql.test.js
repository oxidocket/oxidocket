// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { toScalar, toUtf16 } from './offsets.js';
import { tokenize, quoteIfNeeded } from './tokens.js';
import { applySuggestion, didYouMean, applyFix, oqlFieldProps } from './edit.js';
import { paint } from './paint.js';
import { prose } from './prose.js';

describe('prose', () => {
  it('splits server fragments into text and code', () => {
    expect(prose('expected `,` or `)` in the list', { capital: true })).toEqual([
      { code: false, t: 'Expected ' },
      { code: true, t: ',' },
      { code: false, t: ' or ' },
      { code: true, t: ')' },
      { code: false, t: ' in the list' },
    ]);
    expect(prose('a ` b')).toEqual([{ code: false, t: 'a ` b' }]);
    expect(prose('a ` b', { capital: true })).toEqual([{ code: false, t: 'A ` b' }]);
    expect(prose(null)).toEqual([]);
  });
});

describe('paint', () => {
  const show = (segs) => segs.map((s) => `${s.type}${s.marks.length ? `[${s.marks.join(',')}]` : ''}:${s.text}`);

  it('splits tokens where marked ranges start and end', () => {
    const src = 'stauts = Done';
    expect(show(paint(tokenize(src), [{ start: 0, end: 6, mark: 'error' }]))).toEqual(['field[error]:stauts', 'space: ', 'op:=', 'space: ', 'value:Done']);
    expect(show(paint(tokenize(src), [{ start: 2, end: 11, mark: 'error' }]))).toEqual([
      'field:st',
      'field[error]:auts',
      'space[error]: ',
      'op[error]:=',
      'space[error]: ',
      'value[error]:Do',
      'value:ne',
    ]);
  });

  it('places empty ranges as empty segments (the end of the query, the caret)', () => {
    const src = 'status =';
    expect(show(paint(tokenize(src), [{ start: 8, end: 8, mark: 'error' }, { start: 3, end: 3, mark: 'caret' }]))).toEqual(['field:sta', 'gap[caret]:', 'field:tus', 'space: ', 'op:=', 'gap[error]:']);
    expect(show(paint([], [{ start: 0, end: 0, mark: 'caret' }]))).toEqual(['gap[caret]:']);
  });
});

describe('offsets', () => {
  it('converts between UTF-16 indices and the server’s character offsets', () => {
    const text = 'summary ~ "🐛 bug" AND x';
    // The emoji is two UTF-16 units but one character.
    const afterEmoji = text.indexOf(' bug');
    expect(toScalar(text, afterEmoji)).toBe(afterEmoji - 1);
    expect(toUtf16(text, afterEmoji - 1)).toBe(afterEmoji);
    expect(toScalar(text, 3)).toBe(3);
    expect(toUtf16(text, 1000)).toBe(text.length);
    expect(toScalar(text, text.length)).toBe([...text].length);
  });
});

const kinds = (src) => tokenize(src).filter((t) => t.type !== 'space').map((t) => `${t.type}:${t.text}`);

describe('tokenize', () => {
  it('classifies fields, operators, values, keywords and functions', () => {
    expect(kinds('status = "In Progress" AND assignee IN (me(), bob) ORDER BY created DESC')).toEqual([
      'field:status',
      'op:=',
      'string:"In Progress"',
      'keyword:AND',
      'field:assignee',
      'keyword:IN',
      'paren:(',
      'function:me',
      'paren:(',
      'paren:)',
      'comma:,',
      'value:bob',
      'paren:)',
      'keyword:ORDER',
      'keyword:BY',
      'field:created',
      'keyword:DESC',
    ]);
  });

  it('knows negation, IS EMPTY, relative dates and multi-character operators', () => {
    expect(kinds('NOT (due < -7d OR labels IS NOT EMPTY) AND summary !~ x')).toEqual([
      'keyword:NOT',
      'paren:(',
      'field:due',
      'op:<',
      'number:-7d',
      'keyword:OR',
      'field:labels',
      'keyword:IS',
      'keyword:NOT',
      'keyword:EMPTY',
      'paren:)',
      'keyword:AND',
      'field:summary',
      'op:!~',
      'value:x',
    ]);
    expect(kinds('a>=1 b<>2 c==3')).toEqual(['field:a', 'op:>=', 'number:1', 'value:b', 'op:<>', 'number:2', 'value:c', 'op:==', 'number:3']);
  });

  it('marks words after ORDER BY and commas there as sort fields', () => {
    expect(kinds('ORDER BY priority DESC, key')).toEqual(['keyword:ORDER', 'keyword:BY', 'field:priority', 'keyword:DESC', 'comma:,', 'field:key']);
  });

  it('never throws on partial input and covers every character', () => {
    for (const src of ['', '"open', 'status = \'a\\\'b', '!', '((', 'x = "🐛', 'ORDER', '\u0001']) {
      const toks = tokenize(src);
      expect(toks.map((t) => t.text).join('')).toBe(src);
      for (const t of toks) expect(src.slice(t.start, t.end)).toBe(t.text);
    }
    expect(kinds('summary ~ "open')).toEqual(['field:summary', 'op:~', 'open:"open']);
  });

  it('quotes values the way the server does', () => {
    expect(quoteIfNeeded('bob')).toBe('bob');
    expect(quoteIfNeeded('In Progress')).toBe('"In Progress"');
    expect(quoteIfNeeded('and')).toBe('"and"');
    expect(quoteIfNeeded('say "hi"')).toBe('"say \\"hi\\""');
    expect(quoteIfNeeded('')).toBe('""');
  });
});

describe('applySuggestion', () => {
  const suggest = (start, end) => ({ replace: { start, end } });
  it('replaces the server’s range and leaves the cursor after a space', () => {
    expect(applySuggestion('sta', suggest(0, 3), { insert: 'status', kind: 'field' })).toMatchObject({ text: 'status ', cursor: 7 });
    expect(applySuggestion('status = ', suggest(9, 9), { insert: '"In Progress"', kind: 'value' })).toMatchObject({ text: 'status = "In Progress" ', cursor: 23 });
  });
  it('keeps what follows and does not double spaces', () => {
    expect(applySuggestion('stat = x', suggest(0, 4), { insert: 'status', kind: 'field' })).toMatchObject({ text: 'status = x', cursor: 6 });
    expect(applySuggestion('assignee IN (bo)', suggest(13, 15), { insert: 'bob', kind: 'value' })).toMatchObject({ text: 'assignee IN (bob)', cursor: 16 });
  });
  it('says which range it replaced, so the editor can insert it as an undoable edit', () => {
    expect(applySuggestion('stat = x', suggest(0, 4), { insert: 'status', kind: 'field' })).toEqual({ text: 'status = x', cursor: 6, start: 0, end: 4, insert: 'status' });
    expect(applySuggestion('label I', suggest(6, 7), { insert: 'IN', kind: 'operator' })).toEqual({ text: 'label IN (', cursor: 10, start: 6, end: 7, insert: 'IN (' });
    expect(applyFix('a = 1 AND stauts = 2', { message: 'x', position: 10, length: 6, hint: 'did you mean `status`?' })).toEqual({ text: 'a = 1 AND status = 2', cursor: 16, start: 10, end: 16, insert: 'status' });
  });

  it('opens a list after IN and works in character offsets', () => {
    expect(applySuggestion('label I', suggest(6, 7), { insert: 'IN', kind: 'operator' })).toMatchObject({ text: 'label IN (', cursor: 10 });
    // The emoji counts as one character for the server.
    const text = 'summary ~ "🐛" AND sta';
    const n = [...text].length;
    expect(applySuggestion(text, suggest(n - 3, n), { insert: 'status', kind: 'field' })).toMatchObject({ text: 'summary ~ "🐛" AND status ', cursor: text.length + 4 });
  });
});

describe('did you mean', () => {
  const err = (position, length, hint) => ({ message: 'x', position, length, hint });
  it('reads the correction from the hint', () => {
    expect(didYouMean(err(0, 6, 'did you mean `status`?'))).toBe('status');
    expect(didYouMean(err(0, 6, 'use `!=` for "is not"'))).toBe(null);
    expect(didYouMean(err(0, 6, null))).toBe(null);
  });
  it('replaces the exact span, quoting where needed', () => {
    expect(applyFix('stauts = Done', err(0, 6, 'did you mean `status`?'))).toMatchObject({ text: 'status = Done', cursor: 6 });
    expect(applyFix('status = Progres', err(9, 7, 'did you mean `In Progress`?'))).toMatchObject({ text: 'status = "In Progress"', cursor: 22 });
    expect(applyFix('status = "Progres"', err(9, 9, 'did you mean `In Progress`?'))).toMatchObject({ text: 'status = "In Progress"', cursor: 22 });
    expect(applyFix('"🐛" ~ x AND stauts = 1', err(12, 6, 'did you mean `status`?')).text).toBe('"🐛" ~ x AND status = 1');
    expect(applyFix('x', err(0, 1, 'nothing'))).toBe(null);
  });
});

describe('oqlFieldProps', () => {
  it('takes the field message and the located OQL problem from a failed save', () => {
    const oql_error = { message: 'unknown field `x`', position: 0, length: 1, hint: null };
    const e = { fieldErrors: { filter_oql: ['this OQL depends on who looks at the board'] }, problem: { oql_error } };
    expect(oqlFieldProps(e, 'filter_oql')).toEqual({ error: ['this OQL depends on who looks at the board'], oqlError: oql_error });
    expect(oqlFieldProps(null, 'filter_oql')).toEqual({ error: undefined, oqlError: null });
  });
});
