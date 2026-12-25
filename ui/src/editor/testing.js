// SPDX-License-Identifier: MPL-2.0

/** jsdom has no layout; ProseMirror asks where the caret is to scroll to it. */
export function fakeLayout() {
  globalThis.ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
  globalThis.ClipboardEvent ??= class extends Event {};
  for (const type of [Range, Element]) {
    type.prototype.getClientRects = () => [new DOMRect(0, 0, 0, 0)];
    type.prototype.getBoundingClientRect ??= () => new DOMRect(0, 0, 0, 0);
  }
}
