// SPDX-License-Identifier: MPL-2.0

/** As in Chromium, unlike jsdom: what has focus hears `focusout` while it is taken off the page. */
export function focusoutOnRemoval() {
  const { remove } = Element.prototype;
  Element.prototype.remove = function () {
    if (this.contains(document.activeElement)) document.activeElement.dispatchEvent(new FocusEvent('focusout', { bubbles: true }));
    remove.call(this);
  };
}
