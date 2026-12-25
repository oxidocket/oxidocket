// SPDX-License-Identifier: MPL-2.0

// The rich editor without its looks: Milkdown set up for our Markdown.
// RichEditor.svelte loads this on demand; nothing else should import it
// statically, or it ends up in the main bundle.
import {
  Editor,
  commandsCtx,
  defaultValueCtx,
  documentSerializerCtx,
  editorViewCtx,
  editorViewOptionsCtx,
  markdownSourceKey,
  parserCtx,
  preserveSourceCtx,
  remarkStringifyOptionsCtx,
  rootCtx,
  serializerCtx,
  sourceParserCtx,
} from '@milkdown/core';
import { history } from '@milkdown/plugin-history';
import * as commonmark from '@milkdown/preset-commonmark';
import * as gfm from '@milkdown/preset-gfm';
import { EditorState } from '@milkdown/prose/state';
import { keepLines } from './keepLines.js';
import { oxidocketMarkdown } from './remarkOxidocket.js';
import { nodesAndMarks, without } from './schema.js';

/** Milkdown's plugins that we use, in place of its presets. */
function plugins(markdown) {
  return [
    ...nodesAndMarks,
    ...commonmark.commands,
    ...gfm.commands,
    ...commonmark.inputRules,
    ...commonmark.markInputRules,
    ...gfm.inputRules,
    ...gfm.markInputRules,
    ...commonmark.keymap,
    ...gfm.keymap,
    ...gfm.pasteRules,
    ...without(commonmark.plugins, commonmark.remarkHtmlTransformer, commonmark.remarkPreserveEmptyLinePlugin, commonmark.syncHeadingIdPlugin),
    ...without(gfm.plugins, gfm.remarkGFMPlugin),
    ...markdown.plugin,
    ...history,
  ];
}

/**
 * Create an editor in `root`.
 * @param {{ root: HTMLElement|null, value: string, view?: object, extend?: any[] }} options
 *   `view`: ProseMirror view props. `extend`: more Milkdown plugins.
 */
export async function createEngine({ root, value, view: viewProps = {}, extend = [] }) {
  const markdown = oxidocketMarkdown();
  const editor = Editor.make().config((ctx) => {
    ctx.set(rootCtx, root);
    ctx.set(defaultValueCtx, value);
    ctx.set(preserveSourceCtx, true);
    ctx.update(editorViewOptionsCtx, (prev) => ({ ...prev, ...viewProps }));
    ctx.update(remarkStringifyOptionsCtx, (prev) => ({
      ...prev,
      bullet: '-',
      rule: '-',
      handlers: { ...prev.handlers, text: markdown.text(prev.handlers.text) },
    }));
  });
  await editor.use(plugins(markdown)).use(extend).create();

  const { ctx } = editor;
  const view = ctx.get(editorViewCtx);

  /** How the serializer writes each line of the source, by block (null: not line for line). */
  function spellings(source, from, to) {
    const lines = source.source.split('\n');
    const out = Array(to - from).fill(null);
    const starts = [];
    let offset = 0;
    for (const line of lines) {
      starts.push(offset);
      offset += line.length + 1;
    }
    let line = 0;
    source.blocks?.forEach((block, i) => {
      if (!block) return;
      while (line + 1 < starts.length && starts[line + 1] <= block.from) line++;
      const count = source.source.slice(block.from, block.to).split('\n').length;
      if (line >= to || line + count <= from) return;
      const written = ctx.get(serializerCtx)(source.doc.type.create(null, source.doc.child(i))).trimEnd().split('\n');
      if (written.length === count) written.forEach((text, n) => line + n >= from && line + n < to && (out[line + n - from] = text));
    });
    return out;
  }

  let last = { doc: null, text: '' };

  /** The document as Markdown: text nobody touched comes back byte for byte. */
  function getMarkdown() {
    const { state } = view;
    if (state.doc === last.doc) return last.text;
    const sources = markdownSourceKey.getState(state);
    const source = sources?.current;
    let text = ctx.get(documentSerializerCtx)(state.doc, sources);
    if (source && text !== source.source) {
      if (!source.source.endsWith('\n')) text = text.replace(/\n+$/, '');
      const kept = keepLines(source.source, text, (from, to) => spellings(source, from, to));
      const parse = ctx.get(parserCtx);
      if (kept !== text && parse(kept).eq(parse(text))) text = kept;
    }
    last = { doc: state.doc, text };
    return text;
  }

  /** Show another text, as if the editor had just opened with it (no undo back into the old one). */
  function setMarkdown(text) {
    const { doc } = ctx.get(sourceParserCtx)(text);
    view.updateState(EditorState.create({ doc, plugins: view.state.plugins }));
    last = { doc: view.state.doc, text };
  }

  return {
    ctx,
    view,
    getMarkdown,
    setMarkdown,
    /** Run a Milkdown command. */
    run: (command, payload) => ctx.get(commandsCtx).call(command.key, payload),
    destroy: () => editor.destroy(),
  };
}
