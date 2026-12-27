// SPDX-License-Identifier: MPL-2.0
// @vitest-environment jsdom
import { flushSync, tick } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

// PDF.js needs a real worker and canvas: the browser flows test it.
const doc = vi.hoisted(() => ({ open: null, opened: [] }));
vi.mock('./pdfDocument.js', () => ({
  MAX_PAGES: 1000,
  maxPixels: () => 2 ** 22,
  empty: () => {},
  openPdf: (url, opts) => {
    doc.opened.push({ url, ...opts });
    return doc.open(url, opts);
  },
}));
vi.mock('./preview.js', () => ({ followPreview: vi.fn() }));

import { api, ApiError } from '../lib/api.js';
import { chipsIn } from '../lib/referenceChips.js';
import { renderMarkdown } from '../lib/markdown.js';
import { fileViews } from './fileViews.svelte.js';
import { followPreview } from './preview.js';
import { FileProblem } from './rangeFile.js';
import { isGone, noteFiles } from '../state/references.svelte.js';

const ID = '0197a1b2-0000-7000-8000-000000000001';
const CONTENT = `/api/v1/attachments/${ID}/content`;
const block = (label = 'report.pdf', view = 'preview') => `::file[${label}]{ref=${ID} view=${view}}`;
const pdf = { pageCount: 3, size: { width: 800, height: 1000 }, page: () => new Promise(() => {}), textOf: async () => ({ text: '', starts: [] }) };

let box;
let views;
let show;
const settle = async () => {
  await vi.dynamicImportSettled();
  for (let i = 0; i < 10; i++) await tick();
  flushSync();
};
const write = async (markdown) => {
  box.innerHTML = renderMarkdown(markdown);
  views.update(box);
  await settle();
};
const card = () => box.querySelector('.md-file > a');
const note = () => box.querySelector('.note').textContent.trim();

beforeEach(() => {
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} });
  vi.spyOn(api, 'get').mockResolvedValue({ size_bytes: 51_200 });
  followPreview.mockReset().mockImplementation((_, onchange) => {
    show = async (shown) => (onchange(shown), settle());
    return () => {};
  });
  doc.open = async () => pdf;
  doc.opened = [];
  box = document.body.appendChild(document.createElement('div'));
  views = fileViews();
});
const isThere = (available) => noteFiles({ attachments: [{ id: ID, available }] });
afterEach(() => {
  isThere(true);
  views.destroy();
  box.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it('says to the author why there is no preview, and nothing to readers', async () => {
  followPreview.mockImplementation((_, onchange) => (onchange({ kind: 'none' }), () => {}));
  await write(block('table.xlsx'));
  expect(note()).toBe('');
  box.className = 'ProseMirror';
  await write('');
  await write(block('table.xlsx'));
  expect(note()).toBe('No preview: this server has none for files of this kind.');
  box.className = '';
});

describe('files in a text', () => {
  it('adds the size to a card and asks for no preview', async () => {
    await write(block('a.zip', 'card'));
    expect(card().querySelector('.md-file-size').textContent).toBe('50 KB');
    expect(followPreview).not.toHaveBeenCalled();
    expect(note()).toBe('');
  });

  it('shows a PDF in place of its card', async () => {
    await write(block());
    expect(box.querySelector('.md-file').classList).toContain('md-shown');
    await show({ kind: 'ready', url: CONTENT });
    expect(doc.opened.map((d) => d.url)).toEqual([CONTENT]);
    expect(box.querySelector('[role=region]').getAttribute('aria-label')).toBe('Pages of report.pdf');
    expect(box.querySelector('.count').textContent).toBe('of 3');
    expect(box.querySelector('.incomplete')).toBeNull();
    expect(box.querySelector('[role=region]').hasAttribute('aria-describedby')).toBe(false);
  });

  it('keeps the card of an office file until its preview is there, and downloads the file itself', async () => {
    await write(block('plan.docx'));
    await show({ kind: 'busy', note: 'Preparing the preview…' });
    expect(note()).toBe('Preparing the preview…');
    expect(box.querySelector('.md-shown')).toBeNull();
    await show({ kind: 'ready', url: '/api/v1/attachments/x/preview/content', cut: true, incomplete: true });
    expect(box.querySelector('.md-shown')).not.toBeNull();
    expect(box.querySelector('.download').getAttribute('href')).toBe(CONTENT);
    expect(box.querySelector('.cut').textContent).toContain('ends after 3 pages');
    // The styles of a page would give paragraphs and lists the margins of its text.
    expect(box.querySelectorAll('.viewer :is(p, ul, ol, pre, blockquote, table):not(.visually-hidden)')).toHaveLength(0);
    const incomplete = box.querySelector('.incomplete');
    expect(incomplete.textContent).toContain('This preview lacks something, such as a chart or a form field.');
    // Before the pages, for the eye and for a screen reader.
    expect(incomplete.compareDocumentPosition(box.querySelector('[role=region]'))).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    expect(incomplete.querySelector('a').getAttribute('href')).toBe(CONTENT);
    expect(box.querySelector('[role=region]').getAttribute('aria-describedby')).toBe(incomplete.id);
  });

  it.each(['password', 'damaged', 'browser', 'slow', 'offline', 'changed', 'refused', 'signedOut', 'maintenance', 'code'])('goes back to the card and says why: %s', async (reason) => {
    doc.open = async () => {
      throw new FileProblem(reason);
    };
    await write(block());
    await show({ kind: 'ready', url: CONTENT });
    expect(box.querySelector('.md-shown')).toBeNull();
    expect(note()).not.toBe('');
    expect(!!box.querySelector('.note button')).toBe(!['password', 'damaged', 'browser'].includes(reason));
    expect(card().getAttribute('href')).toBe(CONTENT);
  });

  it('opens again when asked to', async () => {
    await write(block());
    await show({ kind: 'ready', url: CONTENT });
    doc.opened[0].onproblem(new FileProblem('offline'));
    await settle();
    box.querySelector('.note button').click();
    await settle();
    await show({ kind: 'ready', url: CONTENT });
    expect(doc.opened).toHaveLength(2);
    expect(box.querySelector('[role=region]')).not.toBeNull();
  });

  it('gives the focus to the note when it fails again', async () => {
    await write(block());
    await show({ kind: 'ready', url: CONTENT });
    doc.opened[0].onproblem(new FileProblem('offline'));
    await settle();
    doc.open = async () => {
      throw new FileProblem('offline');
    };
    box.querySelector('.note button').focus();
    box.querySelector('.note button').click();
    await settle();
    await show({ kind: 'ready', url: CONTENT });
    expect(document.activeElement).toBe(box.querySelector('.note button'));
  });

  it('gives the focus to the viewer when the click left it on what is around, as in Safari', async () => {
    await write(block());
    await show({ kind: 'ready', url: CONTENT });
    const fail = async () => {
      doc.opened.at(-1).onproblem(new FileProblem('offline'));
      await settle();
    };
    const elsewhere = document.body.appendChild(document.createElement('input'));
    for (const [from, to] of [[box, 'Pages of report.pdf'], [elsewhere, null]]) {
      await fail();
      from.tabIndex = -1;
      from.focus();
      box.querySelector('.note button').click();
      await settle();
      await show({ kind: 'ready', url: CONTENT });
      expect(document.activeElement.getAttribute('aria-label')).toBe(to);
    }
    elsewhere.remove();
  });

  it('gives each copy of a file a name of its own', async () => {
    const names = () => [...box.querySelectorAll('[role=region]')].map((n) => n.getAttribute('aria-label'));
    followPreview.mockImplementation((id, onchange) => (onchange({ kind: 'ready', url: CONTENT }), () => {}));
    await write([block(), block(), block('other.pdf')].join('\n\n'));
    expect(names()).toEqual(['Pages of report.pdf', 'Pages of report.pdf (2)', 'Pages of other.pdf']);
    await write('Only words');
    await write(block());
    expect(names()).toEqual(['Pages of report.pdf']);
  });

  it('keeps what the viewer shows as it is, also when the text looks for references again', async () => {
    await write(block());
    const view = box.querySelector('.md-file-view');
    view.insertAdjacentHTML('beforeend', `<a href="${CONTENT}">Download</a><a href="/p/abcdefgh">Page</a><span>See PDF-12</span><img src="${CONTENT}">`);
    const found = chipsIn(box);
    expect([[...found.issues], [...found.pages], [...found.files]]).toEqual([[], [], [ID]]);
    const { innerHTML } = view;
    found.show({ issue: () => null, page: () => null, place: () => '', gone: () => true })?.();
    expect(view.innerHTML).toBe(innerHTML);
    expect(box.querySelectorAll('.gone')).toHaveLength(1);
  });
  describe('that is not there', () => {
    /** As links/showReferences.svelte.js does it: the card says so. */
    const chips = () => chipsIn(box).show({ issue: () => null, page: () => null, place: () => '', gone: isGone })?.();
    const said = () => box.textContent.match(/Not available|deleted/g);

    it('tells the card, which says so once', async () => {
      api.get.mockRejectedValue(new ApiError(404, {}));
      await write(block('a.zip', 'card'));
      expect(isGone(ID)).toBe(true);
      chips();
      expect(said()).toEqual(['Not available']);
    });
    it.each([
      ['its preview', async () => show({ kind: 'gone' })],
      ['its document', async () => {
        await show({ kind: 'ready', url: CONTENT });
        doc.opened[0].onproblem(new FileProblem('gone'));
        await settle();
      }],
    ])('goes with %s', async (_, go) => {
      await write(block());
      expect(isGone(ID)).toBe(false);
      await go();
      expect(isGone(ID)).toBe(true);
      expect(box.querySelector('.frame')).toBeNull();
      expect(box.querySelector('.md-file-size')).toBeNull();
      chips();
      expect(said()).toEqual(['Not available']);
      expect(note()).toBe('');
    });
    it('is not asked for, and shows its preview when it comes back', async () => {
      isThere(false);
      box.innerHTML = renderMarkdown(block());
      const text = chipsIn(box);
      const bring = () => text.show({ issue: () => null, page: () => null, place: () => '', gone: isGone })?.();
      bring();
      views.update(box);
      await settle();
      expect(api.get).not.toHaveBeenCalled();
      expect(followPreview).not.toHaveBeenCalled();
      expect(box.querySelector('.frame')).toBeNull();
      isThere(true);
      await settle();
      bring();
      expect(followPreview).toHaveBeenCalledOnce();
      expect(box.querySelector('.frame')).not.toBeNull();
      expect(card().getAttribute('href')).toBe(CONTENT);
      expect(card().querySelector('.md-file-size').textContent).toBe('50 KB');
    });
  });

  it('does not leave the page with Backspace, which some browsers do outside of a field', async () => {
    await write(block());
    await show({ kind: 'ready', url: CONTENT });
    const e = new KeyboardEvent('keydown', { key: 'Backspace', bubbles: true, cancelable: true });
    box.querySelector('[role=region]').dispatchEvent(e);
    expect(e.defaultPrevented).toBe(true);
  });

  describe('and the view', () => {
    let observers;
    /** Bring the block at `index` into view, or out of it. */
    const see = async (index, isIntersecting) => {
      const host = box.querySelectorAll('.md-file')[index];
      observers.filter((o) => o.node === host).forEach((o) => o.tell([{ isIntersecting }]));
      await settle();
    };
    beforeEach(() => {
      observers = [];
      vi.stubGlobal('IntersectionObserver', class {
        constructor(tell) { this.tell = tell; observers.push(this); }
        observe(node) { this.node = node; }
        disconnect() { this.node = null; }
      });
      followPreview.mockImplementation((id, onchange) => (onchange({ kind: 'ready', url: id }), () => {}));
    });

    it('closes a document some time after it left the view', async () => {
      vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
      await write(block());
      expect(doc.opened).toHaveLength(0);
      await see(0, true);
      expect(doc.opened).toHaveLength(1);
      await see(0, false);
      vi.advanceTimersByTime(9000);
      await settle();
      expect(doc.opened[0].signal.aborted).toBe(false);
      vi.advanceTimersByTime(1500);
      await settle();
      expect(doc.opened[0].signal.aborted).toBe(true);
      vi.useRealTimers();
    });

    it('keeps at most four open, and lets the reader choose when more are seen', async () => {
      await write(Array.from({ length: 6 }, (_, i) => block(`${i}.pdf`)).join('\n\n'));
      for (const i of [0, 1, 2, 3, 4]) await see(i, true);
      const open = () => doc.opened.filter((d) => !d.signal.aborted).length;
      const ask = (i) => [...box.querySelectorAll('.md-file')[i].querySelectorAll('button')].find((b) => b.textContent.includes('Show the document'));
      expect(open()).toBe(4);
      expect(ask(4)).toBeTruthy();
      const opens = doc.open;
      const ready = Promise.withResolvers();
      doc.open = async (...args) => (await ready.promise, opens(...args));
      ask(4).focus();
      ask(4).click();
      await settle();
      // Asked once is enough.
      expect(ask(4)).toBeFalsy();
      ready.resolve();
      await settle();
      doc.open = opens;
      // The button is gone, and the focus is in what it brought.
      expect(document.activeElement.getAttribute('aria-label')).toBe('Pages of 4.pdf');
      expect([open(), !!ask(4), !!ask(0)]).toEqual([4, false, true]);
      // The second one leaves the view, and makes room by itself.
      await see(1, false);
      await see(5, true);
      expect([open(), !!ask(5)]).toEqual([4, false]);
      // It opens again when it is seen and another is not.
      await see(2, false);
      await see(1, true);
      expect([open(), !!ask(1), doc.opened.length]).toEqual([4, false, 7]);
    });
  });

  it('keeps an open document when the text is drawn again, and closes it with its block', async () => {
    await write(block());
    await show({ kind: 'ready', url: CONTENT });
    const viewer = box.querySelector('.viewer');
    await write(`New words\n\n${block()}`);
    expect(box.querySelector('.viewer')).toBe(viewer);
    expect(box.querySelector('.md-shown')).not.toBeNull();
    expect(card().querySelector('.md-file-size').textContent).toBe('50 KB');
    expect(doc.opened).toHaveLength(1);
    await write('Only words');
    expect(doc.opened[0].signal.aborted).toBe(true);
  });
});
