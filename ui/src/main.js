// SPDX-License-Identifier: MPL-2.0

import './styles/base.css';
import { mount } from 'svelte';
import App from './App.svelte';

// Dev-only mock API: VITE_MOCK=1 simulates the whole API; VITE_MOCK=fallback
// simulates only operations the running server lacks. Both conditions are replaced at
// build time, so production bundles contain neither the branch nor the chunk.
if (import.meta.env.DEV && ['1', 'fallback'].includes(import.meta.env.VITE_MOCK)) {
  const { installMock } = await import('./mock/index.js');
  await installMock({ fallback: import.meta.env.VITE_MOCK === 'fallback' });
}

mount(App, { target: document.getElementById('app') });
