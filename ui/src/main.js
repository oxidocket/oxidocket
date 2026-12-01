import './styles/base.css';
import { mount } from 'svelte';
import App from './App.svelte';

// Dev-only mock API (VITE_MOCK=1 npm run dev). Both conditions are replaced at
// build time, so production bundles contain neither the branch nor the chunk.
if (import.meta.env.DEV && import.meta.env.VITE_MOCK === '1') {
  const { installMock } = await import('./mock/index.js');
  installMock();
}

mount(App, { target: document.getElementById('app') });
