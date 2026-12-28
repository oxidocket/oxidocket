// SPDX-License-Identifier: MPL-2.0

// Accessibility helpers for client-side navigation and dialogs.
import { tick } from 'svelte';

const FIELD = 'input:not([type="hidden"]):not([disabled]), select:not([disabled]), textarea:not([disabled]), [contenteditable="true"]';
// Fields you type into (not choices like radios and checkboxes).
const TEXT_FIELD =
  'input:not([type="hidden"]):not([type="radio"]):not([type="checkbox"]):not([type="button"]):not([type="submit"]):not([type="reset"]):not([type="range"]):not([type="color"]):not([type="file"]):not([disabled]), textarea:not([disabled]), [contenteditable="true"]';
const FOCUSABLE = 'a[href], button:not([disabled]), [tabindex]:not([tabindex="-1"]), ' + FIELD;
const inHeader = (el, panel) => el.closest('header') && panel.contains(el.closest('header'));

/** The enabled primary action of a dialog: `.btn.primary` or a submit button. */
export function primaryAction(panel) {
  const candidates = [...panel.querySelectorAll('button.btn.primary, button[type="submit"], button[data-primary]')];
  return candidates.find((b) => !b.disabled && !b.classList.contains('danger') && !inHeader(b, panel)) ?? null;
}

/**
 * Where focus goes when a dialog opens: `[data-autofocus]` (or `autofocus`),
 * else the first form field, else the primary action. A dialog with a danger
 * action focuses a text field if it has one, else the safe button: never a
 * radio or checkbox, where Enter submits the form and its danger action. Never the × in the header: Enter there dismisses the dialog and
 * typing goes nowhere. Falls back to the panel itself.
 * @param {HTMLElement} panel
 * @returns {HTMLElement}
 */
export function dialogFocusTarget(panel) {
  const marked = panel.querySelector('[data-autofocus], [autofocus]');
  if (marked) return marked;
  const visible = (sel) => [...panel.querySelectorAll(sel)].filter((el) => !inHeader(el, panel));
  // A destructive dialog: focus something to type into, or the safe button.
  // Never a radio or checkbox, whose Enter submits the form (and its danger
  // action) as surely as a button would.
  if (panel.querySelector('button.danger')) {
    const text = visible(TEXT_FIELD)[0];
    if (text) return text;
    const safe = visible('footer button:not([disabled])').find((b) => !b.classList.contains('danger'));
    if (safe) return safe;
    if (!panel.hasAttribute('tabindex')) panel.setAttribute('tabindex', '-1');
    return panel;
  }
  const field = visible(FIELD)[0];
  // A radio: the chosen one of its group (where Tab would land), else the first.
  if (field?.type === 'radio' && field.name) {
    const group = visible(`input[type="radio"]`).filter((r) => r.name === field.name && r.form === field.form);
    return group.find((r) => r.checked) ?? field;
  }
  if (field) return field;
  const primary = primaryAction(panel);
  if (primary) return primary;
  const any = [...panel.querySelectorAll(FOCUSABLE)].find((el) => !inHeader(el, panel));
  if (any) return any;
  if (!panel.hasAttribute('tabindex')) panel.setAttribute('tabindex', '-1');
  return panel;
}

/**
 * After a route change, move focus to the page's h1 (so screen readers
 * announce the new page and keyboard users start at the top), or to the
 * container while the heading hasn't rendered yet.
 * @param {HTMLElement|null} root
 * @returns {HTMLElement|null} the element that received focus
 */
export function focusPageHeading(root) {
  if (!root) return null;
  const target = root.querySelector('h1') ?? root;
  if (!target.hasAttribute('tabindex')) target.setAttribute('tabindex', '-1');
  target.focus({ preventScroll: true });
  return target;
}

/** The same on a new screen: when its heading comes later, it gets the focus then, unless someone went on. */
export function arriveAtHeading(root) {
  if (focusPageHeading(root) !== root || !root) return;
  const late = new MutationObserver(() => {
    const isWaiting = document.activeElement === root;
    if (isWaiting && !root.querySelector('h1')) return;
    late.disconnect();
    if (isWaiting) focusPageHeading(root);
  });
  late.observe(root, { childList: true, subtree: true });
}

/** The page below the shell: gets focus when what had it is gone for good. */
export const pageMain = () => document.getElementById('main');

/** Once what had the focus is gone with the part of the page it was in: focus `find()`, unless someone went on. @param {() => HTMLElement | null | undefined} find */
export async function goBackTo(find) {
  await tick();
  // Safari gives a button that is clicked no focus: it falls to the page.
  if ([document.body, pageMain()].includes(document.activeElement)) find()?.focus({ preventScroll: true });
}

/**
 * Give focus back to `el`, or to the page when it is gone or in a part that is
 * switched off. A disabled button is only busy: whoever disabled it sees to it.
 * @param {HTMLElement | null | undefined} el
 */
export function giveFocus(el) {
  if (!el || (el.isConnected && /** @type {any} */ (el).disabled)) return;
  (el.isConnected && !el.closest('[inert]') ? el : pageMain())?.focus({ preventScroll: true });
}
