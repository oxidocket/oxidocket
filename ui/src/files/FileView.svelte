<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // A file in a text: its card with the size, and its preview if the author
  // wants one and there is one. The card is not ours: it is a link in the text
  // that also works alone, and whatever goes wrong here, it is what is left.
  import { mount, onDestroy, tick, unmount, untrack } from 'svelte';
  import Button from '../components/Button.svelte';
  import Icon from '../components/Icon.svelte';
  import Spinner from '../components/Spinner.svelte';
  import { api } from '../lib/api.js';
  import { contentUrl } from '../lib/attachments.js';
  import { extensionOf } from '../lib/fileNames.js';
  import { fileLost, isGone } from '../state/references.svelte.js';
  import { formatBytes } from '../routes/admin/lib/text.js';
  import { nameApart } from './names.js';
  import { places } from './openDocuments.js';
  import { previewPath, publicContentUrl } from '../public/files.js';
  import { followPreview } from './preview.js';
  import ViewerFrame from './ViewerFrame.svelte';

  /** `host`: the block in the text; it holds the `card` and us. They are others when the text was drawn again.
   * `visitor`: what the answer says of the files, for someone who only sees what is public.
   * @type {{ host: HTMLElement, card: HTMLElement, id: string, label: string, preview: boolean, visitor?: any[]|null }} */
  let { host, card, id, label, preview, visitor = null } = $props();

  const href = $derived((visitor ? publicContentUrl : contentUrl)(id));
  /** How long a document stays open after it left the view. */
  const LINGER = 10_000;

  // ---- in view ----------------------------------------------------------
  let near = $state(false);
  let seen = $state(false);
  $effect(() => {
    if (!globalThis.IntersectionObserver) return void (near = seen = true);
    const inView = new IntersectionObserver(([entry]) => (seen = entry.isIntersecting));
    inView.observe(host);
    let timer;
    const observer = new IntersectionObserver(
      ([entry]) => {
        clearTimeout(timer);
        if (entry.isIntersecting) near = true;
        else timer = setTimeout(() => (near = false), LINGER);
      },
      { rootMargin: '400px' },
    );
    observer.observe(host);
    return () => {
      clearTimeout(timer);
      observer.disconnect();
      inView.disconnect();
    };
  });

  // ---- the card ---------------------------------------------------------
  let size = $state(null);
  // The card says so, whoever finds out: lib/referenceChips.js, editor/views.js.
  const gone = $derived(isGone(id));
  $effect(() => {
    if (!near || size !== null || gone) return;
    if (visitor) return void (size = visitor.find((f) => f.id === id)?.size_bytes ?? null);
    api.get(`/attachments/${id}`).then(
      (file) => (size = file.size_bytes),
      (e) => e.status === 404 && fileLost(id),
    );
  });
  $effect(() => {
    if (size === null || gone) return;
    const detail = document.createElement('span');
    detail.className = 'md-file-size';
    detail.textContent = formatBytes(size);
    // Not in `card`: that is another one once the file came back.
    host.querySelector('.md-file-name')?.append(detail);
    return () => detail.remove();
  });

  // ---- the preview ------------------------------------------------------
  /** Goes up when someone asks to try again. */
  let attempt = $state(0);
  /** @type {import('./preview.js').Shown|null} */ let shown = $state.raw(null);
  const url = $derived(shown?.kind === 'ready' ? shown.url : null);
  $effect(() => {
    void attempt;
    if (preview && near && !gone) return followPreview(id, (next) => (shown = next), visitor ? previewPath(id) : undefined);
  });
  $effect(() => {
    if (shown?.kind === 'gone') fileLost(id);
  });

  const PROBLEMS = {
    password: 'No preview: this PDF is protected by a password. Download it to open it.',
    damaged: 'No preview: this PDF is damaged, or of a kind that cannot be shown here.',
    slow: 'No preview: this PDF takes too long to draw.',
    offline: 'The document could not be loaded. Check your connection.',
    refused: 'The document could not be loaded.',
    signedOut: 'Sign on again to see the preview.',
    maintenance: 'The document cannot be loaded during maintenance. Try again later.',
    browser: 'No preview: this browser cannot draw documents safely. A newer version can.',
    changed: 'The document has changed.',
    code: 'The viewer could not be loaded. Check your connection, or reload the page.',
  };
  let problem = $state('');
  /** @type {HTMLElement} */ let holder = $state();
  let doc = $state.raw(null);
  let PdfView = $state.raw(null);
  // The button that was pressed goes away. The focus goes on to what it brings.
  let follow = false;
  $effect(() => {
    const brought = viewer || note;
    if (!follow || !brought) return;
    follow = false;
    tick().then(() => {
      // Safari does not focus a button that is clicked, but what is around it. Anywhere else, someone went on.
      const { activeElement } = document;
      if (activeElement && (!activeElement.contains(host) || activeElement.isContentEditable)) return;
      viewer ? viewer.focus() : (holder?.querySelector('button') ?? card).focus();
    });
  });
  const again = () => {
    follow = true;
    problem = '';
    attempt++;
  };

  /** Too many are open: this one opens when it is seen and another is not, or when asked. */
  let crowded = $state(false);
  let turn = $state(0);
  let asked = false;
  const insist = () => {
    asked = follow = true;
    turn++;
  };

  $effect(() => {
    void [attempt, turn];
    if (!url || !near || untrack(() => problem)) return;
    const holder = {
      seen: () => untrack(() => seen || full),
      leave() {
        crowded = true;
        turn++;
      },
    };
    const wasCrowded = untrack(() => crowded);
    if ((wasCrowded && !asked && !seen) || !places.take(holder, asked)) {
      crowded = true;
      // Look again when it comes into view.
      return void seen;
    }
    asked = crowded = false;
    const leaving = new AbortController();
    open(url, leaving.signal);
    return () => {
      places.give(holder);
      leaving.abort();
      doc = null;
    };
  });
  async function open(from, signal) {
    let viewer;
    try {
      viewer = await Promise.all([import('./pdfDocument.js'), import('./PdfView.svelte')]);
    } catch (e) {
      console.warn('The PDF viewer could not be loaded', e);
      if (!signal.aborted) problem = 'code';
      return;
    }
    if (signal.aborted) return;
    const failed = ({ reason }) => {
      if (signal.aborted) return;
      doc = null;
      if (reason === 'gone') fileLost(id);
      else problem = reason;
    };
    try {
      const opened = await viewer[0].openPdf(from, { signal, onproblem: failed });
      if (signal.aborted) return;
      PdfView = viewer[1].default;
      tall = opened.size.height / opened.size.width;
      doc = opened;
    } catch (e) {
      failed(e);
    }
  }

  // A PDF has a preview, so its room is there from the start. The others get it when theirs is ready.
  const framed = $derived(preview && !gone && !problem && (shown ? shown.kind === 'ready' : extensionOf(label) === 'PDF'));
  const note = $derived.by(() => {
    if (!preview || framed || gone) return '';
    if (problem) return PROBLEMS[problem];
    // Readers just get the card. Whoever asked for a preview hears why there is none.
    if (shown?.kind === 'none' && host.closest('.ProseMirror')) return 'No preview: this server has none for files of this kind.';
    return shown?.note ?? '';
  });
  const retry = $derived(['offline', 'changed', 'code', 'slow', 'refused', 'signedOut', 'maintenance'].includes(problem) || !!shown?.again);
  $effect(() => {
    const block = host;
    block.classList.toggle('md-shown', framed);
    return () => block.classList.remove('md-shown');
  });

  // ---- place, and full screen --------------------------------------------
  let tall = $state(Math.SQRT2);
  let at = $state(0);
  const uid = $props.id();
  const apart = nameApart(untrack(() => label));
  onDestroy(apart.release);
  /** @type {{ show: (index: number) => void, settle: () => void }} */ let viewer = $state();
  let full = $state(false);
  // Safari does not focus a button that is clicked.
  /** @type {HTMLElement|null} */ let opener = null;
  const enlarge = ({ currentTarget }) => {
    opener = currentTarget;
    full = true;
  };

  // Another block took us in: what scrolls has lost its place.
  $effect(() => {
    void host;
    untrack(() => viewer)?.settle();
  });

  // Outside of the text, which may be drawn again or belong to an editor.
  $effect(() => {
    if (!full || !doc) return;
    let app = null;
    let left = false;
    import('./FullView.svelte').then(({ default: FullView }) => {
      if (left) return;
      app = mount(FullView, {
        target: document.body,
        props: {
          label,
          view: { doc, href, cut: !!untrack(() => shown)?.cut, incomplete: !!untrack(() => shown)?.incomplete, name: apart.name, start: untrack(() => at), onpage: (index) => (at = index) },
          opener: () => opener,
          onclose() {
            viewer?.show(at);
            full = false;
          },
        },
      });
    }, () => (full = false));
    return () => {
      left = true;
      if (app) unmount(app);
      full = false;
    };
  });
</script>

{#if framed}
  <div class="frame">
    {#if doc && PdfView}
      <PdfView bind:this={viewer} {doc} {label} {href} cut={shown?.cut} incomplete={shown?.incomplete} name={apart.name} start={at} paused={full} onpage={(index) => (at = index)} ontoggle={enlarge} />
    {:else}
      <ViewerFrame {label} {href} {tall} incomplete={!!shown?.incomplete && `${uid}-incomplete`}>
        <div class="paper" style:aspect-ratio="1 / {tall}">{#if crowded}<Button size="sm" onclick={insist}>Show the document</Button>{:else if near}<Spinner size={22} label="Loading {label}" />{/if}</div>
      </ViewerFrame>
    {/if}
  </div>
{/if}
<div class="note" class:said={note} bind:this={holder}>
  {#if note}{#if shown?.kind === 'busy'}<Spinner size={14} />{:else}<Icon name="info" size={15} />{/if}{/if}
  <span role="status">{note}</span>
  {#if note && retry}<Button size="sm" variant="ghost" onclick={again}>Try again</Button>{/if}
</div>

<style>
  .paper {
    display: grid;
    place-items: center;
    place-content: start center;
    width: calc(100% - 20px);
    max-height: calc(100% - 12px);
    margin: 0 10px;
    padding-top: min(22%, 160px);
    background: #fff;
    color: #0f7d55;
    box-shadow: 0 0 0 1px rgb(0 0 0 / 0.08);
    translate: 0 12px;
  }
  .note.said {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-1-5) var(--space-1) 0;
    color: var(--text-muted);
    font-size: var(--text-sm);
    line-height: 1.45;
  }
  .note > :global(svg) {
    flex: none;
  }
  @media print {
    .frame,
    .note {
      display: none !important;
    }
  }
</style>
