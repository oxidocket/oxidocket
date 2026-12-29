// SPDX-License-Identifier: MPL-2.0

// Public instance information (GET /instance): name, logo, banner and
// maintenance state. The sign-on page and the shell brand themselves from it;
// signed-in screens follow `settings.updated` on the `instance` SSE topic
// (see shell/InstanceNotices.svelte) and refetch.
import { api, onMaintenance, setInstanceName } from '../lib/api.js';
import { toast } from './toasts.svelte.js';
import { session } from './session.svelte.js';

export const DEFAULT_NAME = 'OxiDocket';

// The last name we saw, so the tab title and brand are right from the first
// frame instead of flipping from the default once GET /instance returns.
const NAME_KEY = 'oxidocket.instanceName';
function storedName() {
  try {
    return localStorage.getItem(NAME_KEY) || null;
  } catch {
    return null;
  }
}
const cachedName = () => storedName() ?? DEFAULT_NAME;
const HAD_CACHED_NAME = storedName() !== null;

/**
 * The instance status as far as the tab title cares: a cached name counts as
 * known, so titles are written at once instead of after GET /instance (a
 * rename is rare and corrects itself when the answer arrives).
 */
export const titleNameStatus = () => (HAD_CACHED_NAME ? 'ready' : instance.status);

export const instance = $state({
  /** @type {'idle'|'loading'|'ready'|'error'} */ status: 'idle',
  name: cachedName(),
  /** @type {string|null} */ logo_url: null,
  /** @type {{ message: string, severity: 'info'|'warning'|'critical', expires_at?: string|null } | null} */ banner: null,
  maintenance: { enabled: false, message: /** @type {string|null} */ (null), expected_end_at: /** @type {string|null} */ (null) },
  signup: { enabled: false, mode: 'off', allowed_domains: /** @type {string[]} */ ([]) },
  default_theme: 'dark',
  default_project_visibility: 'private',
  personal_spaces_enabled: true,
  public_access_enabled: false,
});

/** Take a GET /instance body. */
export function adoptInstance(info) {
  if (!info || typeof info !== 'object') return;
  Object.assign(instance, info, { name: info.name || DEFAULT_NAME, status: 'ready' });
  setInstanceName(instance.name);
  try {
    localStorage.setItem(NAME_KEY, instance.name);
  } catch {
    /* storage blocked: the default shows until the next load */
  }
}

/**
 * Maintenance mode is on and this user can't make changes: screens disable
 * their save actions (with `WRITES_PAUSED` as the explanation).
 */
export const writesPaused = () => !!instance.maintenance?.enabled && !session.user?.is_admin;
export const WRITES_PAUSED = 'Changes are paused for maintenance. You can save again once it ends.';

let inflight = null;
/** Load once; `force` refetches (after a change event or a maintenance 503). */
export function loadInstance({ force = false } = {}) {
  if (inflight) return inflight;
  if (instance.status === 'ready' && !force) return Promise.resolve();
  if (instance.status !== 'ready') instance.status = 'loading';
  inflight = api
    .get('/instance', { auth: false, anyone: true })
    .then(adoptInstance)
    // Branding is decoration: on failure keep the defaults (or the last values).
    .catch(() => instance.status !== 'ready' && (instance.status = 'error'))
    .finally(() => (inflight = null));
  return inflight;
}

// A write refused by maintenance mode: say so once (the claim absorbs the
// screen's own error toast for the same message), and refresh the notice.
onMaintenance((err) => {
  toast.info(err.message, { duration: 9000, claim: true });
  loadInstance({ force: true });
});
