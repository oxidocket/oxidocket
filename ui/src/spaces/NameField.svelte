<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The name of a space, checked while one types. It says whether a name is
  // available, never why it is not.
  import Input from '../components/Input.svelte';
  import { api } from '../lib/api.js';
  import { NOT_AVAILABLE, nameErrors } from './words.js';

  /** `current`: the name it has now. `errors`: what the server said to the last attempt.
   * @type {{ value: string, current?: string, errors?: string[], available?: boolean, disabled?: boolean }} */
  let { value = $bindable(''), current = '', errors = [], available = $bindable(false), disabled = false } = $props();

  const WAIT = 300;
  /** The answer, and to which name. */
  let answer = $state.raw({ name: '', ok: false, errors: /** @type {string[]} */ ([]) });
  const name = $derived(value.trim());
  const known = $derived(answer.name === name);

  $effect(() => {
    const asked = name;
    if (!asked || asked === current) return;
    const stop = new AbortController();
    const timer = setTimeout(async () => {
      try {
        const { available: ok } = await api.get(`/me/space/name?name=${encodeURIComponent(asked)}`, { signal: stop.signal });
        answer = { name: asked, ok, errors: ok ? [] : [NOT_AVAILABLE] };
      } catch (e) {
        // Whatever else went wrong, saving will tell.
        if (!stop.signal.aborted && e?.status === 422) answer = { name: asked, ok: false, errors: nameErrors(e.fieldErrors?.name) };
      }
    }, WAIT);
    return () => (clearTimeout(timer), stop.abort());
  });
  $effect(() => {
    available = known && answer.ok;
  });
  const error = $derived(known && answer.errors.length ? answer.errors : nameErrors(errors));
</script>

<Input
  label="Name"
  bind:value
  {error}
  {disabled}
  hint={available ? `Available. The address will be /u/${name}` : '2 to 64 letters, digits, dots, dashes and underscores.'}
  required
  maxlength={64}
  autocapitalize="none"
  autocomplete="off"
  spellcheck="false"
/>
<span class="visually-hidden" role="status">{available ? `${name} is available` : ''}</span>
