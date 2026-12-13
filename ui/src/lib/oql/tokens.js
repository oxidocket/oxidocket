// SPDX-License-Identifier: MPL-2.0

// OQL tokens for syntax colouring. It follows the server's lexer
// (search/oql/lexer.rs) for where tokens start and end, and adds enough
// context to tell fields from values. It never throws: half-typed queries
// colour as well as they can, and the tokens always cover the whole text.
//
// Types: field, op, value, number, string, open (an unclosed string),
// keyword, function, paren, comma, space.

export const KEYWORDS = ['AND', 'OR', 'NOT', 'IN', 'IS', 'EMPTY', 'NULL', 'ORDER', 'BY', 'ASC', 'DESC'];
const KEYWORD = new Set(KEYWORDS);
const DELIMITERS = new Set([...'"\'(),=!~<>']);
// eslint-disable-next-line no-control-regex
const isSpace = (c) => /[\s\u0000-\u001f\u007f]/.test(c);
const isDelimiter = (c) => isSpace(c) || DELIMITERS.has(c);
const NUMBER = /^[-+]?\d[\w:.+-]*$/;

/** Quote `value` when it is not a plain word, exactly as the server does. */
export function quoteIfNeeded(value) {
  const plain = value !== '' && ![...value].some(isDelimiter) && !KEYWORD.has(value.toUpperCase());
  return plain ? value : `"${value.replaceAll('\\', '\\\\').replaceAll('"', '\\"')}"`;
}

/** Raw tokens: where each starts and ends (UTF-16), before classification. */
function lex(src) {
  const out = [];
  let i = 0;
  const push = (type, end) => {
    out.push({ type, text: src.slice(i, end), start: i, end });
    i = end;
  };
  while (i < src.length) {
    const c = src[i];
    const next = src[i + 1];
    if (isSpace(c)) {
      let j = i + 1;
      while (j < src.length && isSpace(src[j])) j++;
      push('space', j);
    } else if (c === '(' || c === ')') push('paren', i + 1);
    else if (c === ',') push('comma', i + 1);
    else if (c === '=') push('op', next === '=' ? i + 2 : i + 1);
    else if (c === '~') push('op', i + 1);
    else if (c === '!') push('op', next === '=' || next === '~' ? i + 2 : i + 1);
    else if (c === '<') push('op', next === '=' || next === '>' ? i + 2 : i + 1);
    else if (c === '>') push('op', next === '=' ? i + 2 : i + 1);
    else if (c === '"' || c === "'") {
      let j = i + 1;
      while (j < src.length && src[j] !== c) j += src[j] === '\\' && j + 1 < src.length ? 2 : 1;
      if (j < src.length) push('string', j + 1);
      else push('open', src.length);
    } else {
      let j = i;
      while (j < src.length && !isDelimiter(src[j])) j++;
      push('word', j);
    }
  }
  return out;
}

/**
 * @param {string} src
 * @returns {Array<{ type: string, text: string, start: number, end: number }>}
 */
export function tokenize(src) {
  const toks = lex(src);
  /** @type {Array<'group'|'list'|'call'>} */
  const parens = [];
  let expectField = true;
  let sorting = false;
  let last = null; // the previous significant token
  toks.forEach((t, k) => {
    if (t.type === 'space') return;
    if (t.type === 'word') {
      const upper = t.text.toUpperCase();
      const following = toks.slice(k + 1).find((x) => x.type !== 'space');
      if (KEYWORD.has(upper)) {
        t.type = 'keyword';
        if (upper === 'AND' || upper === 'OR' || upper === 'NOT') expectField = !(last?.type === 'keyword' && last.text.toUpperCase() === 'IS');
        else if (upper === 'BY' && last?.text.toUpperCase() === 'ORDER') sorting = expectField = true;
        else if (upper === 'ORDER') expectField = false;
      } else if (following?.text === '(') t.type = 'function';
      else if (expectField) {
        t.type = 'field';
        expectField = false;
      } else t.type = NUMBER.test(t.text) ? 'number' : 'value';
    } else if (t.text === '(') {
      const call = last?.type === 'function';
      const list = last?.type === 'keyword' && last.text.toUpperCase() === 'IN';
      parens.push(call ? 'call' : list ? 'list' : 'group');
      expectField = !call && !list;
    } else if (t.text === ')') {
      parens.pop();
      expectField = false;
    } else if (t.type === 'comma') {
      expectField = sorting && !parens.length;
    } else if (t.type === 'op' || t.type === 'string' || t.type === 'open') {
      expectField = false;
    }
    last = t;
  });
  return toks;
}
