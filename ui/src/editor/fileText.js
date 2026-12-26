// SPDX-License-Identifier: MPL-2.0

// Files as people would write them in Markdown, for the source mode.
import { contentUrl } from '../lib/attachments.js';
import { writeBlock } from '../lib/layoutBlocks.js';

/** A line in a list, a quote, a table or code: a block would end it. */
const WITHIN = /^(?: {0,3}(?:[-*+>|]|\d{1,9}[.)])| {4}|\t)|^ {2,}\S/;

/**
 * The text that puts `files` between `before` and `after`: each in a block of
 * its own, or in a list or table in the line.
 * @param {Array<{ id: string, name: string, isImage: boolean }>} files
 */
export function filesAsText(files, before, after) {
  const line = before.slice(before.lastIndexOf('\n') + 1);
  const name = (file) => file.name.replace(/\s+/g, ' ').trim() || 'File';
  const image = ({ id }) => `![](${contentUrl(id)})`;
  if (WITHIN.test(line)) {
    const parts = files.map((f) => (f.isImage ? image(f) : `[${name(f).replace(/[\\[\]|]/g, '\\$&')}](${contentUrl(f.id)})`));
    return (/\S$/.test(line) ? ' ' : '') + parts.join(' ');
  }
  const blocks = files.map((f) => (f.isImage ? image(f) : writeBlock({ kind: 'file', label: name(f), attrs: { ref: f.id } })));
  // One empty line between a block and the text around it.
  const gap = (lineEnds) => '\n'.repeat(Math.max(0, 2 - lineEnds.length));
  return (before.trim() ? gap(/\n*$/.exec(before)[0]) : '') + blocks.join('\n\n') + (after.trim() ? gap(/^\n*/.exec(after)[0]) : '\n');
}
