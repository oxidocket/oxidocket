// Project vocabulary shared by every project screen.

/** Visibility values accepted by the API (`private` | `internal`). */
export const VISIBILITY = {
  private: { label: 'Members only', short: 'Members', icon: 'lock' },
  internal: { label: 'Everyone signed in', short: 'Signed-in users', icon: 'user' },
};

const warned = new Set();

/** Display info for a visibility value. Unknown values (contract drift) warn once in development. */
export function visibilityOf(v) {
  if (VISIBILITY[v]) return VISIBILITY[v];
  if (import.meta.env?.DEV && !warned.has(v)) {
    warned.add(v);
    console.warn(`Unknown project visibility "${v}"; update VISIBILITY in lib/projects.js.`);
  }
  return { label: v ?? 'Unknown', short: v ?? 'Unknown', icon: 'globe' };
}

export const ROLE_LABEL = { admin: 'Admin', member: 'Member', viewer: 'Viewer' };
