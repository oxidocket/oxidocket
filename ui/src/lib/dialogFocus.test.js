// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { dialogFocusTarget, primaryAction } from './a11y.js';

/** Build a dialog panel like Dialog.svelte renders: header (with ×), body, footer. */
function panel(body, footer = '') {
  const el = document.createElement('div');
  el.innerHTML = `<header><h2>Title</h2><button class="icon-btn" aria-label="Close">×</button></header><div class="body">${body}</div><footer>${footer}</footer>`;
  document.body.replaceChildren(el);
  return el;
}
const label = (el) => el?.getAttribute('aria-label') || el?.name || el?.textContent?.trim() || el?.tagName;

describe('dialogFocusTarget', () => {
  it('prefers an element marked data-autofocus, then autofocus', () => {
    expect(label(dialogFocusTarget(panel('<input name="a"><input name="b" data-autofocus>')))).toBe('b');
    expect(label(dialogFocusTarget(panel('<input name="a"><textarea name="t" autofocus></textarea>')))).toBe('t');
  });

  it('otherwise the first usable form field', () => {
    const p = panel('<input type="hidden" name="h"><input name="off" disabled><input type="checkbox" name="c"><input name="name">', '<button class="btn primary">Save</button>');
    expect(label(dialogFocusTarget(p))).toBe('c');
    expect(label(dialogFocusTarget(panel('<p>x</p><select name="s"></select>')))).toBe('s');
  });

  it('otherwise the primary action, never the close button', () => {
    const p = panel('<p>Start the sprint?</p>', '<button class="btn ghost">Cancel</button><button class="btn primary">Start sprint</button>');
    expect(label(dialogFocusTarget(p))).toBe('Start sprint');
  });

  it('for a destructive confirmation, the safe choice rather than the red button', () => {
    const p = panel('<p>Delete OXI-4?</p>', '<button class="btn ghost">Cancel</button><button class="btn danger">Delete issue</button>');
    expect(label(dialogFocusTarget(p))).toBe('Cancel');
  });

  it('a destructive form with only choices starts on the safe button (Enter must not submit it)', () => {
    // "Reset password": radios inside a form whose danger button submits it.
    const reset = panel(
      '<form id="reset-pw"><label><input type="radio" name="mode" value="generate" checked> Generate</label><label><input type="radio" name="mode" value="set"> Set one</label></form>',
      '<button class="btn ghost" type="button">Cancel</button><button class="btn danger" type="submit" form="reset-pw">Reset password</button>',
    );
    expect(label(dialogFocusTarget(reset))).toBe('Cancel');
    // "Sign Mia out everywhere?" with an option checkbox.
    const signOut = panel('<label><input type="checkbox" name="tokens"> Also revoke API tokens</label>', '<button class="btn ghost">Cancel</button><button class="btn danger">Sign out everywhere</button>');
    expect(label(dialogFocusTarget(signOut))).toBe('Cancel');
  });

  it('a disabled danger button still makes it a destructive dialog (Delete status, Delete type)', () => {
    const p = panel('<label><input type="radio" name="to" value="a"> Move issues to Backlog</label>', '<button class="btn ghost">Cancel</button><button class="btn danger" disabled>Delete status</button>');
    expect(label(dialogFocusTarget(p))).toBe('Cancel');
  });
  it('a destructive dialog with text to type focuses the text field', () => {
    const p = panel('<input type="checkbox" name="x"><input type="text" name="confirm">', '<button class="btn ghost">Cancel</button><button class="btn danger">Delete project</button>');
    expect(label(dialogFocusTarget(p))).toBe('confirm');
  });

  it('falls back to any focusable content, then the panel itself', () => {
    expect(label(dialogFocusTarget(panel('<a href="/x">Read more</a>')))).toBe('Read more');
    const bare = panel('<p>Nothing to do</p>');
    expect(dialogFocusTarget(bare)).toBe(bare);
  });
});

describe('primaryAction', () => {
  it('finds the enabled primary (or submit) button in the footer', () => {
    expect(label(primaryAction(panel('', '<button class="btn ghost">Cancel</button><button class="btn primary">Save filter</button>')))).toBe('Save filter');
    expect(primaryAction(panel('', '<button class="btn primary" disabled>Save</button>'))).toBeNull();
    expect(label(primaryAction(panel('', '<button type="submit" class="btn">Go</button>')))).toBe('Go');
    // A destructive submit is never "the primary action" Enter may trigger.
    expect(primaryAction(panel('', '<button type="submit" class="btn danger">Reset password</button>'))).toBeNull();
  });
});

describe('radio groups', () => {
  it('focuses the chosen radio of a group, as Tab would', () => {
    const p = panel('<input type="radio" name="carry" value="backlog"><input type="radio" name="carry" value="next" aria-label="next" checked>', '<button class="btn primary">Complete</button>');
    expect(dialogFocusTarget(p).value).toBe('next');
    const none = panel('<input type="radio" name="g" value="a"><input type="radio" name="g" value="b">');
    expect(dialogFocusTarget(none).value).toBe('a');
  });
});
