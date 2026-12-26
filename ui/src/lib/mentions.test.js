// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { insertMention, mentionAtCaret, mentionNames } from './mentions.js';
import { renderMarkdown } from './markdown.js';
// The vectors the server parser tests too (src/notifications/mentions.rs).
import shared from '../../../crates/oxidocket/tests/fixtures/mentions.json';

const ada = { id: '1', username: 'ada', display_name: 'Ada Lovelace' };
const lookup = (name) => ({ ada }[name]);
const dom = (md) => {
  const t = document.createElement('template');
  t.innerHTML = renderMarkdown(md, { mentions: lookup });
  return t.content;
};

describe('shared mention vectors', () => {
  for (const { markdown, mentions } of shared.cases) {
    it(`agrees with the server on ${JSON.stringify(markdown)}`, () => {
      expect(mentionNames(markdown)).toEqual(mentions);
      // And exactly those become chips when everyone resolves.
      const t = document.createElement('template');
      t.innerHTML = renderMarkdown(markdown, { mentions: (name) => ({ username: name, display_name: name }) });
      const chips = [...t.content.querySelectorAll('.mention')].map((c) => c.textContent.slice(1).toLowerCase());
      expect([...new Set(chips)].sort()).toEqual(mentions);
      expect(t.content.textContent).not.toContain('\uE000');
    });
  }
});

describe('mentionNames', () => {
  it('finds mentions outside code, like the server', () => {
    expect(mentionNames('hi @Ada and @bob.smith, see @ada.')).toEqual(['ada', 'bob.smith']);
    expect(mentionNames('mail ana@example.com, `@code`, a/@path')).toEqual([]);
    expect(mentionNames('```\n@fenced\n```\n    @indented\n@real')).toEqual(['real']);
    expect(mentionNames('@a')).toEqual([]);
    expect(mentionNames(null)).toEqual([]);
  });
});

describe('rendering mentions', () => {
  it('turns resolvable mentions into chips and leaves the rest as text', () => {
    const d = dom('Thanks @Ada and @ghost!');
    const chips = d.querySelectorAll('.mention');
    expect(chips).toHaveLength(1);
    expect(chips[0].textContent).toBe('@Ada');
    expect(chips[0].getAttribute('title')).toBe('Ada Lovelace (@ada)');
    expect(d.textContent.trim()).toBe('Thanks @Ada and @ghost!');
  });

  it('never links inside code, counts link text, and stays escaped', () => {
    const d = dom('`@ada` [@ada](https://x.test) <b>@ada</b>');
    expect(d.querySelectorAll('.mention')).toHaveLength(2);
    expect(d.querySelector('a .mention')).not.toBeNull();
    expect(d.querySelector('b')).toBeNull();
    expect(d.querySelector('code').textContent).toBe('@ada');
  });

  it('uses display names only as text, never as markup', () => {
    const evil = { username: 'ada', display_name: '<img src=x onerror=alert(1)>' };
    const t = document.createElement('template');
    t.innerHTML = renderMarkdown('@ada', { mentions: () => evil });
    expect(t.content.querySelector('img')).toBeNull();
    expect(t.content.querySelector('.mention').title).toContain('<img');
  });

  it.each([
    ['> ```\n> \\@ada\n> ```', 'pre'],
    ['> ~~~js\n> \\@ada\n> ~~~', 'pre'],
    ['> - ```\n>   \\@ada\n>   ```', 'pre'],
    ['>     \\@ada', 'pre'],
    ['- a\n\n      \\@ada', 'pre'],
    ['`a\n\\@ada`', 'code'],
    ['> `\\@ada`', 'code'],
  ])('leaves a backslash in code where it is: %j', (md, code) => {
    const t = document.createElement('template');
    t.innerHTML = renderMarkdown(md, { mentions: (name) => ({ username: name }) });
    expect(t.content.querySelector(code).textContent).toContain('\\@ada');
  });

  it.each(['\\@ada', '> \\@ada', '**\\@ada**', '| a |\n|---|\n| \\@ada |', '[x \\@ada](/p)', ':::figure\n![a](/a.png)\n\n\\@ada\n:::', '`` ` `` \\@ada'])('makes no chip of an escaped mention: %j', (md) => {
    const t = document.createElement('template');
    t.innerHTML = renderMarkdown(md, { mentions: (name) => ({ username: name }) });
    expect(t.content.querySelector('.mention')).toBeNull();
    expect(t.content.textContent).toMatch(/(^|[^\\\uE000])@ada/);
  });

  it('keeps an escaped @ in an address', () => {
    expect(renderMarkdown('[p](https://x.io/\\@ada)', { mentions: (name) => ({ username: name }) })).toContain('href="https://x.io/@ada"');
  });

  it('is unchanged without a resolver', () => {
    expect(renderMarkdown('@ada')).toBe('<p>@ada</p>\n');
  });
});

describe('typing a mention', () => {
  it('finds the mention before the caret', () => {
    expect(mentionAtCaret('hello @ad', 9)).toEqual({ start: 6, query: 'ad' });
    expect(mentionAtCaret('@', 1)).toEqual({ start: 0, query: '' });
    expect(mentionAtCaret('mail a@b', 8)).toBeNull();
    expect(mentionAtCaret('hello @ad and more', 18)).toBeNull();
  });

  it('inserts the username with a following space', () => {
    expect(insertMention('hi @ad', { start: 3, query: 'ad' }, 'ada')).toEqual({ value: 'hi @ada ', caret: 8 });
    expect(insertMention('hi @ad there', { start: 3, query: 'ad' }, 'ada')).toEqual({ value: 'hi @ada there', caret: 8 });
  });
});

describe('inserting a mention before punctuation', () => {
  it('adds no space before punctuation, one before words or the end', () => {
    expect(insertMention('Thanks @gr?', { start: 7, query: 'gr' }, 'grace')).toEqual({ value: 'Thanks @grace?', caret: 13 });
    expect(insertMention('Ping @gr, please', { start: 5, query: 'gr' }, 'grace').value).toBe('Ping @grace, please');
    expect(insertMention('Ping @gr', { start: 5, query: 'gr' }, 'grace')).toEqual({ value: 'Ping @grace ', caret: 12 });
  });
});
