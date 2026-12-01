// How the overview presents the doctor's checks. The server's titles state
// the goal ("No failed jobs") whatever the outcome, which reads wrong next
// to a warning. Until the server sends per-status titles and an `action`,
// these maps say what was found and offer the next step. When a check
// carries `action` (even null), the server's wording is used as is.

/** Per check id and status: what was found. Missing entries fall back to the server's title. */
const TITLES = {
  public_url_https: { ok: 'Public URL uses HTTPS', warn: 'Public URL is not HTTPS (fine for local use)', fail: 'Public URL is not HTTPS' },
  secret_key: { ok: 'Secret key is set', warn: 'No secret key, so SSO providers can’t be saved' },
  trusted_proxy_hops: { ok: 'Client IP addresses are read correctly', warn: 'Client IP addresses may be wrong behind your proxy' },
  admins: { ok: 'More than one administrator', warn: 'Only one administrator', fail: 'No active administrator' },
  bootstrap_password: { ok: 'Bootstrap password retired', warn: 'Bootstrap password variable is still set', fail: 'Admin still uses the bootstrap password' },
  jobs_stuck: { ok: 'Background jobs are flowing', warn: 'Background jobs are slow to start', fail: 'Background jobs are stuck' },
  jobs_unhandled: { ok: 'Every queued job can run', fail: 'Some queued jobs can’t run on this version' },
  settings_readable: { ok: 'Stored settings are valid', warn: 'Some stored settings can’t be used' },
  jobs_failed: { ok: 'No failed jobs today', warn: 'Jobs failed in the last 24 hours' },
  migrations: { ok: 'Database schema is up to date', warn: 'Database is ahead of this server version', fail: 'Database schema is out of date' },
  maintenance_mode: { ok: 'Maintenance mode is off', warn: 'Maintenance mode is on' },
  signup_policy: { ok: 'Sign-up is restricted', warn: 'Anyone can create an account' },
};

/** Per check id: the console action that fixes a problem (only offered when not ok). */
const ACTIONS = {
  admins: { label: 'Promote someone', href: '/admin/users' },
  bootstrap_password: { fail: { label: 'Change your password', href: '/settings/security' } },
  jobs_stuck: { label: 'See running jobs', href: '/admin/jobs?status=running' },
  jobs_unhandled: { label: 'Review queued jobs', href: '/admin/jobs?status=queued' },
  settings_readable: { label: 'Review settings', href: '/admin/settings' },
  jobs_failed: { label: 'Review failed jobs', href: '/admin/jobs?status=failed' },
  maintenance_mode: { label: 'Manage maintenance', href: '/admin/settings#maintenance' },
  signup_policy: { label: 'Restrict sign-up', href: '/admin/settings#signup' },
};

const isLocalHref = (h) => typeof h === 'string' && /^\/(?![/\\])/.test(h);

/** `{ title, action }` for a check, preferring the server's per-status wording when it provides it. */
export function presentCheck(check) {
  if ('action' in check) {
    const a = check.action;
    return { title: check.title, action: a && isLocalHref(a.href) && a.label ? a : null };
  }
  const title = TITLES[check.id]?.[check.status] ?? check.title;
  if (check.status === 'ok') return { title, action: null };
  const entry = ACTIONS[check.id];
  const action = entry ? (entry.label ? entry : (entry[check.status] ?? null)) : null;
  return { title, action };
}

/**
 * The docs link for a check, or null. `root` comes from the server (a
 * `docs_url` on /meta or /instance); without one there is no link, rather
 * than one that may not exist for this version.
 */
export function docsUrl(path, root) {
  if (typeof root !== 'string' || !/^https:\/\/[^/\\]/.test(root)) return null;
  if (typeof path !== 'string' || !/^[\w./-]+(#[\w-]+)?$/.test(path) || path.includes('..')) return null;
  return root.replace(/\/?$/, '/') + path;
}
