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

const options = () => [...document.querySelectorAll('.opt')].map((o) => o.textContent.trim());
const text = () => document.body.textContent.replace(/\s+/g, ' ');
const owner = { ...person, isOwner: true, isNew: true, reason: 'new', localId: 'n' };

it('says what happens to a space without a choice, and offers no account that is not there', () => {
  const onchange = show({ person: owner });
  expect(options()).toEqual(['Create an inactive placeholder for them', 'Another account']);
  expect(checked()).toEqual([true, false]);
  expect(text()).toContain('No account here was recognized as theirs');
  expect(text()).toContain('nobody can sign on to until an administrator activates it and sets a password');
  expect(onchange).not.toHaveBeenCalled();
});
it('goes back to no choice', () => {
  const onchange = show({ person: owner, value: 'o', account: { id: 'o', username: 'other', display_name: 'Other' } });
  expect(checked()).toEqual([false, true]);
  expect(text()).not.toContain('nobody can sign on to');
  radios()[0].click();
  expect(onchange).toHaveBeenCalledExactlyOnceWith('');
});
it('offers nothing where the space can only go back', () => {
  show({ person: { ...owner, isNew: false, isFixed: true, reason: 'matched' } });
  expect(radios()).toEqual([]);
  expect(document.querySelector('[type=search]')).toBeNull();
  expect(text()).toContain('The personal project goes back to grace, the account it was exported from.');
});
it('asks for an administrator all the same', () => {
  const onchange = show({ person: { ...owner, isNew: false, isFixed: true, reason: 'matches_admin' } });
  expect(options()).toEqual(['Use the existing account grace']);
  expect(checked()).toEqual([false]);
  expect(text()).toContain('The personal project would go to that administrator');
  radios()[0].click();
  expect(onchange).toHaveBeenCalledExactlyOnceWith('n');
});
it('says that only of the owner of a space', () => {
  show({ value: 'create' });
  expect(text()).not.toContain('The personal project');
});
it('shows the email address of someone new, and none of an account that is not there', () => {
  show({ person: { ...owner, email: 'grace@example.test' } });
  expect(document.querySelector('.emails').textContent).toBe('In the archive: grace@example.test');
});
