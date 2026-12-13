// SPDX-License-Identifier: MPL-2.0

// Being offline: the browser's view (`navigator.onLine`) and ours (requests
// that could not reach the server). Pure; see connection.test.js.

/** @typedef {{ online: boolean, unreachable: boolean }} Connection */

/**
 * @param {Connection} state
 * @param {'online'|'offline'|'fetch-ok'|'fetch-failed'} event
 * @returns {Connection}
 */
export function connectionAfter(state, event) {
  switch (event) {
    case 'offline':
      return { ...state, online: false };
    case 'online':
      // The browser has a network again; the server may still be unreachable.
      return { ...state, online: true };
    case 'fetch-failed':
      return { ...state, unreachable: true };
    case 'fetch-ok':
      return state.unreachable || !state.online ? { online: true, unreachable: false } : state;
    default:
      return state;
  }
}

/**
 * Whether trying a failed save again may work: the network, a busy or failing
 * server. Not for refusals (4xx), maintenance (it has its own notice) or a
 * request never sent because the account changed.
 */
export function isRetryable(e) {
  if (!e || e.blocked || e.maintenance) return false;
  return e.status === 0 || e.status === 429 || e.status >= 500;
}
