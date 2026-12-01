// Accessibility helpers for client-side navigation and dialogs.

const FIELD = 'input:not([type="hidden"]):not([disabled]), select:not([disabled]), textarea:not([disabled]), [contenteditable="true"]';
const FOCUSABLE = 'a[href], button:not([disabled]), [tabindex]:not([tabindex="-1"]), ' + FIELD;
const inHeader = (el, panel) => el.closest('header') && panel.contains(el.closest('header'));

/** The enabled primary action of a dialog: `.btn.primary` or a submit button. */
export function primaryAction(panel) {
  const candidates = [...panel.querySelectorAll('button.btn.primary, button[type="submit"], button[data-primary]')];
  return candidates.find((b) => !b.disabled && !inHeader(b, panel)) ?? null;
}

/**
 * Where focus goes when a dialog opens: `[data-autofocus]` (or `autofocus`),
 * else the first form field, else the primary action. For a destructive
 * confirmation with nothing to fill in, the safe button (Enter must not
 * delete). Never the × in the header: Enter there dismisses the dialog and
 * typing goes nowhere. Falls back to the panel itself.
 * @param {HTMLElement} panel
 * @returns {HTMLElement}
 */
export function dialogFocusTarget(panel) {
  const marked = panel.querySelector('[data-autofocus], [autofocus]');
  if (marked) return marked;
  const field = [...panel.querySelectorAll(FIELD)].find((el) => !inHeader(el, panel));
  if (field) return field;
  if (panel.querySelector('button.btn.danger:not([disabled])')) {
    const safe = [...panel.querySelectorAll('footer button:not([disabled])')].find((b) => !b.classList.contains('danger'));
    if (safe) return safe;
  }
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
