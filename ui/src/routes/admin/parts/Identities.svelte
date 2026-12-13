<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // External (SSO) identities linked to an account. Rendered only when the
  // server offers /admin/users/{id}/identities (feature-detected).
  //
  // Lock-out guards: you can't link your own account (the server refuses it
  // too), unlinking is confirmed, and when the account is left with no way to
  // sign in the drawer says so and offers a password reset.
  import Button from '../../../components/Button.svelte';
  import Dialog from '../../../components/Dialog.svelte';
  import Icon from '../../../components/Icon.svelte';
  import Input from '../../../components/Input.svelte';
  import Select from '../../../components/Select.svelte';
  import Skeleton from '../../../components/Skeleton.svelte';
  import Lozenge from '../../../components/Lozenge.svelte';
  import { api, ApiError, itemsOf } from '../../../lib/api.js';
  import { toast } from '../../../state/toasts.svelte.js';
  import { explainUserError, SOURCE_LABELS } from '../lib/users.js';

  /**
   * @type {{ user: any, self: boolean, onchanged: (u: any) => void,
   *          onsigninmethod: () => void }}
   */
  let { user, self, onchanged, onsigninmethod } = $props();

  let items = $state([]);
  let status = $state('loading');
  const base = $derived(`/admin/users/${encodeURIComponent(user.id)}/identities`);
  const name = $derived(user.display_name || user.username);

  // From the account's sign-in methods (server): used, not used yet, or its provider is off.
  function identityState(i) {
    const methods = user.sign_in_methods;
    if (!Array.isArray(methods)) return null;
    const m = methods.find((x) => x.provider_id === i.provider_id);
    if (!m) return { tone: 'neutral', label: 'Provider is off' };
    return m.proven ? { tone: 'accent', label: 'Signed on with it' } : { tone: 'warn', label: 'Not used yet' };
  }

  function load() {
    api
      .get(base)
      .then((r) => ((items = itemsOf(r)), (status = 'ready')))
      .catch(() => (status = 'error'));
  }
  $effect(load);

  // ---- unlink (confirmed)
  let unlinkTarget = $state(null);
  let unlinking = $state(false);
  async function unlink() {
    unlinking = true;
    const i = unlinkTarget;
    try {
      const res = await api.delete(`${base}/${encodeURIComponent(i.provider_id)}`);
      items = items.filter((x) => x !== i);
      onchanged({ auth_source: 'local' });
      // The drawer refetches the account and says if it can no longer sign in.
      onsigninmethod();
      if (res?.sign_in_method !== 'none') toast.success(`Unlinked ${i.provider_name ?? 'the provider'}.`);
      unlinkTarget = null;
    } catch (e) {
      toast.error(explainUserError(e, 'unlink this identity'));
      unlinkTarget = null;
    } finally {
      unlinking = false;
    }
  }

  // ---- link
  let linkOpen = $state(false);
  let providers = $state([]);
  let providerId = $state('');
  let subject = $state('');
  let errors = $state({});
  let refusal = $state('');
  let linking = $state(false);
  async function openLink() {
    errors = {};
    refusal = '';
    subject = '';
    linkOpen = true;
    providers = itemsOf(await api.get('/admin/auth-providers').catch(() => []));
    providerId = providers[0]?.id ?? '';
  }
  async function link(e) {
    e.preventDefault();
    linking = true;
    errors = {};
    refusal = '';
    try {
      const created = await api.post(base, { provider_id: providerId, subject: subject.trim() });
      items = [created];
      onchanged({ auth_source: created.kind });
      onsigninmethod();
      linkOpen = false;
      toast.success(`Linked. ${name} now signs on with ${created.provider_name ?? 'that provider'}.`);
    } catch (err) {
      // 422: field errors or a refused link (e.g. your own account); 409: it would lock out every admin.
      // Field errors on the two fields show there; anything else (or a refusal) above the form.
      const fe = err instanceof ApiError ? err.fieldErrors : {};
      errors = { provider_id: fe.provider_id, subject: fe.subject };
      const rest = Object.entries(fe).filter(([k]) => k !== 'provider_id' && k !== 'subject');
      if (rest.length) refusal = rest.map(([k, m]) => `${k}: ${m.join(' ')}`).join(' ');
      else if (!fe.provider_id && !fe.subject) refusal = explainUserError(err, 'link this identity');
    } finally {
      linking = false;
    }
  }
</script>

<section class="adm-block" aria-labelledby="ud-sso">
  <div class="head">
    <h3 id="ud-sso">Single sign-on</h3>
    {#if status === 'ready' && !items.length && !self}<Button size="sm" variant="ghost" icon="chain" onclick={openLink}>Link identity</Button>{/if}
  </div>
  {#if status === 'loading'}
    <Skeleton lines={1} />
  {:else if status === 'error'}
    <p class="muted">Linked identities didn't load.</p>
  {:else if !items.length}
    <p class="muted">No external identity.{self ? ' You can’t link your own account; ask another administrator.' : ''}</p>
  {:else}
    <ul role="list">
      {#each items as i (i.provider_id)}
        {@const st = identityState(i)}
        <li>
          <div>
            <strong>{i.provider_name ?? 'Deleted provider'}</strong> <span class="muted">({SOURCE_LABELS[i.kind] ?? i.kind})</span>
            {#if st}<Lozenge tone={st.tone}>{st.label}</Lozenge>{/if}
            <span class="adm-sub mono">{i.subject}</span>
          </div>
          {#if !self}<Button size="sm" variant="ghost" onclick={() => (unlinkTarget = i)}>Unlink</Button>{/if}
        </li>
      {/each}
    </ul>
  {/if}
</section>

<Dialog open={!!unlinkTarget} onclose={() => (unlinkTarget = null)} size="sm" title="Unlink {unlinkTarget?.provider_name ?? 'this provider'}?">
  <p class="muted">
    {name} won't be able to sign on with {unlinkTarget?.provider_name ?? 'it'} any more. If the account has no password, they'll have no way to sign on until you reset it.
  </p>
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (unlinkTarget = null)}>Cancel</Button>
    <Button variant="danger" loading={unlinking} onclick={unlink}>Unlink</Button>
  {/snippet}
</Dialog>

<Dialog bind:open={linkOpen} title="Link an external identity" description="They'll sign on through the provider from now on. Their password is removed and they're signed out everywhere.">
  {#if refusal}<div class="adm-note danger refusal" role="alert"><Icon name="alert" size={16} /><span>{refusal}</span></div>{/if}
  {#if !providers.length}
    <p class="muted">No sign-on providers are configured yet.</p>
  {:else}
    <form id="link-id" class="form" onsubmit={link} novalidate>
      <Select label="Provider" bind:value={providerId} options={providers.map((p) => ({ value: p.id, label: `${p.name} (${SOURCE_LABELS[p.kind] ?? p.kind})` }))} error={errors.provider_id} />
      <Input label="Subject" bind:value={subject} error={errors.subject} hint="Their ID at the provider: the OIDC sub, SAML NameID, or LDAP entryUUID." spellcheck="false" />
    </form>
  {/if}
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (linkOpen = false)}>Cancel</Button>
    <Button variant="primary" type="submit" form="link-id" loading={linking} disabled={!providers.length}>Link identity</Button>
  {/snippet}
</Dialog>

<style>
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: var(--space-3);
  }
  .head h3 {
    margin: 0;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  li {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
  }
  .form {
    display: grid;
    gap: var(--space-4);
  }
</style>
