// SPDX-License-Identifier: MPL-2.0

import { toast } from '../state/toasts.svelte.js';

/** Copy text and confirm with a toast. Returns whether it worked. */
export async function copyText(text, what = 'Copied') {
  try {
    await navigator.clipboard.writeText(text);
    toast.success(what);
    return true;
  } catch {
    toast.error('Copy failed. Select the text and copy it manually.');
    return false;
  }
}
