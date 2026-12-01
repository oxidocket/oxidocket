// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { insertMention, mentionAtCaret, mentionNames } from './mentions.js';
import { renderMarkdown } from './markdown.js';

const ada = { id: '1', username: 'ada', display_name: 'Ada Lovelace' };
const lookup = (name) => ({ ada }[name]);
const dom = (md) => {
  const t = document.createElement('template');
  t.innerHTML = renderMarkdown(md, { mentions: lookup });
  return t.content;
};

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

  it('never links inside code or links, and stays escaped', () => {
    const d = dom('`@ada` [@ada](https://x.test) <b>@ada</b>');
    expect(d.querySelectorAll('.mention')).toHaveLength(1);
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
