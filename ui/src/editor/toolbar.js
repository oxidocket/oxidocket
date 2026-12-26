// SPDX-License-Identifier: MPL-2.0

// The editor's toolbar as data. The ids are the actions of rich.js.

import { orderInWords } from '../lib/tableSort.js';

/** Paragraph styles, for the first menu. */
export const STYLES = [
  { id: 'text', label: 'Text', shortcut: 'mod+alt+0' },
  { id: 'h1', label: 'Heading 1', shortcut: 'mod+alt+1' },
  { id: 'h2', label: 'Heading 2', shortcut: 'mod+alt+2' },
  { id: 'h3', label: 'Heading 3', shortcut: 'mod+alt+3' },
];

/** Groups of toggle buttons, divided by a line. */
export const BUTTONS = [
  [
    { id: 'bold', icon: 'bold', label: 'Bold', shortcut: 'mod+b' },
    { id: 'italic', icon: 'italic', label: 'Italic', shortcut: 'mod+i' },
    { id: 'strike', icon: 'strike', label: 'Strikethrough', shortcut: 'mod+alt+x' },
    { id: 'code', icon: 'code', label: 'Code', shortcut: 'mod+e' },
    { id: 'link', icon: 'link', label: 'Link' },
  ],
  [
    { id: 'bullets', icon: 'bullets', label: 'Bulleted list', shortcut: 'mod+alt+8' },
    { id: 'numbers', icon: 'numbers', label: 'Numbered list', shortcut: 'mod+alt+7' },
    { id: 'tasks', icon: 'check-square', label: 'Task list' },
  ],
];

/** The Insert menu. */
export const INSERT = [
  { id: 'page', icon: 'page', label: 'Link to a page', shortcut: '[[' },
  { id: 'quote', icon: 'quote', label: 'Quote', shortcut: 'mod+shift+b' },
  { id: 'codeblock', icon: 'code-block', label: 'Code block', shortcut: 'mod+alt+c' },
  { id: 'table', icon: 'table', label: 'Table' },
  { id: 'columns', icon: 'columns', label: 'Columns' },
  { id: 'rule', icon: 'divider', label: 'Divider' },
];

/** What it offers in columns; at most four stand side by side. */
export const inColumns = (count) => [
  ...(count < 4 ? [{ id: 'addColumn', label: 'Add column to the right' }] : []),
  { id: 'stackColumns', label: 'Put columns one below the other' },
  { id: 'deleteColumns', label: 'Delete this column', danger: true },
];

/** Where a picture or file stands. */
export const ALIGNS = [
  { id: 'left', icon: 'align-left', label: 'Left, text beside it' },
  { id: 'center', icon: 'align-center', label: 'Center' },
  { id: 'right', icon: 'align-right', label: 'Right, text beside it' },
  { id: 'full', icon: 'align-full', label: 'Full width' },
];

/** The order in which readers first see the rows of a table (`order` of rich.js). */
export const orderItems = ({ kind, dir, written }) => [
  { id: 'sortAsc', label: sentence(orderInWords(kind, 'asc')), checked: dir === 'asc' },
  { id: 'sortDesc', label: sentence(orderInWords(kind, 'desc')), checked: dir === 'desc' },
  { id: 'sortOff', label: 'As written', checked: written },
];
/** What the values in the column are taken for, once readers get the table sorted by it. */
export const kindItems = ({ kind }) => [
  { id: 'asText', label: 'Text', checked: kind === 'text' },
  { id: 'asNumber', label: 'Numbers', checked: kind === 'number' },
  { id: 'asDate', label: 'Dates', checked: kind === 'date' },
];
/** What to do when the points in amounts were taken for thousands, and nothing in the column says so. */
export const guessHint = ({ guessed }) => (guessed ? `${guessed} is read as ${guessed.replaceAll('.', '')}. If it has decimals, write 4.00 instead of 4.` : '');
const sentence = (words) => words[0].toUpperCase() + words.slice(1);

/** What the Insert menu offers inside a table. */
export const IN_TABLE = [
  { id: 'rowAfter', label: 'Add row below' },
  { id: 'columnAfter', label: 'Add column right' },
  { id: 'deleteRow', label: 'Delete row' },
  { id: 'deleteColumn', label: 'Delete column' },
  { id: 'deleteTable', label: 'Delete table', danger: true },
];
