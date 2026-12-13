<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Below the sign-in form: a link to self-registration when the server takes
  // sign-ups, and a first-run note while the instance has no accounts at all.
  // Both come from public endpoints and reveal nothing about any account.
  import Icon from '../../components/Icon.svelte';
  import { api } from '../../lib/api.js';

  let signupOpen = $state(false);
  let setupRequired = $state(false);
  $effect(() => {
    api
      .get('/auth/signup', { auth: false })
      .then((s) => (signupOpen = !!s?.enabled))
      .catch(() => {});
    api
      .get('/auth/setup', { auth: false })
      .then((s) => (setupRequired = !!s?.setup_required))
      .catch(() => {});
  });
</script>

{#if setupRequired}
  <div class="setup" role="status">
    <Icon name="wrench" size={16} />
    <div>
      <strong>This server isn't set up yet.</strong>
      <p>
        There are no accounts, so nobody can sign on. An administrator creates the first one on the server with
        <code>oxidocket create-admin &lt;username&gt;</code>, or by starting it with <code>OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD</code> set.
      </p>
    </div>
  </div>
{:else if signupOpen}
  <p class="signup">New here? <a href="/signup">Create an account</a></p>
{/if}

<style>
  .setup {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    padding: var(--space-3);
    border-radius: var(--radius-sm);
    background: var(--warn-soft);
    color: var(--warn);
    font-size: var(--text-sm);
  }
  .setup :global(.icon) {
    flex: none;
    margin-top: 3px;
  }
  .setup p {
    margin-top: var(--space-1);
    color: var(--text);
  }
  .setup code {
    overflow-wrap: anywhere;
  }
  .signup {
    color: var(--text-muted);
    font-size: var(--text-sm);
    text-align: center;
  }
</style>
