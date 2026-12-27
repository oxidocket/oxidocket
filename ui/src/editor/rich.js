// SPDX-License-Identifier: MPL-2.0

// The rich editing surface that RichEditor.svelte mounts, loaded on demand
// (the engine, its node views and its keys). RichEditor sees only this API.
import {
  createCodeBlockCommand,
  removeLinkCommand,
  setLinkCommand,
  splitListItemCommand,
  toggleBlockquoteCommand,
  toggleBulletListCommand,
  toggleEmphasisCommand,
  toggleInlineCodeCommand,
  toggleOrderedListCommand,
  toggleStrongCommand,
  turnIntoTextCommand,
  wrapInHeadingCommand,
} from '@milkdown/preset-commonmark';
import {
  addRowAfterCommand,
  getGfmFormat,
  insertTableCommand,
  taskCheckboxPlugin,
  toggleStrikethroughCommand,
  toggleTaskListCommand,
} from '@milkdown/preset-gfm';
import { GapCursor, gapCursor } from '@milkdown/prose/gapcursor';
import { isHistoryTransaction } from '@milkdown/prose/history';
import { InputRule } from '@milkdown/prose/inputrules';
import { Fragment, Slice } from '@milkdown/prose/model';
import { NodeSelection, Plugin, PluginKey, Selection, TextSelection } from '@milkdown/prose/state';
import { isInTable, selectedRect } from '@milkdown/prose/tables';
import { Decoration, DecorationSet } from '@milkdown/prose/view';
import { commandsCtx, inputRulesCtx, parserCtx, serializerCtx } from '@milkdown/core';
import { $inputRule, $prose } from '@milkdown/utils';
import { contentUrl, fileIdIn } from '../lib/attachments.js';
import { linkedAddresses } from '../lib/bareLinks.js';
import { isSafeHref } from '../lib/markdown.js';
import { findMentions } from '../lib/mentions.js';
import { reveal } from '../lib/reveal.js';
import { lettersIn } from '../lib/typeahead.js';
import { addColumn, arrangedAt, arrangementOf, beside, columnsAt, deleteColumns, insertColumns, insertFiles, insertFilesAt, moveBlock, moveColumn, naturalSize, placeForBlocks, removeBlock, removeFile, setBlock, stackColumns, widthFor, writeCaption } from './blockCommands.js';
import { namedFiles } from './copying.js';
import { dropping, handleDrop, holdPlace, heldPlace } from './dropping.js';
import { createEngine } from './engine.js';
import { expressible, isWhole, pasteWhole } from './expressible.js';
import { plainEnds } from './keepSource.js';
import { linkAddress, openLink } from './linkAddress.js';
import { cleanPasted } from './pastedHtml.js';
import { addColumnAfter, deleteColumn, deleteRow, deleteTable, orderForReaders, readAs, readersOrder } from './tableCommands.js';
import { referenceChips } from './references.svelte.js';
import { viewedNode } from './schema.js';
import { nodeViews, showCell } from './views.js';

/**
 * A rule at the caret and a line to type on after it; after the table or
 * figure where neither can stand in it. (Milkdown's command fails in an empty
 * item and on a selection.)
 */
function insertRule(state, dispatch) {
  const { hr, paragraph } = state.schema.nodes;
  const { tr, at } = placeForBlocks(state);
  tr.insert(at, [hr.create(), paragraph.create()]);
  dispatch(tr.setSelection(Selection.near(tr.doc.resolve(at + 2))).scrollIntoView());
}

/** A file's name as the label of its card: one line, and never empty. */
const labelFor = (name) => name.replace(/\s+/g, ' ').trim() || 'File';

/** Toolbar actions (toolbar.js) as Milkdown commands or ProseMirror ones. */
const COMMANDS = {
  bold: [toggleStrongCommand],
  italic: [toggleEmphasisCommand],
  strike: [toggleStrikethroughCommand],
  code: [toggleInlineCodeCommand],
  bullets: [toggleBulletListCommand],
  numbers: [toggleOrderedListCommand],
  tasks: [toggleTaskListCommand],
  quote: [toggleBlockquoteCommand],
  codeblock: [createCodeBlockCommand],
  rule: insertRule,
  text: [turnIntoTextCommand],
  h1: [wrapInHeadingCommand, 1],
  h2: [wrapInHeadingCommand, 2],
  h3: [wrapInHeadingCommand, 3],
  table: [insertTableCommand, { row: 3, col: 3 }],
  rowAfter: [addRowAfterCommand],
  columnAfter: addColumnAfter,
  deleteRow,
  deleteColumn,
  deleteTable,
  sortAsc: orderForReaders('asc'),
  sortDesc: orderForReaders('desc'),
  sortOff: orderForReaders(null),
  asText: readAs('text'),
  asNumber: readAs('number'),
  asDate: readAs('date'),
  columns: insertColumns,
  addColumn,
  deleteColumns,
  stackColumns,
  // For the selected picture or file.
  set: (state, dispatch, attrs) => setBlock(attrs)(state, dispatch),
  naturalSize,
  caption: (state, dispatch, width) => writeCaption(width)(state, dispatch),
  besideNext: beside(1),
  besidePrevious: beside(-1),
  columnLeft: moveColumn(-1),
  columnRight: moveColumn(1),
  moveUp: moveBlock(-1),
  moveDown: moveBlock(1),
  removeBlock,
};

/** Numbers for the tasks of a list, ticks and all. (Milkdown's command makes plain items of them.) */
function numberTasks({ selection: { $from, $to }, schema, tr }, dispatch) {
  const { bullet_list, list_item, ordered_list } = schema.nodes;
  const range = $from.blockRange($to, (node) => node.firstChild?.type === list_item);
  const list = range?.parent;
  if (list?.type !== bullet_list || !list.children.some((item) => item.attrs.checked !== null)) return false;
  const at = $from.before(range.depth);
  tr.setNodeMarkup(at, ordered_list, { order: 1, spread: list.attrs.spread });
  list.forEach((item, offset, i) => tr.setNodeMarkup(at + 1 + offset, null, { ...item.attrs, listType: 'ordered', label: `${i + 1}.` }));
  dispatch(tr.scrollIntoView());
  return true;
}

/** Which toolbar buttons are on, from Milkdown's description of the selection. */
function formatOf(ctx, state) {
  const f = getGfmFormat(ctx, state);
  const on = { bold: f.strong, italic: f.emphasis, strike: f.strikethrough, code: f.inlineCode, bullets: f.list === 'bullet', numbers: f.list === 'ordered', tasks: f.list === 'task', quote: f.blockquote, codeblock: f.block === 'code_block', link: !!f.link };
  return { on, style: f.headingLevel ? `h${f.headingLevel}` : 'text', href: f.link?.href ?? '', inTable: isInTable(state), order: () => readersOrder(state), columns: columnsAt(state), block: arrangementOf(state), empty: state.doc.childCount === 1 && state.doc.firstChild.type.name === 'paragraph' && !state.doc.content.firstChild.childCount };
}

/** `---` typed: a rule, and a line after it if no text is. (Milkdown's own selects the block below, which the next letter replaces.) */
const ruleRule = $inputRule(
  () =>
    new InputRule(/^(?:---|___\s|\*\*\*\s)$/, ({ tr, schema, doc }, _, start, end) => {
      const { hr, paragraph } = schema.nodes;
      const goesOn = end < doc.resolve(start).end();
      tr.replaceWith(start - 1, end, goesOn ? hr.create() : [hr.create(), paragraph.create()]);
      return tr.setSelection(Selection.near(tr.doc.resolve(start)));
    }),
);

/** `\@` typed: an `@` that mentions nobody. */
const escapedAtRule = $inputRule(
  () => new InputRule(/\\@$/, (state, _, start, end) => state.tr.replaceWith(start, end, state.schema.text('@', [state.schema.marks.escaped_at.create()]))),
);

/** `[ ] ` at the start of a paragraph: a task list. (In a list item, Milkdown's own rule makes the item a task.) */
const taskRule = $inputRule(
  () =>
    new InputRule(/^\[([ x])\] $/, (state, [, mark], start, end) => {
      const { schema, doc } = state;
      const $start = doc.resolve(start);
      if ($start.parent.type.name !== 'paragraph' || $start.node(-1).type.name === 'list_item') return null;
      const tr = state.tr.delete(start, end);
      const range = tr.doc.resolve(start).blockRange();
      const item = { type: schema.nodes.list_item, attrs: { checked: mark === 'x' } };
      return $start.node(-1).canReplaceWith($start.index(-1), $start.indexAfter(-1), schema.nodes.bullet_list) ? tr.wrap(range, [{ type: schema.nodes.bullet_list }, item]) : null;
    }),
);

/** The bare links and possible mentions in a text node: `[start, end]`, `[start, end, name]`. Nodes never change. */
const readings = new WeakMap();
function readText(node) {
  let read = readings.get(node);
  if (read) return read;
  const links = node.marks.some((m) => m.type.name === 'link') ? [] : [...linkedAddresses(node.text)].map(({ start, end }) => [start, end]);
  const people = findMentions(node.text).map(({ start, name }) => [start, start + 1 + name.length, name.toLowerCase()]);
  read = { links, people };
  readings.set(node, read);
  return read;
}

/** Bare links look like links, mentions of people who are found like chips, and the column that readers get a table sorted by has an arrow. */
const decorate = (doc, lookup) => {
  const found = [];
  doc.descendants((node, pos, parent) => {
    const head = parent.type.name === 'layout_table' && node.firstChild;
    // In the middle of an edit the column may be gone.
    if (head && parent.attrs.sort && parent.attrs.sort <= head.childCount) {
      let at = pos + 2;
      for (let i = 1; i < parent.attrs.sort; i++) at += head.child(i - 1).nodeSize;
      found.push(Decoration.node(at, at + head.child(parent.attrs.sort - 1).nodeSize, { class: `sorted-${parent.attrs.dir}` }));
    }
    if (!node.isText || parent.type.spec.code || node.marks.some((m) => ['inlineCode', 'escaped_at'].includes(m.type.name))) return;
    const { links, people } = readText(node);
    for (const [from, to] of links) found.push(Decoration.inline(pos + from, pos + to, { class: 'bare-link', 'data-address': node.text.slice(from, to) }));
    for (const [from, to, name] of people) if (lookup(name)) found.push(Decoration.inline(pos + from, pos + to, { class: 'mention' }));
  });
  return DecorationSet.create(doc, found);
};
const looks = new PluginKey('LOOKS');
const looksPlugin = (lookup) =>
  $prose(
    () =>
      new Plugin({
        key: looks,
        state: {
          init: (_, { doc }) => decorate(doc, lookup),
          apply: (tr, set) => (tr.docChanged || tr.getMeta(looks) ? decorate(tr.doc, lookup) : set),
        },
        props: { decorations: (state) => looks.getState(state) },
      }),
  );

/** Enter over text whose deletion leaves no line to split (ProseMirror's own command throws): a new line in its place. */
function deleteBlocks(view) {
  const { tr } = view.state;
  if (tr.selection.empty || tr.selection.node || tr.deleteSelection().selection.$from.depth) return false;
  const { $to } = tr.selection;
  view.dispatch(tr.insert($to.pos, view.state.schema.nodes.paragraph.create()).setSelection(Selection.near(tr.doc.resolve($to.pos))).scrollIntoView());
  return true;
}

/** Enter in a done task: the task that is new is still to do. */
function splitDoneTask(ctx, { state, dispatch }) {
  const { $from, empty } = state.selection;
  const item = $from.depth > 1 && $from.node(-1);
  if (!empty || !item || item.attrs.checked !== true || !$from.parent.content.size) return false;
  const start = $from.before(-1);
  return ctx.get(commandsCtx).get(splitListItemCommand.key)()(state, (tr) => {
    // At the start of the text, the new one is the empty one above.
    const above = $from.parentOffset === 0 && $from.index(-1) === 0;
    const at = above ? start : tr.selection.$from.before(-1);
    dispatch(tr.setNodeMarkup(at, null, { ...tr.doc.nodeAt(at).attrs, checked: false }));
  });
}

/** Text after the last block, so there is always somewhere to type below a table, code or a figure. */
function typeBelow(view) {
  const { doc, schema, tr } = view.state;
  if (doc.lastChild.type.name !== 'paragraph') tr.insert(doc.content.size, schema.nodes.paragraph.create());
  view.dispatch(tr.setSelection(Selection.atEnd(tr.doc)));
}

/** Whether the caret is below the last block, a table say. Firefox would take it back into that one with the next ArrowDown. */
const isBelowAll = (selection) => selection instanceof GapCursor && selection.head === selection.$from.doc.content.size;

const edited = new PluginKey('EDITED');
/** What someone picked is put in. */
const PICKED = 'oxidocket.picked';
/** How a transaction changed the text, for the suggestions. @returns {import('./suggest.svelte.js').How} */
function howOf(tr) {
  if (!tr.docChanged) return 'caret';
  if (isHistoryTransaction(tr) || tr.getMeta(PICKED) || /^(paste|drop|cut)$/.test(tr.getMeta('uiEvent'))) return 'change';
  return tr.steps.some((s) => s.slice?.size) ? 'insert' : 'delete';
}

/**
 * @param {{ root: HTMLElement, value: string, attributes: () => Record<string, string>, files?: import('./views.js').Files & { ofData?: (html: string) => string, outside?: (text: string) => string, missing?: (id: string) => string },
 *   remoteImages: () => boolean, lookup: (name: string) => any,
 *   onkey: (e: KeyboardEvent) => boolean, onchange: () => void, onselect: (format: any, how: import('./suggest.svelte.js').How) => void }} options
 */
export async function mountRich({ root, value, attributes, remoteImages, lookup, files, onkey, onchange, onselect }) {
  let engine = null;
  const parse = (text) => engine.ctx.get(parserCtx)(text);
  /** Text as Markdown. Paragraphs at its ends join the text around it; a list or a table stays whole. */
  const markdownSlice = (text) => {
    const source = plainEnds(text);
    let { content } = parse(source);
    // Part of a line keeps the spaces at its ends.
    if (content.childCount === 1 && content.firstChild.type.name === 'paragraph' && !source.includes('\n')) {
      const space = (s) => (s ? Fragment.from(engine.view.state.schema.text(s)) : Fragment.empty);
      const { firstChild: line } = content;
      const inside = space(source.slice(0, source.length - source.trimStart().length)).append(line.content).append(space(source.slice(source.trimEnd().length)));
      content = Fragment.from(line.copy(inside));
    }
    const open = (node) => (node.type.name === 'paragraph' ? 1 : 0);
    return new Slice(content, open(content.firstChild), open(content.lastChild));
  };

  function pasteMarkdown(text) {
    const { view } = engine;
    const read = markdownSlice(text);
    if (!pasteWhole(view, read)) view.dispatch(view.state.tr.replaceSelection(read).scrollIntoView());
  }

  /** While a text is only tried (`keeps`), nobody hears of it. */
  let trying = false;
  const watch = $prose(
    () =>
      new Plugin({
        key: edited,
        // What other plugins add to an edit does not change what it was.
        state: { init: () => 'caret', apply: (tr, how) => (tr.getMeta('appendedTransaction') ? how : howOf(tr)) },
        // A pasted item belongs to the list it is in. Milkdown goes by what it
        // was, and would change the whole list at the next key; and it would
        // number the items then, after which a tick could not be undone.
        appendTransaction(transactions, _, { doc, tr }) {
          if (!transactions.some((t) => t.docChanged && !t.isGeneric)) return null;
          doc.descendants((node, pos, parent, index) => {
            if (node.type.name === 'list_item') {
              const own = parent.type.name === 'ordered_list' ? { listType: 'ordered', label: `${parent.attrs.order + index}.` } : { listType: 'bullet' };
              for (const [name, value] of Object.entries(own)) if (node.attrs[name] !== value) tr.setNodeAttribute(pos, name, value);
            }
            return !node.isTextblock;
          });
          return tr.docChanged ? tr : null;
        },
        view: () => ({
          update(view, before) {
            if (trying) return;
            if (view.state.doc !== before.doc) onchange();
            const { state } = view;
            if (state.doc !== before.doc || !state.selection.eq(before.selection) || state.storedMarks !== before.storedMarks) onselect(formatOf(engine.ctx, state), edited.getState(state));
          },
        }),
      }),
  );

  /** What is copied, as Markdown. */
  function asMarkdown(slice) {
    const { schema } = engine.view.state;
    // From inside one text: that, without the cell or item it is in.
    let { content, openStart } = slice;
    for (; openStart > 1 && content.childCount === 1 && !content.firstChild.inlineContent; openStart--) content = content.firstChild.content;
    if (openStart && content.childCount === 1 && content.firstChild.inlineContent) {
      return engine.ctx.get(serializerCtx)(schema.node('doc', null, [schema.node('paragraph', null, content.firstChild.content)])).trimEnd();
    }
    const doc = schema.topNodeType.createAndFill(null, slice.content);
    return doc ? engine.ctx.get(serializerCtx)(doc).trimEnd() : slice.content.textBetween(0, slice.content.size, '\n\n');
  }
  /** What was copied or dragged last, as it stands here, if it left without some of its files. */
  let copied = null;

  const drops = dropping();
  engine = await createEngine({
    root,
    value,
    extend: [expressible, watch, looksPlugin(lookup), $prose(referenceChips), taskCheckboxPlugin, escapedAtRule, taskRule, ruleRule, $prose(() => gapCursor()), ...drops.plugins.map((p) => $prose(() => p)), ...nodeViews({ remoteImages, node: viewedNode, files })].flat(),
    view: {
      attributes,
      handleKeyDown: (view, e) => onkey(e) || (e.key === 'Enter' && !e.shiftKey && !e.metaKey && !e.ctrlKey && !e.altKey && (deleteBlocks(view) || splitDoneTask(engine.ctx, view))) || (e.key === 'ArrowDown' && !e.shiftKey && isBelowAll(view.state.selection)),
      clipboardTextParser: (text, $context, plain) => (plain ? undefined : markdownSlice(text)),
      clipboardTextSerializer: (slice) => {
        const text = asMarkdown(slice);
        if (copied) copied.text = text;
        return text;
      },
      transformPastedHTML: (html) => cleanPasted(files?.ofData?.(html) ?? html),
      transformCopied: (whole) => {
        const slice = files?.missing ? namedFiles(whole, files.missing) : whole;
        copied = slice === whole ? null : { whole };
        const text = files?.outside ? JSON.stringify(slice.toJSON()) : '';
        const real = text && files.outside(text);
        return real === text ? slice : Slice.fromJSON(engine.view.state.schema, JSON.parse(real));
      },
      handlePaste: (view, e, slice) => {
        const data = e.clipboardData;
        const text = data?.getData('text/plain') ?? '';
        // Back in the text it was copied from, a file is that file again.
        if (copied && text.replace(/\r\n/g, '\n') === copied.text && data.getData('text/html').includes('data-pm-slice')) slice = copied.whole;
        const { selection } = view.state;
        if (selection.$from.parent.type.spec.code) return false;
        // An address pasted over text links it.
        if (!selection.empty && /^https?:\/\/\S+$/.test(text.trim()) && isSafeHref(text) && selection.$from.sameParent(selection.$to)) {
          return engine.run(setLinkCommand, { href: text.trim() });
        }
        // Code editors add HTML that is only colors: the text is what was copied.
        if (text && data.getData('vscode-editor-data')) {
          pasteMarkdown(text);
          return true;
        }
        return pasteWhole(view, slice);
      },
      handleDrop,
      // The editor goes on from there: it scrolls to the caret, and knows nothing of bars.
      handleScrollToSelection: (view) => {
        showCell(view);
        queueMicrotask(() => !view.isDestroyed && reveal(view.dom, view.coordsAtPos(view.state.selection.head)));
        return false;
      },
      handleClick: (_, __, e) => {
        const link = (e.metaKey || e.ctrlKey) && e.target.closest?.('a[href], .bare-link');
        // A bare address is no link here, but readers get one.
        const href = link && (link.href ?? linkAddress(link.dataset.address));
        if (href) openLink(href);
        return !!href;
      },
      handleDOMEvents: {
        mousedown: (view, e) => {
          const last = view.dom.lastElementChild;
          if (e.target !== view.dom || !last || e.clientY <= last.getBoundingClientRect().bottom) return false;
          e.preventDefault();
          typeBelow(view);
          view.focus();
          return true;
        },
      },
    },
  });
  const { view } = engine;
  // What is dragged within the text moves as it is.
  const ondragstart = () => copied && view.dragging && (view.dragging.slice = copied.whole);
  root.addEventListener('dragstart', ondragstart);
  /** Whether anyone has been in the text: until then, its caret says nothing. */
  let entered = false;
  root.addEventListener('focusin', () => (entered = true), { once: true });
  /** The place in the document of the one after `at` characters of its Markdown `text`, or null for the end. */
  function placeOf({ text, at }) {
    if (at === text.length) return null;
    if (!at) return 0;
    const before = lettersIn(text.slice(at, at + 1)) > 0;
    let left = lettersIn(text.slice(0, at)) + (before ? 1 : 0);
    let found = null;
    view.state.doc.descendants((node, pos) => {
      if (found !== null || !node.isText) return found === null;
      for (const { index, 0: letter } of node.text.matchAll(/[\p{L}\p{N}]/gu)) {
        if (--left) continue;
        found = pos + index + (before ? 0 : letter.length);
        break;
      }
      return false;
    });
    return found;
  }
  const toEnd = () => view.dispatch(view.state.tr.setSelection(Selection.atEnd(view.state.doc)));
  // A shortcut for a block (`# `, `---`) is a text in a cell or caption: it
  // would tear the table or replace the figure. And in place of a selected
  // block nothing is a shortcut: it would be read from the blocks before it.
  for (const rule of engine.ctx.get(inputRulesCtx)) {
    const { match, handler } = rule;
    const forBlock = match.source.startsWith('^');
    rule.handler = (state, ...matched) => ((forBlock && isWhole(state.selection)) || state.selection.node ? null : handler(state, ...matched));
  }
  // Milkdown makes every editor a plain text box.
  const { role } = attributes();
  if (role) view.dom.setAttribute('role', role);
  onselect(formatOf(engine.ctx, view.state), 'caret');

  return {
    /** For controls of their own (images, tables); everything else goes through the calls below. */
    view,
    getMarkdown: engine.getMarkdown,
    /**
     * Whether the Markdown `text` with the caret after `at` characters can be edited here from now on
     * and nobody notices: a letter typed here says what it would have said there. Not after a space or
     * an Enter, which no document keeps, nor in what is half written (`**bo`, a list, a table, code).
     * It leaves that letter here: `setMarkdown` comes next.
     */
    keeps(text, at) {
      trying = true;
      try {
        engine.setMarkdown(text);
        this.place({ text, at });
        if (view.state.selection.$from.depth !== 1) return false;
        view.dispatch(view.state.tr.insertText('x'));
        // Blank lines more than one are one between blocks that are written anew.
        const said = (markdown) => markdown.replace(/\n{3,}/g, '\n\n');
        return said(engine.getMarkdown()) === said(`${text.slice(0, at)}x${text.slice(at)}`);
      } finally {
        trying = false;
      }
    },
    /** Take in what the browser typed already: ProseMirror hears of it a moment later. */
    settle() {
      view.domObserver?.forceFlush();
      view.domObserver?.flush();
    },
    setMarkdown: engine.setMarkdown,
    destroy() {
      root.removeEventListener('dragstart', ondragstart);
      return engine.destroy();
    },
    /**
     * Put the caret at the 'end', where it is ('here'), after `at` characters of the Markdown `text`, or at a point of the window.
     * @param {'end' | 'here' | { text: string, at: number } | { point: { left: number, top: number } }} where
     */
    place(where) {
      if (where === 'end') toEnd();
      else if (typeof where === 'object') {
        const at = where.point ? (view.posAtCoords(where.point)?.pos ?? null) : placeOf(where);
        if (at === null) toEnd();
        else view.dispatch(view.state.tr.setSelection(Selection.near(view.state.doc.resolve(at))));
      }
    },
    /** Focus with the caret there: see `place`. */
    focus(where = 'end') {
      this.place(where);
      view.focus();
    },
    /** Type `text` with the keys: Enter goes on with a list, and `# ` begins a heading. */
    type(text) {
      for (const letter of text) {
        if (letter === '\n') {
          const enter = new KeyboardEvent('keydown', { key: 'Enter', cancelable: true });
          view.someProp('handleKeyDown', (handle) => handle(view, enter));
          continue;
        }
        const { from, to } = view.state.selection;
        const tr = () => view.state.tr.insertText(letter, from, to);
        if (!view.someProp('handleTextInput', (handle) => handle(view, from, to, letter, tr))) view.dispatch(tr().scrollIntoView());
      }
    },
    /** Paste `text`, which is Markdown. */
    paste: pasteMarkdown,
    /**
     * Go on after the Markdown `text`, which can end in what no document keeps by itself, a space or an
     * Enter: it is read with a letter after it, and that letter is taken out again.
     */
    goOnAfter(text) {
      engine.setMarkdown(`${text}x`);
      toEnd();
      const { from, $from } = view.state.selection;
      if ($from.nodeBefore?.text?.endsWith('x')) view.dispatch(view.state.tr.delete(from - 1, from).setMeta('addToHistory', false));
      else engine.setMarkdown(text);
    },
    /** Insert text at the caret as it is: one undo step. */
    insertText(text) {
      const { tr, selection } = view.state;
      const { parent } = selection.$from;
      // One cell, caption or code block stays one; `expressible` sees to the line ends.
      const whole = parent.type.spec.code || isWhole(selection);
      (whole ? [text] : text.split('\n')).forEach((line, i) => {
        if (i) tr.split(tr.selection.from);
        if (line) tr.insertText(line);
      });
      view.dispatch(tr.scrollIntoView());
    },
    run(action, payload) {
      const command = COMMANDS[action];
      view.focus();
      if (action === 'table' && isInTable(view.state)) {
        // The new table goes after this one, not into it or in its place.
        const { tableStart, table } = selectedRect(view.state);
        view.dispatch(view.state.tr.setSelection(Selection.near(view.state.doc.resolve(tableStart + table.content.size), -1)));
      }
      if (action === 'numbers' && numberTasks(view.state, view.dispatch)) return;
      if (typeof command === 'function') command(view.state, view.dispatch, payload);
      else engine.run(command[0], payload ?? command[1]);
    },
    /**
     * Put files into the text, `{ id, name, isImage }`, at the selection or in a place that was held
     * for them; after the text if nobody has been in it.
     * @param {object} [place] from `holdPlace`
     */
    insertFiles(items, place, focus = true) {
      const at = heldPlace(view, place);
      if (at === null && !entered && view.state.selection.eq(Selection.atStart(view.state.doc))) toEnd();
      const list = items.map(({ id, name, isImage }) => ({ ref: id, src: contentUrl(id), name: labelFor(name), isImage }));
      (at === null ? insertFiles(list) : insertFilesAt(list, at))(view.state, view.dispatch);
      if (focus) view.focus();
    },
    /** Show where files over this point of the window would go; null: no longer. */
    aim: (point) => drops.aim(view, point),
    /** Keep that place for files that are not in the text yet: for `insertFiles`. */
    holdPlace: (point) => holdPlace(view, point),
    /** Whether something is dragged from this text. */
    get isDragging() {
      return !!view.dragging;
    },
    /** Take a file out of the text, wherever it is named. */
    removeFile: (id) => removeFile(id)(view.state, view.dispatch),
    /** Select the block of a file and bring it into view. */
    showFile(id) {
      let found = null;
      view.state.doc.descendants((node, pos) => void (found ??= node.attrs.ref === id || fileIdIn(node.attrs.src) === id ? pos : null));
      if (found === null) return;
      view.dispatch(view.state.tr.setSelection(NodeSelection.create(view.state.doc, found)).scrollIntoView());
      view.focus();
    },
    /** Where the selected picture or file is on the screen, with the room it stands in; null if none is selected. */
    blockRect() {
      const at = arrangedAt(view.state);
      const dom = at && view.nodeDOM(at.pos);
      if (!dom) return null;
      const around = dom.closest('.md-column, .ProseMirror');
      const style = getComputedStyle(around);
      const room = around.clientWidth - parseFloat(style.paddingLeft || 0) - parseFloat(style.paddingRight || 0);
      return { box: dom.getBoundingClientRect(), room };
    },
    /** The width for the selected picture that shows it neither blown up nor small. */
    fittingWidth() {
      const at = arrangedAt(view.state);
      const natural = at && view.nodeDOM(at.pos)?.querySelector?.('img')?.naturalWidth;
      return natural ? widthFor(natural, this.blockRect().room) : 100;
    },
    /** Link the selection, or the link at the caret; an empty address removes the link. */
    setLink(href) {
      engine.run(href ? setLinkCommand : removeLinkCommand, { href, text: href.replace(/^mailto:/, '') });
      view.focus();
    },
    /** The text before the caret in its paragraph, or null where nothing can be picked. */
    textBeforeCaret() {
      const { empty, $from } = view.state.selection;
      if (!empty || $from.parent.type.spec.code || $from.marks().some((m) => ['inlineCode', 'raw_html'].includes(m.type.name))) return null;
      // An escaped `@` reads as a character no mention starts with.
      let text = '';
      $from.parent.nodesBetween(0, $from.parentOffset, (node, pos) => {
        const escaped = node.marks.some((m) => m.type.name === 'escaped_at');
        text += node.isText ? (escaped ? node.text.replaceAll('@', '\\') : node.text).slice(0, $from.parentOffset - pos) : '\n';
      });
      return text;
    },
    /** Replace the `length` characters before the caret, and leave the caret after `text`, a link with `href`, and a space. */
    replaceBeforeCaret(length, { text, href } = { text: '' }) {
      const { from, $from } = view.state.selection;
      const { schema, tr } = view.state;
      const next = $from.nodeAfter?.text ?? '';
      // Bold or italic as the words around it.
      const marks = $from.marks().filter((m) => m.type.name !== 'link');
      const linked = href ? schema.marks.link.create({ href }).addToSet(marks) : marks;
      // A title mentions nobody.
      const put = (href ? text.split(/(@)/) : [text]).filter(Boolean).map((t) => schema.text(t, href && t === '@' ? schema.marks.escaped_at.create().addToSet(linked) : linked));
      if (!/^[\s.,;:!?)\]}'"]/.test(next)) put.push(schema.text(' ', marks));
      if (text) tr.replaceWith(from - length, from, put);
      else tr.delete(from - length, from);
      view.dispatch(tr.setMeta(PICKED, true).scrollIntoView());
      view.focus();
    },
    /** Where the caret is in the text, and what follows it there. */
    get caret() {
      const { $from } = view.state.selection;
      return { at: $from.pos, after: $from.nodeAfter?.text?.slice(0, 2) ?? '' };
    },
    caretRect: () => view.coordsAtPos(view.state.selection.from),
    refreshLooks: () => view.dispatch(view.state.tr.setMeta(looks, true)),
    refreshAttributes: () => view.setProps({}),
    get focused() {
      return view.hasFocus();
    },
  };
}
