// SPDX-License-Identifier: MPL-2.0

// Shell UI state. Sidebar collapse is a per-device convenience, so it lives
// in localStorage rather than server preferences.
const KEY = 'oxidocket.sidebar';

function read() {
  try {
    return localStorage.getItem(KEY) === 'collapsed';
  } catch {
    return false;
  }
}

export const ui = $state({
  sidebarCollapsed: read(),
  mobileNavOpen: false,
  paletteOpen: false,
  helpOpen: false,
  /** Asks the projects screen to open its create dialog once it is showing. */
  createProjectPending: false,
});

export function toggleSidebar() {
  if (matchMedia('(max-width: 900px)').matches) {
    ui.mobileNavOpen = !ui.mobileNavOpen;
    return;
  }
  ui.sidebarCollapsed = !ui.sidebarCollapsed;
  try {
    localStorage.setItem(KEY, ui.sidebarCollapsed ? 'collapsed' : 'expanded');
  } catch {
    /* storage blocked: state just won't persist */
  }
}
