// SPDX-License-Identifier: MPL-2.0

// Page links and issue keys in the rich editor show what they lead to, as in
// the reading view (lib/referenceChips.js), and beside a bare address the title
// that readers get for it. Every link says how to open it. Only decorations: the document, and with it the
// Markdown, never knows of them.
import { untrack } from 'svelte';
import { Plugin, PluginKey } from '@milkdown/prose/state';
import { Decoration, DecorationSet } from '@milkdown/prose/view';
import { keepPlace } from '../lib/keepPlace.js';
import { linkedAddresses } from '../lib/bareLinks.js';
import { el, issueInside, issueInWords, issueNow, pageIcon, pageInWords, refTitle, statusClass } from '../lib/referenceChips.js';
import { findIssueKeys, isAddressOf, issueInHref, pageInHref } from '../lib/references.js';
import { cleanTitle } from '../lib/text.js';
import { placeOf } from '../pages/cards.js';
import { issueRef, pageRef, showRefs } from '../state/references.svelte.js';
import { howToOpen } from './linkAddress.js';

/** @typedef {{ kind: 'issues'|'pages'|'links', id: string, link?: boolean, start: number, end: number, text?: string, title?: string, plain?: boolean, alone?: boolean }} Found
 *   `links`: those that lead to no page or issue of ours; `link`: it is an address, not a key; `title`: the tooltip its author wrote; `plain`: words only, no picture or code; `alone`: there is nothing else in the block */

/** What an address leads to. */
function leadsTo(href) {
  const page = pageInHref(href);
  const id = page ?? issueInHref(href);
  return { kind: page ? 'pages' : id ? 'issues' : 'links', id, link: true };
}

/** What a paragraph, heading or cell refers to, from its start. Nodes never change. @type {WeakMap<import('@milkdown/prose/model').Node, Found[]>} */
const readings = new WeakMap();
function readBlock(block) {
  let found = readings.get(block);
  if (found) return found;
  found = [];
  let link = null;
  block.forEach((node, start) => {
    const mark = node.marks.find((m) => m.type.name === 'link');
    const end = start + node.nodeSize;
    // One link can be several texts, some of them bold.
    if (link && mark && link.end === start && mark.eq(link.mark)) {
      link.end = end;
      link.text += node.text ?? '';
      link.plain &&= node.isText && !isCode(node);
    } else if (mark) {
      link = { mark, ...leadsTo(mark.attrs.href), title: mark.attrs.title, start, end, text: node.text ?? '', plain: node.isText && !isCode(node) };
      found.push(link);
    } else link = null;
    if (!node.isText || mark || isCode(node)) return;
    const addresses = [...linkedAddresses(node.text)];
    for (const { start: from, end: to } of addresses) {
      const text = node.text.slice(from, to);
      const leads = leadsTo(text);
      found.push({ ...leads, kind: isAddressOf(text, leads.id) ? leads.kind : 'links', start: start + from, end: start + to, text, plain: true });
    }
    let next = 0;
    for (const k of findIssueKeys(node.text)) {
      while (addresses[next]?.end <= k.start) next++;
      // A key in an address is part of that.
      if (!(addresses[next]?.start < k.end)) found.push({ kind: 'issues', id: k.key, start: start + k.start, end: start + k.end });
    }
  });
  const isBlank = (from, to) => !block.textBetween(from, to, '', '\uFFFC').trim();
  for (const f of found) f.alone = isBlank(0, f.start) && isBlank(f.end, block.content.size);
  readings.set(block, found);
  return found;
}
const isCode = (node) => node.marks.some((m) => ['inlineCode', 'raw_html'].includes(m.type.name));

/** All of them, where they are in the document. `bare`: where nothing stands beside a key or an address, as readers see it. */
function readDoc(doc) {
  const all = [];
  doc.descendants((node, pos, parent) => {
    if (!node.isTextblock) return true;
    const heading = node.type.name === 'heading';
    if (!node.type.spec.code) for (const f of readBlock(node)) all.push({ ...f, from: pos + 1 + f.start, to: pos + 1 + f.end, heading, bare: heading || !!parent.type.spec.tableRole });
    return false;
  });
  return all;
}

const beside = (at, key, make, side = 1) => Decoration.widget(at, make, { key, side, ignoreSelection: true, marks: [] });

function decorate(doc, all, typing) {
  const shown = [];
  for (const f of all) {
    if (f.kind === 'issues' && !f.link) {
      const issue = issueRef(f.id);
      if (!issue) continue;
      shown.push(Decoration.inline(f.from, f.to, { class: `ref ref-issue ${f.bare ? 'ref-bare' : 'ref-key'}`, title: issueInWords(issue) }));
      if (f.bare || f.from === typing) continue;
      shown.push(beside(f.to, `${f.id} ${issue.summary} ${issue.status.name}`, () => el('span', `ref ref-now ${statusClass(issue)}`, ' ', ...issueNow(issue))));
    } else {
      const card = f.kind === 'pages' ? pageRef(f.id) : null;
      const issue = f.kind === 'issues' ? issueRef(f.id) : null;
      const says = [f.title, card && pageInWords(card, placeOf), issue && issueInWords(issue), howToOpen()].filter(Boolean).join('\n');
      shown.push(Decoration.inline(f.from, f.to, { ...((card || issue) && { class: `ref ref-title ${card ? 'ref-page' : 'ref-issue'}` }), title: says }));
      if (!(card || issue) || !f.plain || f.heading) continue;
      if (card) shown.push(beside(f.from, `page ${f.id}`, pageIcon, -1));
      if (!f.alone || f.bare || f.from === typing || !isAddressOf(f.text, f.id)) continue;
      const title = card && refTitle(cleanTitle(card.title));
      if (card) shown.push(beside(f.to, `now ${title}`, () => el('span', 'ref ref-now ref-leads', ' ', title)));
      else shown.push(beside(f.to, `now ${f.id} ${issue.summary} ${issue.status.name}`, () => el('span', `ref ref-now ref-leads ${statusClass(issue)}`, ' ', ...issueInside(issue))));
    }
  }
  return DecorationSet.create(doc, shown);
}

/** Where what the caret touches starts, if any. */
const touched = (all, { empty, from }) => (empty ? (all.find((f) => f.from <= from && from <= f.to)?.from ?? null) : null);

const key = new PluginKey('REFERENCES');

/** The plugin, one for each editor. */
export const referenceChips = () =>
  new Plugin({
    key,
    state: {
      init: (_, { doc }) => {
        const all = readDoc(doc);
        return { all, typing: null, set: decorate(doc, all, null) };
      },
      apply(tr, was) {
        const all = tr.docChanged ? readDoc(tr.doc) : was.all;
        // Nothing pops up beside the word you are writing, until you leave it.
        const at = touched(all, tr.selection);
        const typing = tr.docChanged || was.typing === at ? at : null;
        if (all === was.all && typing === was.typing && !tr.getMeta(key)) return was;
        return { all, typing, set: untrack(() => decorate(tr.doc, all, typing)) };
      },
    },
    props: { decorations: (state) => key.getState(state).set },
    view(view) {
      let all = $state.raw(key.getState(view.state).all);
      const names = $derived([...new Set(all.map((f) => `${f.kind} ${f.id}`))].sort().join('\n'));
      const stop = $effect.root(() => {
        $effect(() => {
          void names;
          const ids = (kind) => new Set(untrack(() => all).filter((f) => f.kind === kind).map((f) => f.id));
          const refs = { issues: ids('issues'), pages: ids('pages') };
          if (refs.issues.size || refs.pages.size) return showRefs(refs);
        });
        let was = null;
        $effect(() => {
          void names;
          const now = JSON.stringify(untrack(() => all).filter((f) => f.kind !== 'links').map((f) => (f.kind === 'issues' ? issueRef(f.id) : pageRef(f.id))));
          if (now === was) return;
          was = now;
          untrack(() => keepPlace(view.dom, () => view.dispatch(view.state.tr.setMeta(key, true))));
        });
      });
      return {
        update: (v) => (all = key.getState(v.state).all),
        destroy: stop,
      };
    },
  });
