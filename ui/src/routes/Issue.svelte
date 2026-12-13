<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // /issues/KEY-123: the issue on its own page.
  import IssueDetail from '../issues/detail/IssueDetail.svelte';

  /** @type {{ params: { key: string } }} */
  let { params } = $props();
  const key = $derived(params.key.toUpperCase());
</script>

<div class="page issue-page">
  {#key key}
    <IssueDetail issueKey={key} mode="page" />
  {/key}
</div>

<style>
  .issue-page {
    max-width: 1240px;
  }
</style>
