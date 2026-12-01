// Accessibility helpers for client-side navigation.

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
