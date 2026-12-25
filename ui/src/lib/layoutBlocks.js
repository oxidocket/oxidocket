// SPDX-License-Identifier: MPL-2.0

// Layout blocks in Markdown: figures, columns, files and sortable tables,
// written as `:::figure{align=right width=50}` … `:::`. This is the only
// grammar for them, shared by the reading view (markdown.js) and the editor.
// It is strict: what is not exactly a block stays ordinary text, so
// `crates::auth` or `:::note` never changes. The vectors are in
// crates/oxidocket/tests/fixtures/markdown_blocks.json.
import { fenceTracker } from './codeFences.js';

const ALIGN = ['left', 'center', 'right', 'full'];
const WIDTH = ['25', '33', '50', '66', '75', '100'];
const UUID = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;

/**
 * The attributes of each block, in the order they are written. `values` or
 * `test` say what is allowed; `default` is what an absent one means, and is
 * left out when written. Without a default, the attribute is required.
 */
const ATTRS = {
  figure: {
    align: { values: ALIGN, default: 'center' },
    width: { values: WIDTH, default: 100, read: Number },
  },
  columns: {},
  column: {},
  file: {
    ref: { test: UUID, read: (v) => v.toLowerCase() },
    view: { values: ['card', 'preview'], default: 'card' },
    width: { values: WIDTH, default: 100, read: Number },
    align: { values: ALIGN, default: 'center' },
  },
  table: {
    sort: { test: /^[1-9]\d{0,2}$/, default: null, read: Number },
    dir: { values: ['asc', 'desc'], default: 'asc' },
    type: { values: ['text', 'number', 'date'], default: 'text' },
  },
};

/** The values the editor offers for an attribute. */
export const LAYOUT_ALIGN = ALIGN;
export const LAYOUT_WIDTH = WIDTH.map(Number);

/** Read `{a=b c=d}` (or nothing) for `kind`; null if any of it is not valid. */
function readAttrs(kind, text) {
  const spec = ATTRS[kind];
  const attrs = {};
  const body = text ? text.slice(1, -1).trim() : '';
  for (const pair of body ? body.split(/[ \t]+/) : []) {
    const eq = pair.indexOf('=');
    const name = pair.slice(0, eq);
    const value = pair.slice(eq + 1);
    if (eq < 1 || !Object.hasOwn(spec, name) || Object.hasOwn(attrs, name)) return null;
    const rule = spec[name];
    if (rule.values ? !rule.values.includes(value) : !rule.test.test(value)) return null;
    attrs[name] = rule.read ? rule.read(value) : value;
  }
  if (kind === 'table' && attrs.sort === undefined && (attrs.dir || attrs.type)) return null;
  const out = {};
  for (const [name, rule] of Object.entries(spec)) {
    if (attrs[name] === undefined && rule.default === undefined) return null;
    out[name] = attrs[name] ?? rule.default;
  }
  return out;
}

/** The attributes of `kind` in `given` (from pasted content, say) with defaults filled in, or null if one is not valid. */
export function layoutAttrs(kind, given) {
  const pairs = Object.keys(ATTRS[kind])
    .filter((name) => given[name] != null)
    .map((name) => `${name}=${given[name]}`);
  return pairs.some((pair) => /[\s{}]/.test(pair)) ? null : readAttrs(kind, `{${writeable(kind, pairs)}}`);
}

// A table's direction means nothing without a sort.
const writeable = (kind, pairs) => (kind === 'table' && !pairs.some((p) => p.startsWith('sort=')) ? '' : pairs.join(' '));

/** `{align=right}` for the attributes that differ from their default, or ''. */
function writeAttrs(kind, attrs = {}) {
  const pairs = Object.entries(ATTRS[kind])
    .filter(([name, rule]) => attrs[name] != null && attrs[name] !== rule.default)
    .map(([name]) => `${name}=${attrs[name]}`);
  return pairs.length ? `{${pairs.join(' ')}}` : '';
}

const OPEN = /^ {0,3}(?:(:::)(figure|table|column)|(::::)(columns))(\{[^{}]*\})?[ \t]*$/;
const FILE = /^ {0,3}::file\[((?:\\.|[^\\[\]])+)\](\{[^{}]*\})[ \t]*$/;
const CLOSE = /^ {0,3}:::[ \t]*$/;
const CLOSE_COLUMNS = /^ {0,3}::::[ \t]*$/;
const IMAGE = /^[ \t]*!\[(?:\\.|[^\\[\]])*\]\((?:<[^<>]*>|(?:\\.|[^\\\s()<>])+)(?:[ \t]+"(?:\\.|[^\\"])*")?\)[ \t]*$/;
const BLANK = /^[ \t]*$/;

/** Whether a line could start a layout block or, `inside` one, end it: the editor escapes such text. */
export const looksLikeBlock = (line, inside = false) => OPEN.test(line) || FILE.test(line) || (inside && (CLOSE.test(line) || CLOSE_COLUMNS.test(line)));

/** The cells of a table row, split at `|` that is not escaped. */
function cells(row) {
  const inner = row.trim().replace(/^\|/, '').replace(/(?<!\\)\|$/, '');
  return inner.split(/(?<!\\)\|/);
}

const DELIMITER_CELL = /^[ \t]*:?-+:?[ \t]*$/;

/** One GFM table and nothing else: its number of columns, or 0. */
function tableColumns(lines) {
  if (lines.length < 2 || !lines.every((l) => /(?<!\\)\|/.test(l) && !/^(?: {4}|\t)/.test(l))) return 0;
  const head = cells(lines[0]).length;
  const rule = cells(lines[1]);
  return rule.length === head && rule.every((c) => DELIMITER_CELL.test(c)) ? head : 0;
}

/** Drop blank lines at both ends. */
function trimBlank(lines) {
  let from = 0;
  let to = lines.length;
  while (from < to && BLANK.test(lines[from])) from++;
  while (to > from && BLANK.test(lines[to - 1])) to--;
  return lines.slice(from, to);
}

/** The lines after `from` up to a closing `:::`: `{ body, to }`, or null at another fence or the end. */
function simpleBody(lines, from) {
  for (let i = from + 1; i < lines.length; i++) {
    if (CLOSE.test(lines[i])) return { body: trimBlank(lines.slice(from + 1, i)), to: i + 1 };
    if (/^ {0,3}::/.test(lines[i])) return null;
  }
  return null;
}

function matchFigure(lines, from, attrs) {
  const found = simpleBody(lines, from);
  if (!found || !found.body.length || !IMAGE.test(found.body[0])) return null;
  const caption = trimBlank(found.body.slice(1));
  if (caption.some((l) => BLANK.test(l))) return null;
  return { kind: 'figure', attrs, image: found.body[0].trim(), caption: caption.map((l) => l.trim()).join('\n'), from, to: found.to };
}

function matchTable(lines, from, attrs) {
  const found = simpleBody(lines, from);
  const columns = found ? tableColumns(found.body) : 0;
  if (!columns || attrs.sort > columns) return null;
  return { kind: 'table', attrs, table: found.body.join('\n'), from, to: found.to };
}

/** A column's lines after its fence: up to a bare `:::` outside code and nested blocks. */
function columnEnd(lines, from) {
  const track = fenceTracker();
  for (let i = from + 1; i < lines.length; ) {
    if (track(lines[i]) === null) {
      if (CLOSE.test(lines[i])) return i;
      const nested = matchBlock(lines, i, false);
      if (nested) {
        i = nested.to;
        continue;
      }
      // Columns do not nest, and a stray `::::` means this one never closed.
      const m = OPEN.exec(lines[i]);
      if (CLOSE_COLUMNS.test(lines[i]) || m?.[2] === 'column' || m?.[4]) return -1;
    }
    i++;
  }
  return -1;
}

function matchColumns(lines, from) {
  const columns = [];
  let i = from + 1;
  for (; i < lines.length && !CLOSE_COLUMNS.test(lines[i]); i++) {
    if (BLANK.test(lines[i])) continue;
    const m = OPEN.exec(lines[i]);
    if (m?.[2] !== 'column' || !readAttrs('column', m[5])) return null;
    const end = columnEnd(lines, i);
    if (end < 0 || columns.length === 4) return null;
    columns.push(trimBlank(lines.slice(i + 1, end)).join('\n'));
    i = end;
  }
  return i < lines.length && columns.length >= 2 ? { kind: 'columns', columns, from, to: i + 1 } : null;
}

/** The block that starts at `lines[from]`, or null. `to` is the line after it. */
function matchBlock(lines, from, allowColumns) {
  const line = lines[from];
  if (!/^ {0,3}::/.test(line)) return null;
  const file = FILE.exec(line);
  if (file) {
    const attrs = readAttrs('file', file[2]);
    return attrs && { kind: 'file', attrs, label: file[1].replace(/\\(.)/g, '$1'), from, to: from + 1 };
  }
  const m = OPEN.exec(line);
  const name = m?.[2] ?? m?.[4];
  const attrs = name && readAttrs(name, m[5]);
  if (!attrs) return null;
  if (name === 'figure') return matchFigure(lines, from, attrs);
  if (name === 'table') return matchTable(lines, from, attrs);
  return name === 'columns' && allowColumns ? matchColumns(lines, from) : null;
}

/** Write a block the way we write them: attributes in order, defaults left out. */
export function writeBlock(block) {
  switch (block.kind) {
    case 'figure':
      return [`:::figure${writeAttrs('figure', block.attrs)}`, block.image, ...(block.caption ? [block.caption] : []), ':::'].join('\n');
    case 'file':
      return `::file[${block.label.replace(/[\\[\]]/g, '\\$&')}]${writeAttrs('file', block.attrs)}`;
    case 'table':
      return `:::table${writeAttrs('table', block.attrs.sort == null ? {} : block.attrs)}\n${block.table}\n:::`;
    case 'columns':
      return ['::::columns', ...block.columns.map((c) => `:::column\n${c ? `${c}\n` : ''}:::`), '::::'].join('\n');
    default:
      throw new TypeError(`unknown layout block: ${block.kind}`);
  }
}

// What stands in for a block while a Markdown parser reads the text around
// it: a thematic break, which ends whatever is open, padded with blanks to the
// block's own length so every other offset stays true.
const maskOf = (text) => {
  const indent = text.indexOf(':');
  return `${' '.repeat(indent)}***${text.slice(indent + 3).replace(/[^\n]/g, ' ')}`;
};
const MAX_ROUNDS = 8;

/**
 * Read a Markdown text that may hold layout blocks. `parse(masked)` parses the
 * text with each block replaced by a thematic break and returns the offsets
 * of its top-level thematic breaks (a Set, indentation not counted) with whatever else it
 * likes. A block whose offset is missing was really inside a list, a quote or
 * code: it is ordinary text, and the text is parsed again with it.
 * @template {{ breaks: Set<number> }} T
 * @param {string} source line ends must be `\n`
 * @param {(masked: string) => T} parse
 * @param {{ columns?: boolean }} [opts] `columns: false` inside a column
 * @returns {{ parsed: T, blocks: Array<any & { start: number, at: number, end: number }> }}
 */
export function parseAroundBlocks(source, parse, { columns = true } = {}) {
  if (!/^ {0,3}::/m.test(source)) return { parsed: parse(source), blocks: [] };
  const lines = source.split('\n');
  const starts = [];
  let offset = 0;
  for (const line of lines) {
    starts.push(offset);
    offset += line.length + 1;
  }
  const refused = new Set();
  for (let round = 0; round < MAX_ROUNDS; round++) {
    const blocks = [];
    const track = fenceTracker();
    for (let i = 0; i < lines.length; ) {
      const block = track(lines[i]) === null && !refused.has(i) ? matchBlock(lines, i, columns) : null;
      if (block) blocks.push({ ...block, start: starts[i], at: starts[i] + lines[i].search(/:/), end: starts[block.to - 1] + lines[block.to - 1].length });
      i = block ? block.to : i + 1;
    }
    let masked = '';
    let at = 0;
    for (const b of blocks) {
      masked += source.slice(at, b.start) + maskOf(source.slice(b.start, b.end));
      at = b.end;
    }
    const parsed = parse(masked + source.slice(at));
    const wrong = blocks.filter((b) => !parsed.breaks.has(b.at));
    if (!wrong.length) return { parsed, blocks };
    for (const b of wrong) refused.add(b.from);
  }
  return { parsed: parse(source), blocks: [] };
}
