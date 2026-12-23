// SPDX-License-Identifier: MPL-2.0

/**
 * jsdom has <dialog> but not its modal behavior. Model what browsers do on
 * showModal(): open it and focus the first focusable element (the ×).
 */
export function modelModals() {
  HTMLDialogElement.prototype.showModal = function () {
    this.setAttribute('open', '');
    this.querySelector('button, input, select, textarea, a[href]')?.focus();
  };
  HTMLDialogElement.prototype.close = function () {
    this.removeAttribute('open');
    this.dispatchEvent(new Event('close'));
  };
}
