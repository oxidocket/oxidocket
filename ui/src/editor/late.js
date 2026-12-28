// SPDX-License-Identifier: MPL-2.0

/** The editor, for what is there before it: it comes with all it takes to show a text. */
export const loadEditor = async () => (await import('./RichEditor.svelte')).default;
