// SPDX-License-Identifier: MPL-2.0

// What search offers other screens.
//
// OqlEditor is a drop-in for a <Textarea> holding OQL (syntax colours,
// suggestions at the caret, live validation, "did you mean" fixes). For a
// board's filter, after a failed save:
//
//   import { OqlEditor, oqlFieldProps } from '../search/index.js';
//   <OqlEditor label="Query" bind:value={form.oql} {...oqlFieldProps(saveError, 'filter_oql')} />
//
// The server's refusals (invalid OQL with its position, and the hard-WIP
// refusals: viewer-dependent, related data, over budget) then show inline.
export { default as OqlEditor } from './OqlEditor.svelte';
export { default as OqlHelp } from './OqlHelp.svelte';
export { oqlFieldProps } from '../lib/oql/edit.js';
