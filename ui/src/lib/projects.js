// Project vocabulary shared by every project screen.

/** Visibility values accepted by the API (`private` | `internal`). */
export const VISIBILITY = {
  private: { label: 'Members only', short: 'Members', icon: 'lock' },
  internal: { label: 'Everyone signed in', short: 'Signed-in users', icon: 'user' },
};

export const visibilityOf = (v) => VISIBILITY[v] ?? { label: v ?? 'Unknown', short: v ?? 'Unknown', icon: 'globe' };

export const ROLE_LABEL = { admin: 'Admin', member: 'Member', viewer: 'Viewer' };
