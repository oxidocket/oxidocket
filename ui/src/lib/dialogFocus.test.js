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
  });
});
