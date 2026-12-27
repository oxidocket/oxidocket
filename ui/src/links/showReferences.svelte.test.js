// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fakeLayout } from '../editor/testing.js';
vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn() } }));

const { api, ApiError } = await import('../lib/api.js');
const { toasts } = await import('../state/toasts.svelte.js');
const { forgetPerson } = await import('../lib/forget.js');
const { noteFiles, refsHeard } = await import('../state/references.svelte.js');
const { nav, navigate } = await import('../state/nav.svelte.js');
const { asWritten } = await import('../lib/referenceChips.js');
const { default: Markdown } = await import('../issues/Markdown.svelte');
const { default: PageText } = await import('../pages/PageText.svelte');

let issues;
let pages;
let app;
const card = (title) => ({ id: 'p1', short_id: 'k7m2qx9a', title, path: '/projects/OPS/pages/install-k7m2qx9a', project: { id: 'x', key: 'OPS', name: 'Operations' }, space: null, ancestors: [{ id: 'r', short_id: 'r2345678', title: 'Runbooks', slug: 'runbooks' }] });
beforeEach(() => {
  fakeLayout();
  issues = { 'OXI-4': { id: 'i4', key: 'OXI-4', summary: 'Rotate the keys', status: { name: 'In progress', category: 'in_progress' } } };
  pages = { k7m2qx9a: card('Install guide') };
  api.get.mockImplementation(async (path) => {
    const q = new URL(path, 'http://x').searchParams;
    const pick = (from, name) => (q.get(name)?.split(',') ?? []).map((id) => from[id]).filter(Boolean);
    return { issues: pick(issues, 'issues'), pages: pick(pages, 'pages') };
  });
});
afterEach(async () => {
  await unmount(app);
  document.body.replaceChildren();
  forgetPerson();
  vi.clearAllMocks();
});
const box = () => (flushSync(), document.querySelector('.markdown'));
const settle = async (ms = 60) => {
  await new Promise((done) => setTimeout(done, ms));
  flushSync();
};
async function show(source, Text = Markdown, more = {}) {
  app = mount(Text, { target: document.body, props: { source, ...more } });
  flushSync();
  const before = box().innerHTML;
  await settle();
  return before;
}

describe('a text shows what it refers to', () => {
  it('an issue key: with its title and status, as a link', async () => {
    await show('See OXI-4, please.');
    const a = box().querySelector('a.ref-issue');
    expect(box().textContent.trim()).toBe('See OXI-4 Rotate the keys In progress, please.');
    expect(a.getAttribute('href')).toBe('/issues/OXI-4');
    expect(a.className).toContain('is-doing');
    expect(a.title).toBe('OXI-4 Rotate the keys (In progress)');
  });
  it.each(['/p/k7m2qx9a', `${location.origin}/p/k7m2qx9a`])('a link to a page: in the words of its author, with title and place in the tooltip (%s)', async (href) => {
    await show(`Needs [approval by **the board**](${href}).`);
    const a = box().querySelector('a.ref-page');
    expect(box().textContent.trim()).toBe('Needs approval by the board.');
    expect(a.querySelector('strong').textContent).toBe('the board');
    expect(a.getAttribute('href')).toBe(href);
    expect(a.title).toBe('Install guide (Operations / Runbooks)');
    expect(a.hasAttribute('target')).toBe(false);
  });
  it('the address from the address bar: the title of the page', async () => {
    await show(`${location.origin}/projects/OPS/pages/runbooks/install-k7m2qx9a`);
    expect(box().textContent.trim()).toBe('Install guide');
    expect(box().querySelector('a.ref-page').href).toBe(`${location.origin}/projects/OPS/pages/runbooks/install-k7m2qx9a`);
  });
  it('the address of an issue: key, title and status, or the words of its author', async () => {
    const address = `${location.origin}/issues/OXI-4`;
    await show(`${address}\n\nSee [the keys](/issues/OXI-4 "Soon") and ${address} today.\n\n[OXI-4](/issues/OXI-4)`);
    const [alone, words, inside, key] = box().querySelectorAll('a.ref-issue');
    expect(alone.textContent).toBe('OXI-4 Rotate the keys In progress');
    expect(alone.className).toContain('is-doing');
    expect(words.textContent).toBe('the keys');
    expect(words.title).toBe('Soon\nOXI-4 Rotate the keys (In progress)');
    expect([inside.textContent, key.textContent]).toEqual([address, 'OXI-4']);
    expect(words.hasAttribute('target')).toBe(false);
    // A copy has what was written.
    const copy = asWritten(/** @type {HTMLElement} */ (box().cloneNode(true)));
    expect(copy.textContent.split(/\n+/).filter(Boolean)).toEqual([address, `See the keys and ${address} today.`, 'OXI-4']);
    expect([...copy.querySelectorAll('a')].map((a) => [a.getAttribute('href'), a.title])).toEqual([[address, ''], ['/issues/OXI-4', 'Soon'], [address, ''], ['/issues/OXI-4', '']]);
    issues = {};
    refsHeard({ kind: 'resync' });
    await settle(480);
    expect(box().querySelector('.ref-issue')).toBeNull();
    expect(box().querySelector('a').textContent).toBe(address);
  });
  it('nobody changes a sentence by renaming a page', async () => {
    await show('Payments over 10,000 need [approval by the board](/p/k7m2qx9a "Ask early").');
    pages.k7m2qx9a = card('no approval at all');
    refsHeard({ kind: 'resync' });
    await settle(480);
    expect(box().textContent.trim()).toBe('Payments over 10,000 need approval by the board.');
    expect(box().querySelector('a').title).toBe('Ask early\nno approval at all (Operations / Runbooks)');
  });
  it.each([
    ['an address', `${location.origin}/p/k7m2qx9a`],
    ['one in brackets', `<${location.origin}/p/k7m2qx9a>`],
    ['one that is its own text', '[/p/k7m2qx9a](/p/k7m2qx9a)'],
  ])('%s that stands alone: with the title it has now', async (_, link) => {
    await show(link);
    expect(box().textContent.trim()).toBe('Install guide');
    pages.k7m2qx9a = card('Setup');
    refsHeard({ kind: 'resync' });
    await settle(480);
    expect(box().textContent.trim()).toBe('Setup');
  });
  it.each([
    ['The vendor is @', 0],
    ['The vendor is **@**', 0],
    ['@ is the vendor', 0],
    ['@.', 0],
    ['The vendor is\\\n@', 0],
    ['![x](/i.png) @', 0],
    ['- The vendor is @\n  - more', 0],
    ['- @', 1],
    ['- @\n  - more', 1],
    ['- @\n\n  more', 1],
    ['- [ ] @', 1],
    ['**@**', 1],
    ['> @', 1],
  ])('an address in a sentence stays, one that has its paragraph or item for itself does not: %j', async (source, titles) => {
    const at = `${location.origin}/p/k7m2qx9a`;
    await show(source.replace('@', `<${at}>`));
    expect(box().textContent.includes(at)).toBe(!titles);
    expect(box().textContent.split('Install guide')).toHaveLength(titles + 1);
    // Both say in the tooltip where it leads.
    expect(box().querySelector('a').title).toBe('Install guide (Operations / Runbooks)');
  });
  it('an address that says it leads to another page keeps its words', async () => {
    await show(`[${location.origin}/p/a2345678](/p/k7m2qx9a)`);
    expect(box().textContent.trim()).toBe(`${location.origin}/p/a2345678`);
  });
  it('a table is sorted by the words in it, whatever the pages are called', async () => {
    await show(`| Page | x |\n|---|---|\n| [b](/p/k7m2qx9a) | 1 |\n| [a](/p/k7m2qx9a) | 2 |\n| ${location.origin}/p/k7m2qx9a | 3 |`);
    await vi.waitFor(() => expect(document.querySelector('.md-sort')).not.toBeNull());
    document.querySelector('.md-sort').click();
    expect((flushSync(), [...box().querySelectorAll('tbody tr')].map((r) => r.cells[0].textContent.trim()))).toEqual(['a', 'b', `${location.origin}/p/k7m2qx9a`]);
    expect(box().querySelector('td a').title).toBe('Install guide (Operations / Runbooks)');
  });
  it('leaves everything else as it was written', async () => {
    const before = await show(['`OXI-4` OXI-5 [gone](/p/zzzzzzz2) [OXI-4](https://x.example) https://x.example/OXI-4', '', '```', 'OXI-4', '```'].join('\n'));
    expect(box().innerHTML).toBe(before);
  });
  it('keeps your words where they say more than the page', async () => {
    await show('[this part](/p/k7m2qx9a#setup) [`cmd`](/p/k7m2qx9a) [![x](/i.png)](/p/k7m2qx9a)');
    expect(box().textContent).toContain('this part');
    expect(box().querySelector('code').textContent).toBe('cmd');
    expect([...box().querySelectorAll('a')].map((a) => a.title)).toEqual(Array(3).fill('Install guide (Operations / Runbooks)'));
    expect(box().querySelector('img').parentElement.querySelector('svg')).toBeNull();
  });
  it('keeps the words of headings, which are linked by them, and of tables', async () => {
    await show('## Fix OXI-4 as in [the guide](/p/k7m2qx9a)\n\n| Key |\n| --- |\n| OXI-4 |', PageText);
    const h = box().querySelector('h2');
    expect(h.textContent).toContain('Fix OXI-4 as in the guide');
    expect(h.id).toMatch(/fix-oxi-4-as-in-the-guide$/);
    expect(h.querySelector('a.ref-issue').title).toContain('Rotate the keys');
    expect(box().querySelector('td').textContent).toBe('OXI-4');
    expect(box().querySelector('td a.ref-issue')).not.toBeNull();
  });
  it('nowhere where that is not wanted', async () => {
    await show('See OXI-4', Markdown, { references: false });
    expect(api.get).not.toHaveBeenCalled();
    expect(box().querySelector('.ref')).toBeNull();
  });
});

it('a title is never read as HTML', async () => {
  const evil = '<img src=x onerror=alert(1)> **b** \u202Eevil';
  issues['OXI-4'].summary = evil;
  issues['OXI-4'].status.name = '<b>x</b>';
  pages.k7m2qx9a = card(evil);
  await show(`OXI-4 and [x](/p/k7m2qx9a) and so on\n\n${location.origin}/p/k7m2qx9a`);
  expect(box().querySelector('img, b, strong')).toBeNull();
  expect(box().textContent).toContain('<img src=x onerror=alert(1)> **b** evil');
  expect(box().textContent).not.toContain('\u202E');
  expect([...box().querySelectorAll('a')].map((a) => a.title).join()).not.toMatch(/\u202E|undefined/);
  expect(box().querySelectorAll('a[title*=evil]')).toHaveLength(3);
});
it('cuts a long title, and has all of it in the tooltip', async () => {
  issues['OXI-4'].summary = 'word '.repeat(60).trim();
  await show('OXI-4');
  expect(box().querySelector('.ref-title').textContent.length).toBeLessThanOrEqual(80);
  expect(box().querySelector('.ref').title).toContain(issues['OXI-4'].summary);
});
it('follows changes, and is the text as written again when it is gone', async () => {
  const before = await show(`See OXI-4 and [the guide](/p/k7m2qx9a "Mine") or ${location.origin}/p/k7m2qx9a now.`);
  issues['OXI-4'] = { ...issues['OXI-4'], summary: 'Renamed', status: { name: 'Done', category: 'done' } };
  refsHeard({ kind: 'issue.updated', data: { key: 'OXI-4' } });
  await settle(480);
  expect(box().textContent).toContain('OXI-4 Renamed Done');
  issues = {};
  pages = {};
  refsHeard({ kind: 'revoked' });
  await settle(480);
  expect(box().innerHTML).toBe(before);
});
it('waits a moment before it shows a text whose chips are not known, and never long', async () => {
  const answer = Promise.withResolvers();
  api.get.mockReturnValueOnce(answer.promise);
  await show('See OXI-4');
  expect(box().classList.contains('waits')).toBe(true);
  await settle(260);
  expect(box().classList.contains('waits')).toBe(false);
  expect(box().textContent).toBe('See OXI-4\n');
  answer.resolve({ issues: Object.values(issues), pages: [] });
  await settle();
  expect(box().textContent).toContain('Rotate the keys');
  // The next one has them at once.
  await unmount(app);
  app = mount(Markdown, { target: document.body, props: { source: 'And OXI-4' } });
  expect(box().classList.contains('waits')).toBe(false);
  expect(box().textContent).toContain('Rotate the keys');
});
it('shows it as soon as they are known', async () => {
  await show('See OXI-4');
  expect(box().textContent).toContain('Rotate the keys');
  expect(box().classList.contains('waits')).toBe(false);
});
it('does not wait for a text that refers to nothing', async () => {
  await show('Nothing here, not even UTF-8 in `code`.'.replace('UTF-8', 'utf-8'));
  expect(api.get).not.toHaveBeenCalled();
  expect(box().classList.contains('waits')).toBe(false);
});
it('opens an issue beside the page you read, and leaves other clicks to the browser', async () => {
  history.replaceState(null, '', '/p/r2345678');
  Object.assign(nav, { route: { name: 'page' }, path: '/p/r2345678', params: { id: 'r2345678' }, query: {} });
  await show('See OXI-4');
  const click = (more) => {
    const e = new MouseEvent('click', { bubbles: true, cancelable: true, button: 0, ...more });
    box().querySelector('.ref-title').dispatchEvent(e);
    return e.defaultPrevented;
  };
  addEventListener('click', (e) => e.metaKey && e.preventDefault(), { once: true });
  click({ metaKey: true });
  expect(location.search).toBe('');
  expect(click()).toBe(true);
  expect(location.pathname + location.search).toBe('/p/r2345678?issue=OXI-4');
  navigate('/', { force: true });
});
describe('a link to an issue', () => {
  beforeEach(() => {
    history.replaceState(null, '', '/p/r2345678');
    Object.assign(nav, { route: { name: 'page' }, path: '/p/r2345678', params: { id: 'r2345678' }, query: {} });
  });
  afterEach(() => navigate('/', { force: true }));
  const at = `${location.origin}/issues/OXI-4`;
  /** Where a click leads; `null` if it is left to the router, which follows the address. */
  const press = () => {
    const link = box().querySelector('a.ref-issue');
    let left = false;
    addEventListener('click', (e) => ((left = !e.defaultPrevented), e.preventDefault()), { once: true });
    link.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, button: 0 }));
    return left ? null : location.pathname + location.search;
  };
  it.each(['OXI-4', at, `See ${at} now`, '[the keys](/issues/OXI-4)', '## Fix OXI-4'])('opens it beside the page: %s', async (source) => {
    await show(source);
    expect(press()).toBe('/p/r2345678?issue=OXI-4');
  });
  it.each([`${at}#comment-7`, `${at}?tab=history`, '[his answer](/issues/OXI-4#comment-7)', '[then](/issues/OXI-4?tab=history)'])('that says more is followed as written: %s', async (source) => {
    await show(source);
    expect(press()).toBeNull();
    expect(box().querySelector('a').getAttribute('href')).toMatch(/OXI-4(#comment-7|\?tab=history)$/);
  });
  it('has no icon, unlike one to a page', async () => {
    await show('[the keys](/issues/OXI-4) and [the guide](/p/k7m2qx9a)');
    expect([...box().querySelectorAll('a')].map((a) => a.querySelectorAll('.ref-icon svg').length)).toEqual([0, 1]);
  });
});

describe('a file that is not there for the reader', () => {
  const [HERE, GONE] = ['0197f0a2-1111-4abc-8def-0123456789ab', '0197f0a2-2222-4abc-8def-0123456789ab'];
  const url = (id) => `/api/v1/attachments/${id}/content`;
  const words = () => box().textContent.replace(/\s+/g, ' ').trim();
  beforeEach(() => noteFiles({ attachments: [{ id: HERE, available: true }, { id: GONE, available: false }] }));

  it('is a card of the same shape, with nothing to press', async () => {
    await show(`::file[plan.pdf]{ref=${HERE}}\n\n::file[salary.pdf]{ref=${GONE} align=right width=50}`);
    const [here, gone] = box().querySelectorAll('.md-file');
    expect(here.querySelector('a').getAttribute('href')).toBe(url(HERE));
    expect(gone.className).toBe('md-file md-view-card md-align-right md-w-50');
    expect([...gone.firstChild.children].map((c) => c.textContent)).toEqual(['PDF', 'salary.pdf', 'Not available']);
    expect(gone.querySelector('a, button, [tabindex], [href], [title]')).toBeNull();
  });
  it('is the name of an image, in a line and in a figure, whose caption stays', async () => {
    await show(`See ![sketch](${url(GONE)}) here.\n\n:::figure{align=center width=50}\n![](${url(GONE)})\nThe caption\n:::\n\n![okay](${url(HERE)})`);
    expect(words()).toBe('See Image: sketch (not available) here. Image: untitled (not available)The caption');
    expect([...box().querySelectorAll('img')].map((i) => i.alt)).toEqual(['okay']);
  });
  it('is the words of a link, bold ones too', async () => {
    await show(`Read [the **report**](${url(GONE)}) or [this](${location.origin}${url(GONE)}).`);
    expect(words()).toBe('Read the report (not available) or this (not available).');
    expect(box().querySelector('strong').textContent).toBe('report');
    expect(box().querySelector('a')).toBeNull();
  });
  it('is known as soon as the text shows, without a question', async () => {
    app = mount(Markdown, { target: document.body, props: { source: `![a](${url(GONE)}) ![b](${url(HERE)})` } });
    expect(box().className).not.toContain('waits');
    expect(words()).toBe('Image: a (not available)');
    await settle();
    expect(api.get).not.toHaveBeenCalled();
  });
  it('is said of an image that does not load, too', async () => {
    api.get.mockRejectedValue(new Error('offline'));
    await show(`![okay](${url(HERE)}) and ![far](https://example.com/a.png)`);
    box().querySelector('img').dispatchEvent(new Event('error'));
    expect(words()).toContain('Image: okay (not available)');
  });
  it('comes back when it is there again', async () => {
    await show(`::file[salary.pdf]{ref=${GONE}} \n\n![s](${url(GONE)}) [x](${url(GONE)})`);
    const before = box().innerHTML;
    noteFiles({ attachments: [{ id: GONE, available: true }] });
    flushSync();
    expect(box().querySelectorAll('a')).toHaveLength(2);
    expect(box().querySelector('img').getAttribute('src')).toBe(url(GONE));
    expect(box().innerHTML).not.toBe(before);
    expect(box().querySelector('.gone')).toBeNull();
  });

  describe('pressed', () => {
    let opened;
    let saved;
    beforeEach(() => {
      opened = vi.spyOn(window, 'open').mockReturnValue(/** @type {any} */ ({}));
      saved = [];
      vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function () {
        saved.push([this.getAttribute('href'), this.download]);
      });
    });
    afterEach(() => vi.restoreAllMocks());
    const press = async (type = 'click', more = {}) => {
      const e = new MouseEvent(type, { bubbles: true, cancelable: true, ...more });
      const a = box().querySelector('a');
      a.dispatchEvent(e);
      await settle();
      return e.defaultPrevented;
    };
    const answers = (value) => api.get.mockImplementation(async (path) => {
      if (path.startsWith('/references')) return { issues: [], pages: [] };
      expect(path).toBe(`/attachments/${HERE}`);
      if (value instanceof Error) throw value;
      return value;
    });
    it.each([['click', {}], ['click', { metaKey: true }], ['auxclick', { button: 1 }]])('after access ended: says so instead of opening anything (%s %o)', async (type, more) => {
      answers({ size_bytes: 1 });
      await show(`::file[plan.pdf]{ref=${HERE}}`);
      answers(new ApiError(404, { type: 'not_found', status: 404 }));
      expect(await press(type, more)).toBe(true);
      expect(opened).not.toHaveBeenCalled();
      expect(saved).toEqual([]);
      expect(box().querySelector('a')).toBeNull();
      expect(words()).toContain('Not available');
      // Whoever cannot see it change hears it.
      expect(document.activeElement).toBe(box().querySelector('.gone'));
    });
    it('is saved without leaving the page, and a picture opens beside it', async () => {
      answers({ inline: false });
      await show(`::file[plan.pdf]{ref=${HERE}}`);
      await press();
      expect(saved).toEqual([[url(HERE), '']]);
      expect(opened).not.toHaveBeenCalled();
      answers({ inline: true });
      await press();
      expect(opened).toHaveBeenCalledWith(url(HERE), '_blank');
      // Where the browser allows no new tab, it is saved.
      opened.mockReturnValue(null);
      await press();
      expect(saved).toHaveLength(2);
    });
    it('without a connection: it stays, and says why', async () => {
      answers(new ApiError(0, { detail: 'Could not reach the server.' }));
      await show(`::file[plan.pdf]{ref=${HERE}}`);
      await press();
      expect(box().querySelector('a')).not.toBeNull();
      expect(toasts.items.at(-1).message).toContain("plan.pdf wasn't opened");
    });
    it('leaves the menu of the browser and other links alone', async () => {
      await show(`::file[plan.pdf]{ref=${HERE}}`);
      expect(await press('auxclick', { button: 2 })).toBe(false);
    });
  });
});
