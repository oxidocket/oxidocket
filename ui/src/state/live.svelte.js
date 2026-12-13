// SPDX-License-Identifier: MPL-2.0

// The app's realtime connection (see lib/live.js). Any screen, the boards
// included, follows topics with:
//
//   $effect(() => live.subscribe([`project:${id}`], (ev) => { ... }));
//
// Handlers get `{ topic, kind, data }` events plus `{ kind: 'resync' }` (refetch
// what you show) and `{ kind: 'revoked' }` (access lost). `liveState.status`
// is 'idle' | 'connecting' | 'live' | 'reconnecting' | 'revoked'.
import { createLive } from '../lib/live.js';
import { api } from '../lib/api.js';

export const liveState = $state({ status: 'idle' });

// A revoked stream or a 401 may mean the session itself ended (signed out
// elsewhere, token revoked): ask the server. A 401 from /me takes the app to
// sign-in through the API client's unauthorized handler; otherwise only a
// topic was lost and the screens showing it deal with that.
const checkSession = () => api.get('/me').catch(() => {});

export const live = createLive({
  onStatus: (s) => {
    liveState.status = s;
    if (s === 'revoked') checkSession();
  },
  onUnauthorized: checkSession,
});
