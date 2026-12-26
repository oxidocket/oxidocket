// SPDX-License-Identifier: MPL-2.0

// A file named in a text is opened only after a look at whether it is still
// there for you: the address of one that is not shows an answer for programs.
import { api } from '../lib/api.js';
import { contentUrl } from '../lib/attachments.js';
import { failToast } from '../state/issues.svelte.js';
import { fileLost } from '../state/references.svelte.js';
import { toast } from '../state/toasts.svelte.js';

/** @param {string} id @param {string} name what the text calls it @param {{ says?: boolean }} options `says`: say it if it is not there, for a place that does not show that */
export async function openFile(id, name, { says = false } = {}) {
  let file;
  try {
    file = await api.get(`/attachments/${id}`);
  } catch (e) {
    if (e?.status === 404) {
      fileLost(id);
      if (says) toast.error(`${name || 'The file'} is not available`);
    } else failToast(`${name || 'The file'} wasn't opened`, e);
    return;
  }
  // The browser shows some pictures itself. Where it allows no new tab, they
  // are saved like everything else, and nobody loses the page they are on.
  const tab = file.inline && window.open(contentUrl(id), '_blank');
  if (tab) return void (tab.opener = null);
  const a = document.createElement('a');
  a.href = contentUrl(id);
  a.download = '';
  a.click();
}
