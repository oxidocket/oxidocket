// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

// Whatever a text says, no address in what is shown leads away from here,
// unless it is a link that names the host it goes to. Checked on the DOM that
// people get, of the reading view and of the editor, for random addresses in
// every place that takes one.
import { afterAll, beforeAll, expect, it } from 'vitest';
import { random } from '../editor/randomEdits.js';
import { mountRich } from '../editor/rich.js';
import { fakeLayout } from '../editor/testing.js';
import { renderMarkdown } from './markdown.js';

// ADDRESSES=200000 ADDRESSES_FROM=1000000 looks further.
const COUNT = Number(process.env.ADDRESSES ?? 4000);
const FROM = Number(process.env.ADDRESSES_FROM ?? 0);

/** Characters that a browser, a parser or we might drop, turn or take for another. */
const HIDDEN = ['\t', '\n', '\r', '\0', '\x01', '\x0b', '\x0c', '\x1f', ' ', '\x7f', '\x85', '\xa0', '\xad', '\u034f', '\u061c', '\u115f', '\u180e', '\u200b', '\u200c', '\u200d', '\u200e', '\u200f', '\u2028', '\u2029', '\u202a', '\u202b', '\u202c', '\u202d', '\u202e', '\u2060', '\u2061', '\u2066', '\u2067', '\u2068', '\u2069', '\u206a', '\u3000', '\ufe0f', '\ufeff', '\ufff9', '\ufffd', '\u{e0001}', '\u{e0020}'];
const SLASHES = ['/', '/', '\\', '\uff0f', '\u2044', '\u2215', '%2f', '%5c', ''];
const STARTS = ['', '', '', 'https:', 'http:', 'https://', 'HTTPS:', 'javascript:', 'data:', 'mailto:', 'ftp:', 'blob:', '.', '..', '#', '?', 'x'];
const USERS = ['', '', '', 'good.test@', 'good.test:80@', 'a:b@', '@'];
const HOSTS = ['evil.test', 'evil.test', 'evil\u3002test', 'EVIL.test', 'evil.test:8443', '[::1]', '127.1'];
const NAMES = { '\t': 'Tab', '\n': 'NewLine', '/': 'sol', '\\': 'bsol', ':': 'colon', '@': 'commat', '.': 'period', '\xa0': 'nbsp', '\xad': 'shy', '\u200b': 'ZeroWidthSpace', '\u200c': 'zwnj', '\u200d': 'zwj', '\u200e': 'lrm', '\u200f': 'rlm', '\u2060': 'NoBreak' };

function generate(pick) {
  const one = (list) => list[pick(list.length)];
  const hidden = () => (pick(3) ? '' : Array.from({ length: 1 + pick(2) }, () => one(HIDDEN)).join(''));
  // Half of them are close to another site: only what stands between their parts keeps them here, or not.
  const parts = pick(2)
    ? [hidden(), one(STARTS), hidden(), one(SLASHES), hidden(), one(SLASHES), hidden(), one(USERS), hidden(), one(HOSTS), '/x.png']
    : [hidden(), one(['', '', 'https:']), one(['/', '/', '\\']), one(HIDDEN), hidden(), one(['/', '/', '\\']), one(HOSTS), '/x.png'];
  /** How a character is written in Markdown: as it is, or as a reference of any kind. */
  const spell = (c) => {
    const code = c.codePointAt(0);
    const named = NAMES[c] ? `&${NAMES[c]};` : `&#${code};`;
    return [c, c, c, named, `&#${code};`, `&#0${code};`, `&#x${code.toString(16)};`, `&#X${code.toString(16).toUpperCase()};`, `&#${code}`, `&amp;#${code};`, `&#38;#${code};`, `&#x26;${named.slice(1)}`, `\\${c}`][pick(13)];
  };
  const plain = !pick(3);
  const address = [...parts.join('')].map((c) => (plain && !HIDDEN.includes(c) ? c : spell(c))).join('');
  const a = pick(3) ? address : `<${address}>`;
  const words = pick(2) ? 'x' : `x${spell(one(HIDDEN))}y`;
  const title = pick(3) ? '' : ` "${words}"`;
  const inline = one([`![${words}](${a}${title})`, `[${words}](${a}${title})`, `[![${words}](${a})](${a})`, `![${words}][r]\n\n[r]: ${a}${title}`, `[r]\n\n[r]: ${a}`, `<${address}>`, address, `![[${words}](${a})](/a.png)`]);
  const [first, ...more] = inline.split('\n\n');
  const holder = one([
    () => first,
    () => first,
    () => `:::figure\n${first}\n:::`,
    () => `:::figure{align=left width=50}\n![x](/a.png)\n${first}\n:::`,
    () => `::::columns\n:::column\n${first}\n:::\n:::column\n:::figure\n${first}\n:::\n:::\n::::`,
    () => `| h |\n|---|\n| ${first} |`,
    () => `:::table{sort=1}\n| ${first} |\n|---|\n| ${first} |\n| b |\n:::`,
    () => `> - ${first}`,
    () => `# **${first}**`,
    () => `::file[${words}]{ref=${a}}`,
  ])();
  return [holder, ...more].join('\n\n');
}

/** What is wrong with the addresses in `dom`: each that leads away and does not say so. */
function astray(dom, remoteImages) {
  const wrong = [];
  for (const el of dom.querySelectorAll('*')) {
    for (const { name, value } of el.attributes) {
      if (/^(?:srcset|action|formaction|poster|background|ping|xlink:href|data|style)$/.test(name) || /^on/.test(name)) wrong.push(el.outerHTML);
      if (name !== 'href' && name !== 'src') continue;
      let to;
      try {
        to = new URL(value, location.href);
      } catch {
        wrong.push(el.outerHTML);
        continue;
      }
      if (to.origin === location.origin && !to.username) continue;
      const named = /^(https?):\/\/([^/\\?#@\s]+)(?=[/?#]|$)/i.exec(value);
      const isSaid = named && !to.username && new URL(`${named[1]}://${named[2]}`).host === to.host;
      const isFine = el.tagName === 'A' ? isSaid || (to.protocol === 'mailto:' && /^mailto:/i.test(value)) : remoteImages && isSaid && to.protocol === 'https:';
      if (!isFine) wrong.push(el.outerHTML);
      // The link in place of an image: its last word is the host.
      else if (el.tagName === 'A' && el.querySelector(':scope > bdi') && !el.textContent.endsWith(`(${to.host})`)) wrong.push(el.outerHTML);
    }
  }
  return wrong;
}

const editors = [];
let remote = false;
beforeAll(async () => {
  fakeLayout();
  const root = document.body.appendChild(document.createElement('div'));
  editors.push(await mountRich({ root, value: '', attributes: () => ({}), remoteImages: () => remote, lookup: () => null, onkey: () => false, onselect: () => {}, onchange: () => {} }));
});
afterAll(() => editors.forEach((rich) => rich.destroy()));

it('shows no address that leads away without saying so', () => {
  const failed = [];
  let shown = 0;
  for (let seed = FROM; seed < FROM + COUNT && failed.length < 5; seed++) {
    const text = generate(random(seed));
    for (remote of [false, true]) {
      const template = document.createElement('template');
      template.innerHTML = renderMarkdown(text, { remoteImages: remote, mentions: seed % 2 ? () => null : undefined });
      editors[0].setMarkdown(text);
      for (const [where, dom] of Object.entries({ reading: template.content, editor: editors[0].view.dom })) {
        shown += dom.querySelectorAll('[href], [src]').length;
        const wrong = astray(dom, remote);
        if (wrong.length) failed.push({ seed, where, remote, text, wrong });
      }
    }
  }
  expect(failed).toEqual([]);
  // The generator is not so odd that nothing of it is an address.
  expect(shown).toBeGreaterThan(COUNT / 2);
}, 3_600_000);
