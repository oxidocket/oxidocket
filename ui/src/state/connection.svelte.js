// SPDX-License-Identifier: MPL-2.0

// Whether we can reach the server: the browser's online/offline events plus
// what our own requests see (lib/connection.js has the rules). The shell
// shows a quiet notice while either says no (shell/ConnectionStatus.svelte).
import { connectionAfter } from '../lib/connection.js';
import { onReachability } from '../lib/api.js';

export const connection = $state({ online: typeof navigator === 'undefined' ? true : navigator.onLine, unreachable: false });

function apply(event) {
  const next = connectionAfter(connection, event);
  connection.online = next.online;
  connection.unreachable = next.unreachable;
}

let started = false;
/** Start following the connection (once per page). */
export function followConnection() {
  if (started || typeof window === 'undefined') return;
  started = true;
  window.addEventListener('online', () => apply('online'));
  window.addEventListener('offline', () => apply('offline'));
  onReachability((ok) => apply(ok ? 'fetch-ok' : 'fetch-failed'));
}
