// SPDX-License-Identifier: MPL-2.0
// @vitest-environment jsdom
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, expect, it, vi } from 'vitest';
import PersonChoice from './PersonChoice.svelte';

const person = { archiveId: 'a', username: 'grace', name: 'Grace', email: null, reason: 'matched', message: '', localId: 'l', localUsername: 'grace', localEmail: null, matchedBy: 'username', emailDiffers: false };
let app;
afterEach(() => unmount(app));
const show = (props) => {
  const onchange = vi.fn();
  app = mount(PersonChoice, { target: document.body, props: { person, value: '', onchange, ...props } });
  flushSync();
  return onchange;
};
const radios = () => [...document.querySelectorAll('[type=radio]')];
const checked = () => radios().map((r) => r.checked);

it.each([['', [true, false, false]], ['create', [false, true, false]]])('"Another account" without one leads to the search, and leaves the choice as it was (%j)', (value, before) => {
  const onchange = show({ value });
  expect(checked()).toEqual(before);
  radios()[2].click();
  flushSync();
  expect(checked()).toEqual(before);
  expect(document.activeElement).toBe(document.querySelector('[type=search]'));
  expect(onchange).not.toHaveBeenCalled();
});
it('takes the account that was picked before', () => {
  const account = { id: 'o', username: 'other', display_name: 'Other' };
  const onchange = show({ value: 'create', account });
  radios()[2].click();
  expect(onchange).toHaveBeenCalledExactlyOnceWith('o', account);
});
