<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // What a sign-in change would do, from the server's dry run (see
  // impactVerdict): blocked (with the reason), or how many people lose their
  // way in. `verdict` null means the check is still running.
  import Icon from '../../../components/Icon.svelte';
  import Skeleton from '../../../components/Skeleton.svelte';
  import { plural } from '../lib/text.js';

  /** @type {{ verdict: { blocked: boolean, affected: number|null, admins: number|null, reason: string } | null, until?: string }} */
  let { verdict, until = '' } = $props();
</script>

{#if !verdict}
  <div aria-busy="true" aria-label="Checking who would be affected"><Skeleton lines={2} /></div>
{:else if verdict.blocked}
  <div class="adm-note danger" role="alert"><Icon name="alert" size={16} /><span>{verdict.reason}</span></div>
{:else if verdict.affected}
  <p>
    <strong>{plural(verdict.affected, 'person', 'people')}</strong>{verdict.admins ? `, including ${plural(verdict.admins, 'administrator')},` : ''}
    {verdict.affected === 1 ? 'loses' : 'lose'} their only way to sign on{until ? ` ${until}` : ''}. This includes accounts linked to a provider they haven't signed on through yet.
  </p>
{:else}
  <p>Nobody loses their way to sign on.</p>
{/if}
