// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// The token dialogs against the mock API: what they say when the server refuses.
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { modelModals } from '../../components/__fixtures__/modal.js';
import { api } from '../../lib/api.js';
import { formatDate } from '../../lib/format.js';
import { installMock } from '../../mock/index.js';
import { session } from '../../state/session.svelte.js';
import { toasts } from '../../state/toasts.svelte.js';
import { loadTokens, tokens } from '../../state/tokens.svelte.js';
import Tokens from './Tokens.svelte';

const realFetch = window.fetch;
beforeAll(async () => {
  modelModals();
  vi.spyOn(console, 'info').mockImplementation(() => {});
  window.fetch = vi.fn();
  await installMock();
  await api.post('/auth/login', { username: 'ada', password: 'oxidocket' });
  Object.assign(session, { status: 'authed', user: await api.get('/me'), switchedTo: null });
});
afterAll(() => {
  window.fetch = realFetch;
  vi.restoreAllMocks();
});

let component;
beforeEach(async () => {
  document.body.innerHTML = '<main id="main" tabindex="-1"></main>';
  component = mount(Tokens, { target: document.getElementById('main'), props: { query: {} } });
  await loadTokens({ force: true });
  flushSync();
});
afterEach(() => unmount(component));

const button = (name) => [...document.querySelectorAll('button')].find((b) => (b.getAttribute('aria-label') ?? b.textContent.trim()) === name);
const click = (name) => (button(name).click(), flushSync());
const dialog = () => document.querySelector('dialog[open]');
const alerts = () => [...dialog().querySelectorAll('[role="alert"]')].map((e) => e.textContent.trim());
const set = (el, value) => {
  el.value = value;
  el.dispatchEvent(new Event(el.tagName === 'SELECT' ? 'change' : 'input', { bubbles: true }));
  flushSync();
};
const submit = () => (dialog().querySelector('form').dispatchEvent(new Event('submit', { cancelable: true })), flushSync());
const BUSY = 'The server is busy; retry shortly';

describe('a busy server', () => {
  it('is reported in the create dialog, which keeps what was entered', async () => {
    click('Create token');
    set(dialog().querySelector('input:not([type="checkbox"])'), 'Deploy');
    window.oxidocketMock.overload(1);
    submit();
    await vi.waitFor(() => expect(alerts()).toEqual([BUSY]));
    expect(toasts.items).toHaveLength(0);
    expect(dialog().querySelector('input:not([type="checkbox"])').value).toBe('Deploy');
    submit();
    expect(alerts()).toEqual([]);
    await vi.waitFor(() => expect(dialog().querySelector('.secret')).toBeTruthy());
  });
  it('is reported in the edit and revoke dialogs, and forgotten when they open again', async () => {
    click('Change expiry of Nightly backup');
    set(dialog().querySelector('select'), '30');
    window.oxidocketMock.overload(1);
    submit();
    await vi.waitFor(() => expect(alerts()).toEqual([BUSY]));
    expect(dialog().querySelector('select').value).toBe('30');
    click('Cancel');
    click('Change expiry of Nightly backup');
    expect(alerts()).toEqual([]);
    click('Cancel');
    click('Revoke Nightly backup');
    window.oxidocketMock.overload(1);
    click('Revoke token');
    await vi.waitFor(() => expect(alerts()).toEqual([BUSY]));
    click('Cancel');
  });
});

describe('access for agents', () => {
  const box = (id) => dialog().querySelector(`input[value="${id}"]`);
  const toggle = (id) => (box(id).click(), flushSync());

  const summary = () => [...document.getElementById('token-summary').parentElement.querySelectorAll('li')].map((li) => li.textContent);

  it('is off to begin with', () => {
    click('Create token');
    const boxes = [...dialog().querySelectorAll('[aria-describedby="mcp-help"] input')];
    expect(boxes).toHaveLength(11);
    expect(boxes.filter((b) => b.checked)).toEqual([]);
    expect(box('spaces.include').checked).toBe(false);
  });
  it('has one switch for personal projects, for REST and for agents', () => {
    click('Create token');
    expect(box('read').checked).toBe(true);
    expect(box('spaces.include').disabled).toBe(false);
    toggle('spaces.include');
    // With nothing that reaches them it is taken back, not kept for later.
    toggle('read');
    expect([box('spaces.include').disabled, box('spaces.include').checked]).toEqual([true, false]);
    toggle('issues.read');
    expect(box('spaces.include').disabled).toBe(true);
    toggle('pages.read');
    expect([box('spaces.include').disabled, box('spaces.include').checked]).toEqual([false, false]);
  });
  it('includes reading pages where that is needed', () => {
    click('Create token');
    toggle('pages.update');
    expect([box('pages.read').checked, box('pages.read').disabled]).toEqual([true, true]);
    toggle('pages.update');
    expect([box('pages.read').checked, box('pages.read').disabled]).toEqual([true, false]);
  });
  it('is summed up with the rest before the token is created', () => {
    click('Create token');
    expect(summary()[0]).toMatch(/^Read everything that you can, over the REST API/);
    expect(summary()[2]).toMatch(/not even in yours/);
    toggle('pages.search');
    toggle('spaces.include');
    expect(summary()[1]).toBe('As an agent (MCP): search pages.');
    expect(summary()[2]).toMatch(/also in your personal project/);
    toggle('read');
    expect(summary()[0]).toBe('Nothing over the REST API.');
  });
  it('is said in the list only of tokens that agents have a use for', () => {
    const token = tokens.items.find((t) => t.name === 'Nightly backup');
    const badges = (scopes, mcp_grants) => {
      Object.assign(token, { scopes, mcp_grants, expires_at: null });
      flushSync();
      const row = [...document.querySelectorAll('li.row')].find((li) => li.querySelector('strong').textContent === token.name);
      return [...row.querySelector('.what').children].slice(2).map((e) => e.textContent.trim());
    };
    expect(badges(['read'], ['spaces.include'])).toEqual(['read', 'spaces.include']);
    expect(badges(['read'], ['pages.read', 'spaces.include'])).toEqual(['read', 'MCP', 'pages.read', 'spaces.include']);
    expect(badges(['mcp'], ['pages.read'])).toEqual(['MCP only', 'pages.read']);
  });
  it('is named by what it is for', () => {
    click('Create token');
    const names = [...dialog().querySelectorAll('[role="group"]')].map((g) => document.getElementById(g.getAttribute('aria-labelledby')).textContent);
    expect(names).toEqual(['Issues', 'Pages', 'People']);
    expect(box('spaces.include').closest('label').textContent).toMatch(/even if it is private/);
  });
});

describe('a refused expiry', () => {
  it('is explained with a local date, not the timestamp of the server', async () => {
    const token = tokens.items.find((t) => t.name === 'Nightly backup');
    click('Change expiry of Nightly backup');
    set(dialog().querySelector('select'), '365');
    window.oxidocketMock.saveSettings({ max_token_lifetime_days: 30, existing_tokens: { action: 'keep' } });
    submit();
    await vi.waitFor(() => expect(alerts()).toHaveLength(1));
    expect(alerts()[0]).toContain(formatDate(new Date(Date.parse(token.created_at) + 30 * 864e5).toISOString()));
    expect(alerts()[0]).not.toMatch(/T\d\d:|Z\b/);
  });
});
