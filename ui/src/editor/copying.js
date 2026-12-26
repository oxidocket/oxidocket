// SPDX-License-Identifier: MPL-2.0

// What leaves the rich editor by the clipboard. A file that is not uploaded
// has only an id of this tab, which means nothing anywhere else.
import { Fragment, Slice } from '@milkdown/prose/model';
import { fileIdIn } from '../lib/attachments.js';

/**
 * `slice` with the names of such files in their place, or `slice` itself.
 * @param {Slice} slice
 * @param {(id: string) => string} missing the name of a file that is not uploaded, else ''
 */
export function namedFiles(slice, missing) {
  let found = false;
  const nameOf = (address) => {
    const id = fileIdIn(address);
    return id ? missing(id) : '';
  };
  const one = (node) => {
    const { schema } = node.type;
    if (node.isText) {
      const link = node.marks.find((m) => m.type.name === 'link' && nameOf(m.attrs.href));
      if (link) found = true;
      return link ? node.mark(link.removeFromSet(node.marks)) : node;
    }
    const name = node.attrs.ref ? missing(node.attrs.ref) : nameOf(node.attrs.src);
    if (!name) return node.content.size ? node.copy(all(node.content)) : node;
    found = true;
    if (node.isInline) return schema.text(name);
    // A caption stays with the name.
    const parts = node.isTextblock && node.content.size ? [schema.text(`${name}: `), ...node.content.content.map(one)] : [schema.text(name)];
    return schema.nodes.paragraph.create(null, Fragment.from(parts));
  };
  const all = (fragment) => Fragment.from(fragment.content.map(one));
  const named = new Slice(all(slice.content), slice.openStart, slice.openEnd);
  return found ? named : slice;
}
