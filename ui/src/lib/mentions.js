// @mentions in Markdown. They are stored as plain text ("@ada") so the
// Markdown stays portable; the server notifies mentioned people who can see
// the project. Here we find them, turn resolved ones into chips in rendered
// HTML, and spot the one being typed for autocomplete.

// A mention starts at a boundary (not inside a word, e-mail address or path).
const MENTION = /(^|[^\w@.\\/-])@([A-Za-z0-9][A-Za-z0-9._-]*)/g;
const trimTail = (name) => name.replace(/[._-]+$/, '');

/** Lowercased usernames mentioned in `source`, outside code (deduplicated, sorted). */
export function mentionNames(source) {
  if (!source || !source.includes('@')) return [];
  const names = new Set();
  let fence = null;
  for (const line of String(source).split('\n')) {
    const marker = /^ {0,3}(`{3,}|~{3,})/.exec(line)?.[1];
    if (fence) {
      if (marker && marker[0] === fence[0]) fence = null;
      continue;
    }
    if (marker) {
      fence = marker;
      continue;
    }
    if (/^( {4}|\t)/.test(line)) continue;
    const text = line.replace(/(`+)[\s\S]*?\1/g, ' ');
    for (const m of text.matchAll(MENTION)) {
      const name = trimTail(m[2]);
      if (name.length >= 2) names.add(name.toLowerCase());
    }
  }
  return [...names].sort();
}

/**
 * Replace resolved mentions in rendered (already sanitised) HTML with chips.
 * Text inside links and code is left alone. `lookup(name)` returns the user
 * for a lowercased username, or nothing (not mentionable: plain text).
 * @param {DocumentFragment|Element} root
 * @param {(name: string) => any} lookup
 */
export function linkMentions(root, lookup) {
  const doc = root.ownerDocument ?? /** @type {Document} */ (root);
  const walker = doc.createTreeWalker(root, 4 /* NodeFilter.SHOW_TEXT */);
  const nodes = [];
  for (let n = walker.nextNode(); n; n = walker.nextNode()) {
    if (n.nodeValue?.includes('@') && !n.parentElement?.closest('a, code, pre')) nodes.push(n);
  }
  for (const node of nodes) {
    const text = node.nodeValue;
    const frag = doc.createDocumentFragment();
    let last = 0;
    let changed = false;
    for (const m of text.matchAll(MENTION)) {
      const name = trimTail(m[2]);
      const user = name.length >= 2 ? lookup(name.toLowerCase()) : null;
      if (!user) continue;
      const at = m.index + m[1].length;
      frag.append(text.slice(last, at));
      const chip = doc.createElement('span');
      chip.className = 'mention';
      chip.textContent = `@${name}`;
      chip.title = user.display_name && user.display_name !== user.username ? `${user.display_name} (@${user.username})` : `@${user.username}`;
      frag.append(chip);
      last = at + 1 + name.length;
      changed = true;
    }
    if (!changed) continue;
    frag.append(text.slice(last));
    node.replaceWith(frag);
  }
}

/**
 * The mention being typed just before the caret: `{ start, query }` where
 * `start` is the index of the `@`, or null.
 */
export function mentionAtCaret(value, caret) {
  const before = value.slice(0, caret);
  const m = /(^|[^\w@.\\/`-])@([A-Za-z0-9._-]{0,40})$/.exec(before);
  if (!m) return null;
  return { start: m.index + m[1].length, query: m[2] };
}

/** Insert `@username ` for the mention being typed; returns the new value and caret. */
export function insertMention(value, { start, query }, username) {
  const end = start + 1 + query.length;
  const rest = value.slice(end);
  const insert = `@${username}${/^\s/.test(rest) ? '' : ' '}`;
  return { value: value.slice(0, start) + insert + rest, caret: start + insert.length + (/^\s/.test(rest) ? 1 : 0) };
}
