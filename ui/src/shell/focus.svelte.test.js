// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// Where focus goes when what had it disappears.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import ConfirmHost from './ConfirmHost.svelte';
import InstanceBanner from '../components/InstanceBanner.svelte';
import { modelModals } from '../components/__fixtures__/modal.js';
import { goBackTo } from '../lib/a11y.js';
import { confirmAction } from '../state/confirm.svelte.js';

beforeAll(modelModals);

let component;
beforeEach(() => {
  document.body.innerHTML = '<main id="main" tabindex="-1"></main><button id="save"></button>';
});
afterEach(() => unmount(component));
const press = (label) => {
  [...document.querySelectorAll('button')].find((b) => (b.getAttribute('aria-label') ?? b.textContent.trim()) === label).click();
  flushSync();
};

describe('focus', () => {
  it('returns from a confirmation to the element the caller names', async () => {
    component = mount(ConfirmHost, { target: document.body });
    // The button was disabled while something loaded, so nothing has focus now.
    const answer = confirmAction({ title: 'Expire?', returnFocus: () => document.getElementById('save') });
    flushSync();
    press('Cancel');
    expect(await answer).toBe(false);
    expect(document.activeElement.id).toBe('save');
  });
  it('goes to the page when what opened a dialog is gone', () => {
    component = mount(ConfirmHost, { target: document.body });
    const opener = document.getElementById('save');
    opener.focus();
    confirmAction({ title: 'Revoke?' });
    flushSync();
    opener.remove();
    press('Cancel');
    expect(document.activeElement.id).toBe('main');
  });

  it('goes to the page when what opened a dialog is switched off, but waits for a busy button', () => {
    component = mount(ConfirmHost, { target: document.body });
    const save = document.getElementById('save');
    const ask = (attribute) => {
      save.setAttribute(attribute, '');
      document.activeElement.blur();
      confirmAction({ title: 'Expire?', returnFocus: () => save });
      flushSync();
      press('Cancel');
      save.removeAttribute(attribute);
      return document.activeElement.id;
    };
    expect(ask('inert')).toBe('main');
    expect(ask('disabled')).not.toBe('main');
  });

  it('goes back to what opened a part that is gone, unless someone went on', async () => {
    const [main, save] = [document.getElementById('main'), document.getElementById('save')];
    // Safari gives a button that is clicked no focus: it falls to the page.
    for (const nobody of [() => document.activeElement.blur(), () => main.focus()]) {
      nobody();
      await goBackTo(() => save);
      expect(document.activeElement).toBe(save);
    }
    const field = document.body.appendChild(document.createElement('input'));
    field.focus();
    await goBackTo(() => save);
    expect(document.activeElement).toBe(field);
  });

  it('goes to the page when a notice is dismissed', async () => {
    const ondismiss = vi.fn();
    component = mount(InstanceBanner, { target: document.body, props: { banner: { severity: 'warning', message: 'Hi' }, ondismiss, dismissLabel: 'Dismiss' } });
    await vi.waitFor(() => (flushSync(), expect(document.querySelector('.banner')).not.toBeNull()));
    press('Dismiss');
    expect(ondismiss).toHaveBeenCalledOnce();
    expect(document.activeElement.id).toBe('main');
  });
});
