// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

import { flushSync, mount, tick, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { undoDepth } from '@milkdown/prose/history';
import { EditorView } from '@milkdown/prose/view';
import vectors from '../../../crates/oxidocket/tests/fixtures/markdown_blocks.json';
import RichEditor from './RichEditor.svelte';
import { rememberMode } from './mode.js';
import { fakeLayout } from './testing.js';
import { api } from '../lib/api.js';

vi.mock(import('../lib/api.js'), async (original) => {
  const actual = await original();
  return { ...actual, api: { ...actual.api, get: vi.fn(async () => [{ id: '1', username: 'grace', display_name: 'Grace' }]) } };
});

const paused = vi.hoisted(() => ({ on: false }));
vi.mock(import('../state/instance.svelte.js'), async (original) => ({ ...(await original()), writesPaused: () => paused.on }));

const broken = vi.hoisted(() => ({ on: false }));
/** What happens while a surface is made. */
const meanwhile = vi.hoisted(() => ({ run: () => {} }));
/** The rich surfaces that were made. */
const surfaces = vi.hoisted(() => []);
vi.mock(import('./rich.js'), async (original) => {
  const actual = await original();
  return {
    ...actual,
    async mountRich(...given) {
      if (broken.on) throw new Error('offline');
      const rich = await actual.mountRich(...given);
      vi.spyOn(rich, 'keeps');
      surfaces.push(rich);
      meanwhile.run();
      return rich;
    },
  };
});

let mounted;
beforeEach(() => {
  fakeLayout();
  const kept = new Map();
  vi.stubGlobal('localStorage', { getItem: (k) => kept.get(k) ?? null, setItem: (k, v) => kept.set(k, v) });
  Element.prototype.showPopover ??= () => {};
});
afterEach(async () => {
  if (mounted) await unmount(mounted.app);
  mounted = null;
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

/** Mount with a bound value; `writes` lists what the editor wrote. */
function show(value, more = {}) {
  const writes = [];
  let current = $state(value);
  const app = mount(RichEditor, {
    target: document.body,
    props: {
      label: 'Description',
      get value() {
        return current;
      },
      set value(v) {
        writes.push(v);
        current = v;
      },
      ...more,
    },
  });
  mounted = { app };
  flushSync();
  return { app, writes, set: (v) => ((current = v), flushSync()), get value() { return current; } };
}
const surface = () => document.querySelector('.rich:not([hidden]) .ProseMirror');
const ready = () => vi.waitFor(() => (surface() ? surface() : Promise.reject(new Error('not ready'))), { timeout: 4000 });
const press = (el, key, more = {}) => el.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...more }));
const pause = (ms) => new Promise((done) => setTimeout(done, ms));

describe('RichEditor', () => {
  it('writes nothing by itself, whatever the text', async () => {
    for (const { markdown } of vectors.cases.filter((c) => c.markdown)) {
      const at = show(markdown);
      await ready();
      at.app.flush();
      await unmount(mounted.app);
      mounted = null;
      expect(at.writes).toEqual([]);
      document.body.replaceChildren();
    }
  });

  it('loads the engine only when an empty field is turned to', async () => {
    show('');
    await pause(50);
    expect(surface()).toBeNull();
    document.querySelector('textarea').focus();
    await ready();
    expect(document.querySelector('textarea')).toBeNull();
    expect(document.activeElement).toBe(surface());
  });

  it('keeps what was typed before it was there', async () => {
    const at = show('Hello', { autofocus: true });
    const standIn = document.querySelector('[aria-busy]');
    expect(document.activeElement).toBe(standIn);
    press(standIn, '!');
    await ready();
    await pause(0);
    at.app.flush();
    expect(at.value).toBe('Hello!');
  });

  it('saves the latest text with ⌘/Ctrl+Enter and cancels with Esc', async () => {
    const onsave = vi.fn();
    const oncancel = vi.fn();
    const at = show('One', { onsave, oncancel });
    const text = await ready();
    at.app.focus();
    at.app.insertText(' two');
    press(text, 'Enter', { ctrlKey: true });
    expect(onsave).toHaveBeenCalledWith('One two');
    press(text, 'Escape');
    expect(oncancel).toHaveBeenCalledOnce();
  });

  it('a link in it opens with ⌘/Ctrl, or from its menu, in another tab', async () => {
    const open = vi.fn();
    vi.stubGlobal('open', open);
    show('[the guide](/p/k7m2qx9a)');
    await ready();
    mounted.app.focus();
    flushSync();
    document.querySelector('.editor [aria-label^="Link"]').click();
    flushSync();
    document.querySelector('[role=dialog] [aria-label="Open in a new tab"]').click();
    expect(open.mock.calls).toEqual([[`${location.origin}/p/k7m2qx9a`, '_blank', 'noopener,noreferrer']]);
  });

  describe('what stands at a place in the text follows it', () => {
    /** Everything in the text is now `top` pixels down. */
    const moveTo = (top) => {
      const rect = () => new DOMRect(0, top, 100, 20);
      for (const el of document.querySelectorAll('.md-file, .ProseMirror p')) el.getBoundingClientRect = rect;
      vi.spyOn(Range.prototype, 'getClientRects').mockImplementation(() => [rect()]);
    };
    const topOf = (selector) => parseFloat(document.querySelector(selector).style.top);
    beforeEach(() => vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(() => new DOMRect(0, 0, 800, 600)));
    afterEach(() => vi.restoreAllMocks());

    it.each(['scroll', 'load'])('the controls of a file, on %s', async (type) => {
      show('::file[r.pdf]{ref=0197f0a2-0000-4abc-8def-000000000001}');
      const text = await ready();
      // The bar of the editor ends where the text starts.
      document.querySelector('.editor [role=toolbar]').parentElement.getBoundingClientRect = () => new DOMRect(0, 0, 800, 0);
      moveTo(300);
      mounted.app.focus();
      await vi.waitFor(() => expect(document.querySelector('.block-bar')).not.toBeNull());
      const before = topOf('.block-bar');
      moveTo(200);
      (type === 'load' ? text.querySelector('.md-file') : document.querySelector('.rich')).dispatchEvent(new Event(type));
      flushSync();
      expect(topOf('.block-bar')).toBe(before - 100);
    });

    it('the suggestions, also while a word is composed: a phone composes every word', async () => {
      show('Hi', { project: 'OXI' });
      const text = await ready();
      mounted.app.focus();
      text.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
      mounted.app.insertText(' @gr');
      await vi.waitFor(() => expect(document.querySelector('.suggest')).not.toBeNull());
      text.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true }));
      await pause(50);
    });

    it('the page scrolls until the suggestions show', async () => {
      vi.stubGlobal('scrollBy', vi.fn());
      vi.stubGlobal('innerHeight', 604);
      show('Hi', { project: 'OXI' });
      await ready();
      moveTo(300);
      mounted.app.focus();
      mounted.app.insertText(' @gr');
      // The list ends at 600, and has a little air below it.
      await vi.waitFor(() => expect(scrollBy).toHaveBeenLastCalledWith({ top: 4, behavior: 'instant' }));
    });

    it('the suggestions, on scroll', async () => {
      show('Hi', { project: 'OXI' });
      await ready();
      moveTo(300);
      mounted.app.focus();
      mounted.app.insertText(' @gr');
      await vi.waitFor(() => expect(document.querySelector('.suggest')).not.toBeNull());
      const place = () => /top: ([\d.]+)px/.exec(document.querySelector('.suggest').getAttribute('style'))[1];
      const before = Number(place());
      moveTo(200);
      document.querySelector('.rich').dispatchEvent(new Event('scroll'));
      flushSync();
      expect(Number(place())).toBe(before - 100);
    });
  });

  it('takes a new value from outside, and does not write it back', async () => {
    const at = show('One');
    await ready();
    at.set('');
    expect(surface().textContent).toBe('');
    at.set('Two');
    expect(surface().textContent).toBe('Two');
    await pause(200);
    expect(at.writes).toEqual([]);
  });

  it('writes on the way out', async () => {
    const at = show('One');
    await ready();
    at.app.focus();
    at.app.insertText('!');
    await unmount(mounted.app);
    mounted = null;
    expect(at.value).toBe('One!');
  });

  it('switches to the source and back, and remembers it', async () => {
    const at = show('**One**');
    await ready();
    document.querySelector('[aria-label="Edit as Markdown"]').click();
    flushSync();
    expect(document.querySelector('textarea').value).toBe('**One**');
    expect(localStorage.getItem('oxidocket.editorMode')).toBe('source');
    document.querySelector('[aria-label="Edit as Markdown"]').click();
    await ready();
    expect(surface().querySelector('strong').textContent).toBe('One');
    expect(at.writes).toEqual([]);
  });

  it('keeps Windows line ends in the source', () => {
    rememberMode('source');
    const at = show('a\r\nb');
    const area = document.querySelector('textarea');
    area.value = 'a\nbc';
    area.dispatchEvent(new Event('input', { bubbles: true }));
    expect(at.value).toBe('a\r\nbc');
  });

  it('keeps the caret in what stays of the text', async () => {
    const at = show('secret more');
    const text = await ready();
    text.focus();
    const range = document.createRange();
    range.setStart(text.querySelector('p').firstChild, 9);
    getSelection().removeAllRanges();
    getSelection().addRange(range);
    document.dispatchEvent(new Event('selectionchange'));
    at.set('more');
    at.app.insertText?.('');
    expect([getSelection().anchorNode.textContent, getSelection().anchorOffset]).toEqual(['more', 2]);
  });
  it('keeps the focus for another text from outside, as after a comment was sent', async () => {
    const at = show('A comment');
    const text = await ready();
    text.focus();
    expect(document.activeElement).toBe(text);
    at.set('');
    expect(document.activeElement).toBe(text);
    expect(at.value).toBe('');
  });
  it('waits with a text from outside for the end of a word that is composed', async () => {
    const at = show('sent');
    const text = await ready();
    mounted.app.focus();
    text.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
    mounted.app.insertText('に');
    mounted.app.flush();
    at.set('に');
    expect(text.textContent).toBe('sentに');
    mounted.app.insertText('ほん');
    mounted.app.flush();
    expect(at.value).toBe('に');
    text.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true }));
    mounted.app.flush();
    expect([surface().textContent, at.value]).toEqual(['にほん', 'にほん']);
  });
  describe('the Markdown field', () => {
    /** As a browser: what `insertText` does can be undone, and a value from outside forgets that. */
    let undoable;
    let area;
    beforeEach(() => {
      rememberMode('source');
      undoable = [];
      document.execCommand = vi.fn((_, __, text) => {
        undoable.push([area.value.slice(area.selectionStart, area.selectionEnd), text]);
        area.setRangeText(text, area.selectionStart, area.selectionEnd, 'end');
        area.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText' }));
        return true;
      });
    });
    afterEach(() => void delete document.execCommand);
    const open = (value, more) => {
      const at = show(value, more);
      area = document.querySelector('textarea');
      const set = vi.fn();
      const { get, set: real } = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value');
      Object.defineProperty(area, 'value', { get, set: (v) => (set(v), real.call(area, v)), configurable: true });
      return { at, set };
    };
    const typed = (text) => {
      area.setRangeText(text, area.selectionStart, area.selectionEnd, 'end');
      area.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText' }));
      flushSync();
    };
    const option = () => vi.waitFor(() => (flushSync(), document.querySelector('[role=option]') ?? Promise.reject(new Error('no list'))));

    it('puts in who was picked so that it can be undone', async () => {
      const { at, set } = open('', { project: 'OXI' });
      area.focus();
      typed('hi  now');
      area.setSelectionRange(3, 3);
      typed('@gr');
      await option();
      press(area, 'Enter');
      flushSync();
      await pause(200);
      expect(at.value).toBe('hi @grace now');
      expect(undoable).toEqual([['@gr', '@grace']]);
      expect(set).not.toHaveBeenCalled();
      // The pick is no reason to suggest it again.
      expect(document.querySelector('[role=option]')).toBeNull();
    });
    /** Another field: the browser knows nothing of the old text. The caret stays in what is still there. */
    const isNew = (value, caret) => {
      const now = document.querySelector('textarea');
      expect(undoable).toEqual([]);
      expect(now).not.toBe(area);
      expect([now.value, now.selectionStart]).toEqual([value, caret]);
      expect(document.activeElement).toBe(now);
    };
    it('begins again for a text from outside, with the caret where it was', async () => {
      const { at } = open('secret more');
      area.focus();
      area.setSelectionRange(9, 9);
      at.set('more');
      await tick();
      isNew('more', 2);
    });
    it('begins again when a comment was sent and its text is gone already', async () => {
      const { at } = open('secret');
      area.focus();
      area.select();
      typed('');
      at.app.goOn('');
      await tick();
      flushSync();
      isNew('', 0);
    });
    it('begins again when someone starts over', async () => {
      const { at } = open('A draft of mine');
      area.focus();
      at.app.startFrom('A text');
      at.app.focus();
      await tick();
      await tick();
      flushSync();
      isNew('A text', 6);
    });
    it('begins again for a text too long to be typed, with the caret after it', async () => {
      const { at } = open('ab');
      area.focus();
      area.setSelectionRange(1, 1);
      const long = 'x\n'.repeat(600);
      at.app.insertText(long);
      await tick();
      isNew(`a${long}b`, long.length + 1);
      expect(at.value).toBe(`a${long}b`);
    });
    it('takes the focus into the new field, not into the one that goes', async () => {
      const { at } = open('A draft of mine');
      at.app.startFrom('A text');
      at.app.focus();
      await tick();
      await tick();
      isNew('A text', 6);
    });
    it('keeps the suggestions no higher than what can be seen', async () => {
      vi.stubGlobal('visualViewport', { offsetTop: 0, height: 200 });
      open('', { project: 'OXI' });
      area.focus();
      typed('@gr');
      const list = (await option()).closest('.suggest');
      await vi.waitFor(() => (flushSync(), expect(parseFloat(/max-height: ([\d.]+)px/.exec(list.getAttribute('style'))[1])).toBeLessThan(200)));
      vi.unstubAllGlobals();
    });
    it('waits with a text from outside for the end of a word that is composed, and keeps that word', async () => {
      const ondraft = vi.fn();
      const { at } = open('sent ', { ondraft });
      area.focus();
      area.setSelectionRange(5, 5);
      area.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
      typed('に');
      expect(at.value).toBe('sent に');
      at.set('に');
      await tick();
      expect(document.querySelector('textarea')).toBe(area);
      area.setSelectionRange(5, 6);
      typed('にほん');
      expect(at.value).toBe('に');
      area.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true }));
      await pause(80);
      flushSync();
      isNew('にほん', 3);
      expect(at.value).toBe('にほん');
      expect(ondraft).toHaveBeenLastCalledWith('にほん');
    });
    it('stays at its height on the screen when another text comes', async () => {
      const { at } = open('sent more');
      const scrollBy = vi.fn();
      document.documentElement.scrollBy = scrollBy;
      vi.spyOn(HTMLTextAreaElement.prototype, 'getBoundingClientRect').mockImplementation(function () {
        return new DOMRect(0, this === area ? 300 : 850, 500, 100);
      });
      area.focus();
      at.set('more');
      await pause(5);
      expect(scrollBy.mock.calls).toEqual([[{ top: 550, behavior: 'instant' }]]);
      vi.restoreAllMocks();
      delete document.documentElement.scrollBy;
    });
    it('waits no longer than the focus is there', async () => {
      const { at } = open('One');
      area.focus();
      area.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
      at.set('Two');
      area.blur();
      await pause(80);
      flushSync();
      expect(document.querySelector('textarea').value).toBe('Two');
      document.querySelector('button[aria-label="Edit as Markdown"]').click();
      expect((await ready()).textContent).toBe('Two');
    });
    it('takes back a paste that is too long to be typed, once, and never what was sent', async () => {
      const { at } = open('ab');
      area.focus();
      area.setSelectionRange(1, 2);
      const long = 'x\n'.repeat(600);
      at.app.insertText(long);
      await tick();
      const undo = () => press(document.activeElement, 'z', { metaKey: true });
      area = document.querySelector('textarea');
      typed('!');
      expect(undo()).toBe(true);
      expect(at.value).toBe(`a${long}!`);
      // The browser has taken back what was typed.
      area.setSelectionRange(area.selectionStart - 1, area.selectionStart);
      typed('');
      expect(undo()).toBe(false);
      await tick();
      expect(at.value).toBe('ab');
      const back = document.querySelector('textarea');
      expect([back.value, back.selectionStart, back.selectionEnd]).toEqual(['ab', 1, 2]);
      expect(undo()).toBe(true);
      at.app.insertText(long);
      await tick();
      at.app.goOn('');
      await tick();
      document.activeElement.value = `a${long}`;
      expect(undo()).toBe(true);
    });
    it('closes the suggestions of the text that goes, and keeps the line ends of the one that comes', async () => {
      const { at } = open('', { project: 'OXI' });
      area.focus();
      typed('@gr');
      await option();
      at.set('one\r\ntwo');
      await tick();
      flushSync();
      expect(document.querySelector('[role=option]')).toBeNull();
      area = document.querySelector('textarea');
      expect(area.value).toBe('one\ntwo');
      area.setSelectionRange(7, 7);
      typed('!');
      expect(at.value).toBe('one\r\ntwo!');
      at.set('');
      await tick();
      area = document.querySelector('textarea');
      typed('one\ntwo');
      expect(at.value).toBe('one\ntwo');
    });
    it('begins again when what was written is sent: undo does not bring that back', async () => {
      const { at } = open('A comment');
      area.focus();
      at.set('');
      expect(undoable).toEqual([]);
      expect(document.querySelector('textarea')).not.toBe(area);
      await vi.waitFor(() => expect(document.activeElement).toBe(document.querySelector('textarea')));
    });
    it('shows the suggestions where the caret is, and follows it', async () => {
      open('', { project: 'OXI' });
      area.focus();
      let top = 300;
      area.getBoundingClientRect = () => new DOMRect(20, top, 500, 100);
      typed('@gr');
      const list = (await option()).closest('.suggest');
      const spot = () => (flushSync(), /top: ([\d.]+)px/.exec(list.getAttribute('style'))?.[1]);
      const first = Number(spot());
      expect(first).toBeGreaterThanOrEqual(300);
      top = 340;
      area.dispatchEvent(new Event('scroll'));
      expect(Number(spot())).toBe(first + 40);
    });
    it('is a new field for a text from outside otherwise, with nothing to undo', () => {
      const { at } = open('One two');
      at.set('Another');
      expect(document.querySelector('textarea')).not.toBe(area);
      expect(document.querySelector('textarea').value).toBe('Another');
      expect(undoable).toEqual([]);
    });
    it('keeps the suggestions for someone who was away for a moment', async () => {
      open('', { project: 'OXI' });
      area.focus();
      area.blur();
      area.focus();
      typed('@gr');
      await pause(200);
      expect(await option()).not.toBeNull();
      area.blur();
      await pause(200);
      flushSync();
      expect(document.querySelector('[role=option]')).toBeNull();
    });
    it('suggests nothing when the caret comes to a name, or for undo', async () => {
      open('Ask @gr now @gr', { project: 'OXI' });
      area.focus();
      area.setSelectionRange(7, 7);
      area.dispatchEvent(new MouseEvent('click', { bubbles: true }));
      await pause(200);
      expect(document.querySelector('.suggest')).toBeNull();
      area.setSelectionRange(6, 6);
      area.dispatchEvent(new KeyboardEvent('keyup', { key: 'ArrowLeft', bubbles: true }));
      await pause(200);
      expect(document.querySelector('.suggest')).toBeNull();
      area.setSelectionRange(15, 15);
      area.dispatchEvent(new KeyboardEvent('keyup', { key: 'End', bubbles: true }));
      await pause(200);
      expect(document.querySelector('.suggest')).toBeNull();
      area.setRangeText('', 7, 11, 'end');
      area.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'historyUndo' }));
      await pause(250);
      expect(document.querySelector('.suggest')).toBeNull();
    });
  });

  it('suggests nothing in the rich text when the caret comes to a name, or for undo', async () => {
    show('Ask @gr', { project: 'OXI' });
    const text = await ready();
    mounted.app.focus();
    await pause(200);
    expect(document.querySelector('.suggest')).toBeNull();
    mounted.app.insertText('x');
    await vi.waitFor(() => expect(document.querySelector('.suggest')).not.toBeNull());
    press(text, 'Escape');
    mounted.app.insertText(' now');
    await pause(20);
    press(text, 'z', { ctrlKey: true });
    await pause(200);
    expect(document.querySelector('.suggest')).toBeNull();
  });

  it('suggests people and puts in who was picked', async () => {
    const at = show('', { project: 'ABC', autofocus: true });
    const text = await ready();
    expect(text.getAttribute('role')).toBe('combobox');
    at.app.insertText('hi @gr');
    await vi.waitFor(() => expect(document.querySelector('[role=option]')).not.toBeNull());
    flushSync();
    expect(text.getAttribute('aria-expanded')).toBe('true');
    expect(document.getElementById(text.getAttribute('aria-activedescendant'))?.textContent).toContain('Grace');
    press(text, 'Enter');
    at.app.flush();
    expect(at.value).toMatch(/^hi @grace/);
  });

  describe('links to pages', () => {
    const page = { id: 'p', short_id: 'k7m2qx9a', title: 'Install guide', project: { name: 'Ops' }, space: null, ancestors: [] };
    const found = { pages: [{ page, matched: 'title', snippet: null, score: 1 }], issues: [] };
    const viewed = { items: [], pages: [page], order: ['p'] };
    const option = () => vi.waitFor(() => (flushSync(), document.querySelector('[role=option]') ?? Promise.reject(new Error('no list'))));
    beforeEach(() => api.get.mockImplementation(async (path) => (path.startsWith('/references') ? { issues: [], pages: [] } : path.startsWith('/search/recent') ? viewed : path.startsWith('/search') ? found : [])));
    afterEach(() => api.get.mockImplementation(async () => [{ id: '1', username: 'grace', display_name: 'Grace' }]));

    const fromMenu = () => {
      [...document.querySelectorAll('.toolbar button')].at(-1).click();
      flushSync();
      [...document.querySelectorAll('[role=menuitem]')].find((b) => b.textContent.includes('Link to a page')).click();
    };

    it('are found after [[, in the editor', async () => {
      const at = show('', { autofocus: true });
      const text = await ready();
      at.app.insertText('See [[inst');
      expect((await option()).textContent).toContain('Ops');
      press(text, 'Enter');
      at.app.flush();
      expect(at.value.trimEnd()).toBe('See [Install guide](/p/k7m2qx9a)');
    });
    it('and in the source, but not in code', async () => {
      rememberMode('source');
      const at = show('');
      const area = document.querySelector('textarea');
      const type = (text) => ((area.value = text), area.setSelectionRange(text.length, text.length), area.dispatchEvent(new Event('input', { bubbles: true })));
      type('```sh\nif [[a');
      await pause(200);
      expect(document.querySelector('[role=option]')).toBeNull();
      type('```sh\nx\n```\nSee [[inst');
      await option();
      press(area, 'Tab');
      expect(at.value).toBe('```sh\nx\n```\nSee [Install guide](/p/k7m2qx9a) ');
    });
    it('begin in the Insert menu', async () => {
      const at = show('', { autofocus: true });
      await ready();
      fromMenu();
      (await option()).click();
      at.app.flush();
      expect(at.value.trimEnd()).toBe('[Install guide](/p/k7m2qx9a)');
    });
    it('begun in the menu and closed again, leave nothing behind', async () => {
      const at = show('', { autofocus: true });
      const text = await ready();
      fromMenu();
      await option();
      press(text, 'Escape');
      at.app.flush();
      expect(at.value.trim()).toBe('');
    });
  });

  it('saves nothing while writes are paused, and keeps the text', async () => {
    paused.on = true;
    try {
      const onsave = vi.fn();
      const at = show('One', { onsave });
      const text = await ready();
      at.app.focus();
      at.app.insertText('!');
      press(text, 'Enter', { ctrlKey: true });
      expect(onsave).not.toHaveBeenCalled();
      expect(at.value).toBe('One!');
      expect([...document.querySelectorAll('.actions button')].at(-1).disabled).toBe(true);
    } finally {
      paused.on = false;
    }
  });

  it('keeps keys from the page while it loads', () => {
    show('Hello', { autofocus: true });
    const heard = vi.fn();
    window.addEventListener('keydown', heard);
    press(document.querySelector('[aria-busy]'), 'c');
    window.removeEventListener('keydown', heard);
    expect(heard).not.toHaveBeenCalled();
  });

  it('opens a text that is too large as source, and says so', async () => {
    const at = show('word\n'.repeat(5001));
    await pause(50);
    expect(surface()).toBeNull();
    expect(document.querySelector('textarea').value).toBe(at.value);
    expect(document.body.textContent).toContain('too large for the rich editor');
    document.querySelector('button[aria-label="Try the rich editor again"]').click();
    await pause(50);
    expect(document.querySelector('[role=status]').textContent).toContain('still too large');
    at.set('short');
    document.querySelector('button[aria-label="Try the rich editor again"]').click();
    expect((await ready()).textContent).toBe('short');
    at.set('word\n'.repeat(5001));
    expect(surface()).toBeNull();
    expect(document.querySelector('textarea').value).toBe(at.value);
  });
  /** The caret, or the word, in the text. */
  const type = (at, text = '!') => (at.app.focus(), at.app.insertText(text));
  it('writes when the page is hidden for good, and when the text loses the focus', async () => {
    const at = show('One');
    await ready();
    type(at);
    window.dispatchEvent(new Event('pagehide'));
    expect(at.value).toBe('One!');
    type(at);
    surface().dispatchEvent(new FocusEvent('focusout', { bubbles: true }));
    expect(at.value).toBe('One!!');
  });
  it('saves the last key with the button', async () => {
    const onsave = vi.fn();
    const at = show('One', { onsave });
    await ready();
    type(at);
    [...document.querySelectorAll('.actions button')].at(-1).click();
    expect(onsave).toHaveBeenCalledWith('One!');
  });
  it('hands over each text at once, also on the way out and while it loads', async () => {
    const ondraft = vi.fn();
    const at = show('One', { ondraft });
    await ready();
    type(at);
    await unmount(mounted.app);
    mounted = null;
    expect(ondraft.mock.calls).toEqual([['One!']]);
    show('Two\n', { ondraft, autofocus: true });
    press(document.querySelector('[aria-busy]'), 'x');
    await unmount(mounted.app);
    mounted = null;
    expect(ondraft).toHaveBeenLastCalledWith('Twox');
  });
  it('writes what was typed while it loads when asked to, and once', async () => {
    const at = show('Two\n', { autofocus: true });
    press(document.querySelector('[aria-busy]'), 'x');
    at.app.flush();
    expect(at.value).toBe('Twox');
    press(document.querySelector('[aria-busy]'), 'y');
    await ready();
    await pause(50);
    at.app.flush();
    expect(at.value).toBe('Twoxy');
  });
  it('does not take over while a word is being composed', async () => {
    show('');
    const area = document.querySelector('textarea');
    area.focus();
    area.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
    await pause(400);
    expect(surface()).toBeNull();
    area.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true }));
    await ready();
  });
  it('has a toolbar for the keyboard: Alt+F10, arrows, and Escape back to the text', async () => {
    const oncancel = vi.fn();
    show('One', { oncancel });
    const text = await ready();
    press(text, 'F10', { altKey: true });
    const bar = document.querySelector('[role=toolbar]');
    const all = [...bar.querySelectorAll('button')].filter((b) => !b.closest('[popover]'));
    expect(document.activeElement).toBe(all[0]);
    for (const [key, at] of [['ArrowRight', 1], ['ArrowRight', 2], ['ArrowLeft', 1], ['End', all.length - 1], ['ArrowRight', 0], ['ArrowLeft', all.length - 1], ['Home', 0]]) {
      press(document.activeElement, key);
      expect(document.activeElement).toBe(all[at]);
    }
    press(document.activeElement, 'Escape');
    expect(document.activeElement).toBe(text);
    expect(oncancel).not.toHaveBeenCalled();
  });
  it('has only attributes that its role allows', async () => {
    show('', { project: 'ABC', autofocus: true, placeholder: 'Say it' });
    const people = await ready();
    expect(people.getAttribute('role')).toBe('combobox');
    expect(people.hasAttribute('aria-placeholder')).toBe(false);
  });

  describe('nothing typed goes elsewhere while it loads', () => {
    const outside = () => {
      const title = document.createElement('input');
      document.body.prepend(title);
      return title;
    };
    const standIn = () => document.querySelector('[aria-busy]');
    const arrived = async () => (await ready(), await pause(0));
    /** What Tab can reach in the editor, in order. */
    const stops = () => [...document.querySelectorAll('.editor :is(button, textarea, [tabindex], [contenteditable="true"])')].filter((el) => (el.tabIndex >= 0 || el.isContentEditable !== false && el.hasAttribute('contenteditable')) && !el.closest('[hidden]'));

    it.each([['', 'textarea'], ['Hello', '[aria-busy]']])('Tab leads to the text first, and from there back to the bar (%j)', async (value, text) => {
      show(value, { project: 'OXI' });
      expect(stops()[0]).toBe(document.querySelector(text));
      stops()[0].focus();
      flushSync();
      expect(stops().slice(0, 3).map((el) => el.getAttribute('aria-label'))).toEqual(['Text style: Text', 'Add images or files', 'Edit as Markdown']);
      await arrived();
      expect(document.activeElement).toBe(surface());
      expect(stops()[0].getAttribute('aria-label')).toBe('Text style: Text');
      outside().focus();
      flushSync();
      expect(stops()[0]).toBe(surface());
    });

    it('the focus stays in the toolbar and its menu', async () => {
      const at = show('');
      const field = document.querySelector('textarea');
      field.focus();
      field.value = 'T';
      field.dispatchEvent(new Event('input', { bubbles: true }));
      const style = document.querySelector('.text-style');
      style.focus();
      await arrived();
      expect(document.activeElement).toBe(style);
      at.app.flush();
      expect(at.value).toBe('T');
    });

    it.each([
      ['autofocus', { autofocus: true }, () => {}],
      ['focus()', {}, (at) => at.app.focus()],
      ['a button of the toolbar', {}, () => document.querySelector('.toolbar .icon-btn').click()],
      ['the switch of the mode', {}, () => (document.querySelector('[aria-label="Edit as Markdown"]').click(), flushSync(), document.querySelector('[aria-label="Edit as Markdown"]').click())],
    ])('the focus stays where someone went after %s', async (_, more, ask) => {
      const at = show('Hello', more);
      ask(at);
      flushSync();
      await tick();
      const title = outside();
      title.focus();
      await arrived();
      expect(document.activeElement).toBe(title);
      expect(at.value).toBe('Hello');
    });

    it('takes the letters at once when it is asked for the focus', async () => {
      const at = show('Hello');
      outside().focus();
      at.app.focus();
      expect(document.activeElement).toBe(standIn());
      press(standIn(), '?');
      press(standIn(), 'Backspace');
      press(standIn(), '!');
      const paste = new Event('paste', { bubbles: true, cancelable: true });
      paste.clipboardData = { getData: () => ' More', files: [], items: [], types: ['text/plain'] };
      standIn().dispatchEvent(paste);
      await arrived();
      expect(document.activeElement).toBe(surface());
      at.app.flush();
      expect(at.value).toBe('Hello! More');
    });

    it('puts what was typed at the end, also when the focus left', async () => {
      const at = show('Hello', { autofocus: true });
      press(standIn(), '!');
      outside().focus();
      await arrived();
      at.app.flush();
      expect(at.value).toBe('Hello!');
    });

    it.each([true, false])('goes on in the source when it cannot be loaded, if you were in the text (%s)', async (stays) => {
      broken.on = true;
      const warn = vi.spyOn(console, 'warn').mockReturnValue();
      const at = show('Hello', { autofocus: true });
      press(standIn(), '!');
      const title = outside();
      if (!stays) title.focus();
      const field = await vi.waitFor(() => document.querySelector('textarea') ?? Promise.reject(new Error('not yet')));
      await pause(0);
      broken.on = false;
      warn.mockRestore();
      expect(document.activeElement).toBe(stays ? field : title);
      expect(at.value).toBe('Hello!');
    });

    // Every kind of thing that is half written at some moment.
    const WHOLE = 'The big hammer \nLine two\n\n\nPara **bold** and _more_ a*b\n\n- one\n- two\n  - three\n\n# Title #x\n\n```js\nlet a;\n\nb\n```\n\n| a | b |\n| - | - |\n| c | d |\n\n1. x\n2. y\n\n> quote\n\n[l](https://a.example) `code` ~~s~~ @bob\n\nend';
    const write = (field, text, caret = text.length) => {
      field.value = text;
      field.setSelectionRange(caret, caret);
      field.dispatchEvent(new Event('input', { bubbles: true }));
      flushSync();
    };
    /** Put a letter where the caret is, in whatever surface is there. */
    const typeOne = (at) => {
      const field = document.querySelector('textarea');
      if (!field) return at.app.insertText('x');
      write(field, `${field.value.slice(0, field.selectionStart)}x${field.value.slice(field.selectionEnd)}`, field.selectionStart + 1);
    };
    const oneBreak = (text) => text.replace(/\n{3,}/g, '\n\n');

    it('at every moment of a new text, the next letter comes where it would have come', async () => {
      const root = document.body.appendChild(document.createElement('div'));
      const { mountRich } = await import('./rich.js');
      const rich = await mountRich({ root, value: '', attributes: () => ({}), remoteImages: () => false, lookup: () => null, onkey: () => false, onselect: () => {}, onchange: () => {} });
      const kept = [];
      for (let n = 1; n <= WHOLE.length; n++) {
        for (const [text, at] of [[WHOLE.slice(0, n), n], [WHOLE, n]]) {
          if (!rich.keeps(text, at)) continue;
          rich.setMarkdown(text);
          expect(rich.getMarkdown()).toBe(text);
          rich.place({ text, at });
          rich.insertText('x');
          expect(oneBreak(rich.getMarkdown())).toBe(oneBreak(`${text.slice(0, at)}x${text.slice(at)}`));
          if (at === text.length) kept.push(text);
        }
      }
      rich.destroy();
      for (const end of ['The', 'Line two', '# Ti', '# Title #x', 'end']) expect(kept.some((text) => text.endsWith(end)), end).toBe(true);
      for (const end of ['The ', 'two\n', '\n\n', '**bo', '- one', '- ', '#', '```js', 'let a;', '| a', '| c', '1. x', '> qu', '[l](https']) expect(kept.filter((text) => text.endsWith(end)), end).toEqual([]);
    }, 60_000);

    it.each(['The big ', 'Line one\n', 'Para\n\n', 'a **bo', '- one\n- ', '```\ncode', '| a | b'])('stays the plain field after %j, until what is there is whole', async (start) => {
      const at = show('');
      const field = document.querySelector('textarea');
      field.focus();
      write(field, start);
      await pause(900);
      expect(surface()).toBeNull();
      expect(document.activeElement).toBe(document.querySelector('textarea'));
      // The same text is tried once.
      expect(surfaces.at(-1).keeps).toHaveBeenCalledOnce();
      typeOne(at);
      expect(at.value).toBe(`${start}x`);
    });

    it.each(['The big ', 'Line one\n'])('and goes on after %j when it can', async (start) => {
      const at = show('');
      const field = document.querySelector('textarea');
      field.focus();
      write(field, start);
      await pause(600);
      write(field, `${start}h`);
      await arrived();
      expect(at.value).toBe(`${start}h`);
      at.app.flush();
      expect(at.value).toBe(`${start}h`);
      at.app.insertText('ammer');
      at.app.flush();
      expect(at.value).toBe(`${start}hammer`);
    });

    it('does not come between two keys', async () => {
      show('');
      const field = document.querySelector('textarea');
      field.focus();
      for (let n = 1; n <= 8; n++) {
        write(field, 'x'.repeat(n));
        await pause(150);
        expect(surface()).toBeNull();
      }
      await arrived();
      expect(surface().textContent).toBe('xxxxxxxx');
    });

    it('does not come while someone goes through the text with the arrows', async () => {
      show('');
      const field = document.querySelector('textarea');
      field.focus();
      write(field, 'some words');
      for (let n = 9; n > 1; n--) {
        await pause(150);
        expect(surface()).toBeNull();
        field.setSelectionRange(n, n);
      }
      await arrived();
    });

    it.each([
      ['by scrolling itself and then the page', 100, 768, 700, 400],
      ['and in view if it is lower than the plain field', 500, 400, 620, -120],
    ])('leaves the caret where it was on the screen, %s', async (_, plainTop, end, scrolled, page) => {
      show('');
      const field = document.querySelector('textarea');
      field.focus();
      write(field, 'One\n\nTwo');
      const holder = document.querySelector('.rich');
      let top = 0;
      Object.defineProperty(holder, 'scrollTop', { get: () => top, set: (to) => (top = Math.min(Math.max(to, 0), 700)) });
      Object.assign(holder.style, { overflowY: 'auto' });
      Object.defineProperty(holder, 'scrollHeight', { value: 2000 });
      Object.defineProperty(holder, 'clientHeight', { value: end - 100 });
      holder.getBoundingClientRect = () => new DOMRect(0, 100, 500, end - 100);
      holder.scrollBy = ({ top: by }) => (holder.scrollTop += by);
      const scrollBy = vi.fn();
      document.documentElement.scrollBy = scrollBy;
      const longest = page > 0 ? 1200 : 1000;
      const box = vi.spyOn(HTMLTextAreaElement.prototype, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, plainTop, 500, 400));
      const caret = vi.spyOn(EditorView.prototype, 'coordsAtPos').mockImplementation(() => new DOMRect(0, longest - top, 0, 20));
      await arrived();
      await pause(0);
      expect(top).toBe(scrolled);
      expect(scrollBy).toHaveBeenLastCalledWith({ top: page, behavior: 'instant' });
      box.mockRestore();
      caret.mockRestore();
      delete document.documentElement.scrollBy;
    });

    it('comes at once in an empty field', async () => {
      show('');
      await import('./rich.js');
      document.querySelector('textarea').focus();
      await vi.waitFor(() => expect(surface()).not.toBeNull(), { timeout: 300 });
    });

    it('stays the plain field at once for a text that is too large', async () => {
      show('');
      const field = document.querySelector('textarea');
      field.focus();
      write(field, 'a');
      await pause(200);
      write(field, '>'.repeat(20).split('').join(' ') + ' deep');
      await vi.waitFor(() => expect(document.querySelector('[role=status]').textContent).toContain('too large'), { timeout: 300 });
      expect(surfaces.at(-1).keeps).not.toHaveBeenCalled();
      expect(document.activeElement).toBe(document.querySelector('textarea'));
    });

    it('waits for the end of a word that is composed since', async () => {
      show('');
      const field = document.querySelector('textarea');
      field.focus();
      write(field, 'One');
      await pause(200);
      field.dispatchEvent(new Event('compositionstart', { bubbles: true }));
      await pause(900);
      expect(surface()).toBeNull();
      field.dispatchEvent(new Event('compositionend', { bubbles: true }));
      await arrived();
    });

    it('changes nothing in a new text by coming, and has the caret after it, also when the focus left', async () => {
      const at = show('');
      const field = document.querySelector('textarea');
      field.focus();
      write(field, 'One\n\n\n\nTwo');
      outside().focus();
      await arrived();
      at.app.flush();
      expect(at.value).toBe('One\n\n\n\nTwo');
      at.app.insertText('!');
      at.app.flush();
      expect(at.value).toBe('One\n\nTwo!');
    });

    it('shows the text that came from outside meanwhile', async () => {
      const at = show('Hello', { autofocus: true });
      meanwhile.run = () => at.set('Other');
      await arrived();
      meanwhile.run = () => {};
      expect(surface().textContent).toBe('Other');
    });

    it('tries a text in silence, and leaves nothing to undo', async () => {
      const root = document.body.appendChild(document.createElement('div'));
      const { mountRich } = await import('./rich.js');
      const heard = vi.fn();
      const rich = await mountRich({ root, value: '', attributes: () => ({}), remoteImages: () => false, lookup: () => null, onkey: () => false, onselect: heard, onchange: heard });
      heard.mockClear();
      expect(rich.keeps('(one) two', 0)).toBe(true);
      expect(rich.keeps('one two ', 8)).toBe(false);
      expect(heard).not.toHaveBeenCalled();
      rich.goOnAfter('one two ');
      expect(undoDepth(rich.view.state)).toBe(0);
      expect(rich.view.state.doc.textContent).toBe('one two ');
      rich.destroy();
    });

    it('waits while something is selected', async () => {
      show('');
      const field = document.querySelector('textarea');
      field.focus();
      write(field, 'One two');
      field.setSelectionRange(0, 3);
      await pause(900);
      expect(surface()).toBeNull();
      field.setSelectionRange(3, 3);
      await arrived();
    });

    it.each([['The big ', 'The big hammer'], ['Line one\n', 'Line one\nhammer'], ['Para\n\n', 'Para\n\nhammer'], ['- one\n- ', '- one\n- hammer'], ['| a |\n| - |\n| b |\n\n', '| a |\n| - |\n| b |\n\nhammer'], ['```\nb\n```\n', '```\nb\n```\n\nhammer'], ['```\ncode\n', '```\ncode\nhammer\n```'], ['```js', '```js\nhammer\n```']])('comes at once for a button of the toolbar, with the end as typed: %j', async (start, now) => {
      const at = show('');
      const field = document.querySelector('textarea');
      field.focus();
      write(field, start);
      await pause(600);
      document.querySelector('.toolbar .icon-btn').click();
      await arrived();
      at.app.flush();
      expect(at.value.trimEnd()).toBe(start.trimEnd() + ({ '```js': '', '```\ncode\n': '\n\n```' }[start] ?? ''));
      // Bold is on, and off again.
      document.querySelector('.toolbar .icon-btn').click();
      at.app.insertText('hammer');
      at.app.flush();
      expect(at.value.trimEnd()).toBe(now);
    });

    it('at every moment, what is typed after a text is what the keys make of it there', async () => {
      const keys = ' big \n# Title\nA **bold** word \n- one\ntwo\n\nend';
      const results = new Set();
      for (let n = 0; n <= keys.length; n += 1) {
        const at = show('Hello', { autofocus: true });
        for (const key of keys.slice(0, n)) press(standIn(), key === '\n' ? 'Enter' : key);
        await arrived();
        at.app.insertText(keys.slice(n));
        at.app.flush();
        results.add(at.value.trimEnd());
        await unmount(mounted.app);
        mounted = null;
        document.body.replaceChildren();
      }
      expect([...results]).toEqual(['Hello big\n\n# Title\n\nA **bold** word\n\n- one\n- two\n\nend']);
    }, 60_000);

    it('what was pasted meanwhile is read as Markdown', async () => {
      const at = show('Hello\n\n', { autofocus: true });
      press(standIn(), 'Enter');
      const paste = new Event('paste', { bubbles: true, cancelable: true });
      paste.clipboardData = { getData: () => '- a\n- b', files: [], items: [], types: ['text/plain'] };
      standIn().dispatchEvent(paste);
      press(standIn(), 'Backspace');
      press(standIn(), 'c');
      const nothing = new Event('paste', { bubbles: true, cancelable: true });
      nothing.clipboardData = { ...paste.clipboardData, getData: () => '' };
      standIn().dispatchEvent(nothing);
      await arrived();
      at.app.flush();
      expect(at.value.trimEnd()).toBe('Hello\n\n- a\n- c');
    });

    it('goes on where someone clicked in the reading view', async () => {
      const at = show('Hello there');
      standIn().focus();
      standIn().dispatchEvent(new MouseEvent('click', { bubbles: true, clientX: 40, clientY: 9 }));
      press(standIn(), 'X');
      const found = vi.spyOn(EditorView.prototype, 'posAtCoords').mockReturnValue({ pos: 6, inside: 0 });
      await arrived();
      expect(found).toHaveBeenCalledWith({ left: 40, top: 9 });
      at.app.flush();
      expect(at.value).toBe('HelloX there');
      found.mockRestore();
    });

    it('goes on where someone clicked before they typed, not after', async () => {
      const at = show('Hello there');
      standIn().focus();
      standIn().dispatchEvent(new MouseEvent('click', { bubbles: true, clientX: 40, clientY: 9 }));
      press(standIn(), 'X');
      standIn().dispatchEvent(new MouseEvent('click', { bubbles: true, clientX: 70, clientY: 9 }));
      const found = vi.spyOn(EditorView.prototype, 'posAtCoords').mockReturnValue({ pos: 6, inside: 0 });
      await arrived();
      expect(found.mock.calls).toEqual([[{ left: 40, top: 9 }]]);
      found.mockRestore();
      at.app.flush();
      expect(at.value).toBe('HelloX there');
    });

    it('Backspace takes a whole character from what was pasted meanwhile', async () => {
      const at = show('Hello', { autofocus: true });
      const paste = new Event('paste', { bubbles: true, cancelable: true });
      paste.clipboardData = { getData: () => ' a👍', files: [], items: [], types: ['text/plain'] };
      standIn().dispatchEvent(paste);
      press(standIn(), 'Backspace');
      await arrived();
      at.app.flush();
      expect(at.value).toBe('Hello a');
    });

    it('goes on where the caret was in the plain field', async () => {
      const at = show('');
      const field = document.querySelector('textarea');
      field.focus();
      field.value = '1. One, three\n\n**Four** [five](https://six.example/7) eight';
      field.dispatchEvent(new Event('input', { bubbles: true }));
      const caret = field.value.indexOf('eight');
      field.setSelectionRange(caret, caret);
      await arrived();
      at.app.insertText('seven ');
      at.app.flush();
      expect(at.value).toBe('1. One, three\n\n**Four** [five](https://six.example/7) seven eight');
    });
  });

  it('names its error', async () => {
    show('x', { error: 'is too long' });
    const text = await ready();
    expect(text.getAttribute('aria-invalid')).toBe('true');
    expect(document.getElementById(text.getAttribute('aria-describedby')).textContent).toBe('is too long');
  });
});
