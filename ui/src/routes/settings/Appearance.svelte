<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Icon from '../../components/Icon.svelte';
  import { theme, setTheme, THEME_META } from '../../state/theme.svelte.js';
  import { savePrefs, session } from '../../state/session.svelte.js';

  const DESCRIPTIONS = {
    dark: 'The default. Easy on the eyes, and light attracts bugs.',
    light: 'Bright and high contrast for well-lit rooms.',
    system: 'Follows your operating system, switching automatically.',
  };

</script>

{#snippet mini(t)}
  <div class="mini" data-theme={t} aria-hidden="true">
    <div class="mini-side">
      <span class="dot"></span>
      <span class="bar w60"></span>
      <span class="bar w80 on"></span>
      <span class="bar w50"></span>
    </div>
    <div class="mini-main">
      <span class="bar w40 strong"></span>
      <div class="mini-card">
        <span class="bar w70"></span>
        <span class="bar w50"></span>
        <span class="pill"></span>
      </div>
    </div>
  </div>
{/snippet}

<section class="panel card" aria-labelledby="appearance-title">
  <h2 id="appearance-title">Theme</h2>
  <p class="lede">Changes apply immediately and follow you to every device you sign on from.</p>

  <div class="options" role="radiogroup" aria-labelledby="appearance-title">
    {#each Object.entries(THEME_META) as [pref, m] (pref)}
      <label class="option" class:on={theme.pref === pref}>
        <input type="radio" name="theme" value={pref} checked={theme.pref === pref} onchange={() => setTheme(pref)} />
        <div class="preview">
          {#if pref === 'system'}
            <div class="split">{@render mini('dark')}{@render mini('light')}</div>
          {:else}
            {@render mini(pref)}
          {/if}
        </div>
        <div class="label">
          <span class="name"><Icon name={m.icon} size={16} />{m.label}</span>
          {#if theme.pref === pref}<Icon name="check-circle" size={18} class="tick" />{/if}
        </div>
        <p class="desc">{DESCRIPTIONS[pref]}</p>
      </label>
    {/each}
  </div>
</section>

<section class="panel card" aria-labelledby="images-title">
  <h2 id="images-title">Images in issues</h2>
  <p class="lede">Pictures in descriptions and comments are often hosted on other sites. Loading them tells those sites your IP address and when you read the issue, so they show as links unless you choose otherwise.</p>
  <label class="toggle">
    <input type="checkbox" checked={session.prefs.remote_images === true} onchange={(e) => savePrefs({ remote_images: e.currentTarget.checked })} />
    Load images from other sites
  </label>
</section>

<style>
  .options {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(190px, 1fr));
    gap: var(--space-4);
  }
  .option {
    position: relative;
    display: grid;
    gap: var(--space-2);
    padding: var(--space-2);
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    cursor: pointer;
    transition:
      border-color var(--dur-2) var(--ease-out),
      box-shadow var(--dur-2) var(--ease-out);
  }
  .option:hover {
    border-color: var(--control-border);
  }
  .option.on {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px var(--accent);
  }
  .option input {
    position: absolute;
    opacity: 0;
    pointer-events: none;
  }
  .option:has(input:focus-visible) {
    outline: 2px solid var(--focus);
    outline-offset: 3px;
  }
  .preview {
    border-radius: var(--radius-md);
    overflow: hidden;
    border: 1px solid var(--border);
    aspect-ratio: 16 / 10;
  }
  .split {
    display: grid;
    grid-template-columns: 1fr 1fr;
    height: 100%;
  }
  .split .mini {
    border-radius: 0;
  }
  .split .mini:last-child .mini-side {
    display: none;
  }
  .mini {
    display: flex;
    height: 100%;
    background: var(--bg);
    color: var(--text);
  }
  .mini-side {
    display: grid;
    align-content: start;
    gap: 5px;
    width: 32%;
    padding: 8px 6px;
    background: var(--surface);
    border-right: 1px solid var(--border);
  }
  .mini-main {
    flex: 1;
    display: grid;
    align-content: start;
    gap: 7px;
    padding: 10px 8px;
  }
  .mini-card {
    display: grid;
    gap: 5px;
    padding: 7px;
    border-radius: 5px;
    background: var(--surface);
    border: 1px solid var(--border);
  }
  .dot {
    width: 10px;
    height: 10px;
    border-radius: 3px;
    background: var(--accent-solid);
    margin-bottom: 4px;
  }
  .bar {
    height: 5px;
    border-radius: 3px;
    background: var(--surface-3);
  }
  .bar.on {
    background: var(--accent-soft);
    box-shadow: inset 2px 0 0 var(--accent);
  }
  .bar.strong {
    height: 7px;
    background: var(--text-muted);
    opacity: 0.6;
  }
  .pill {
    width: 34%;
    height: 8px;
    border-radius: 3px;
    background: var(--accent-solid);
  }
  .w40 {
    width: 40%;
  }
  .w50 {
    width: 50%;
  }
  .w60 {
    width: 60%;
  }
  .w70 {
    width: 70%;
  }
  .w80 {
    width: 80%;
  }
  .label {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: var(--space-1) var(--space-1) 0;
  }
  .name {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    font-weight: var(--weight-semibold);
  }
  .label :global(.tick) {
    color: var(--accent);
  }
  .desc {
    padding: 0 var(--space-1) var(--space-1);
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
  .toggle {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    cursor: pointer;
  }
  .toggle input {
    width: 16px;
    height: 16px;
    accent-color: var(--accent-solid);
  }
</style>
