// SPDX-License-Identifier: MPL-2.0

import { confirmAction } from './confirm.svelte.js';
import { anythingUnsaved, lostFiles } from './leaveGuard.js';
import { navigate } from './nav.svelte.js';
import { logout } from './session.svelte.js';

/**
 * Someone chose to sign out. That deletes what is not saved in this tab (the
 * next person must not see it), so it asks first. A session that ends by
 * itself goes other ways and asks nothing (`endSession`).
 * @param {string} [to] where to go then
 * @returns {Promise<boolean>} whether they are signed out
 */
export async function signOut(to) {
  if (anythingUnsaved()) {
    const yes = await confirmAction({ title: 'Sign out without saving?', body: `What you wrote in this tab and did not save will be deleted. ${lostFiles()}`.trim(), confirmLabel: 'Sign out', cancelLabel: 'Stay signed on', danger: true });
    if (!yes) return false;
  }
  // Signed out here either way (see logout).
  await logout().catch(() => {});
  if (to) navigate(to, { force: true });
  return true;
}
