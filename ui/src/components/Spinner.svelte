<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  let { size = 16, label } = $props();
</script>

<svg class="spinner" width={size} height={size} viewBox="0 0 24 24" role={label ? 'status' : undefined} aria-label={label} aria-hidden={label ? undefined : 'true'}>
  <circle cx="12" cy="12" r="9" fill="none" stroke="currentColor" stroke-opacity="0.22" stroke-width="2.5" />
  <path d="M21 12a9 9 0 0 0-9-9" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" />
</svg>

<style>
  .spinner {
    flex: none;
    animation: spin 0.8s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .spinner {
      animation-duration: 2.4s;
    }
  }
</style>
