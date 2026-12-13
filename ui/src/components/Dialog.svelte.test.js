// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import DialogHarness from './__fixtures__/DialogHarness.svelte';

// jsdom has <dialog> but not its modal behaviour. Model what browsers do on
// showModal(): open it and focus the first focusable element (the ×).
beforeAll(() => {
  HTMLDialogElement.prototype.showModal = function () {
    this.setAttribute('open', '');
    this.querySelector('button, input, select, textarea, a[href]')?.focus();
  };
  HTMLDialogElement.prototype.close = function () {
    this.removeAttribute('open');
    this.dispatchEvent(new Event('close'));
  };
});

let component;
afterEach(() => {
  if (component) unmount(component);
  component = null;
  document.body.replaceChildren();
});

function open(props) {
  const state = $state({ open: false, ...props });
  component = mount(DialogHarness, { target: document.body, props: state });
  flushSync();
  state.open = true;
  flushSync();
  return state;
}
const focused = () => document.activeElement;

describe('Dialog', () => {
  it('opens with focus in the field, not on the close button', () => {
    open({ mode: 'field' });
    expect(focused().tagName).toBe('INPUT');
    expect(focused().getAttribute('aria-label')).not.toBe('Close');
  });

  it('Enter in its only field runs the primary action instead of dismissing', () => {
    const onsave = vi.fn();
    const state = open({ mode: 'field', onsave });
    const input = focused();
    input.value = 'Open bugs';
    input.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
    flushSync();
    expect(onsave).toHaveBeenCalledWith('Open bugs');
    expect(state.open).toBe(true);
  });

  it('a destructive confirmation starts on the safe button', () => {
    open({ mode: 'danger' });
    expect(focused().textContent.trim()).toBe('Cancel');
  });
});
