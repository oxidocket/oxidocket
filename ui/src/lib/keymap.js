// SPDX-License-Identifier: MPL-2.0

// Global keyboard shortcuts: chords (`mod+k`, where mod is ⌘ on macOS and Ctrl
// elsewhere) and Gmail-style sequences (`g p`). Bindings are data, so the help
// overlay and command palette render from the same registry.

/** @typedef {{ key: string, mod: boolean, shift: boolean, alt: boolean }} Combo */
/** @typedef {{ keys: string, run: (e: KeyboardEvent) => void, global?: boolean, [k: string]: any }} Binding */

const MODIFIERS = new Set(['Shift', 'Control', 'Alt', 'Meta', 'CapsLock']);

/** @returns {Combo} */
function parseCombo(spec) {
  const parts = spec.split('+');
  const key = parts.pop().toLowerCase();
  const has = (m) => parts.includes(m);
  return { key, mod: has('mod'), shift: has('shift'), alt: has('alt') };
}

/** @returns {Combo[]} */
export const parseBinding = (keys) => keys.trim().split(/\s+/).map(parseCombo);

export function isEditable(el) {
  if (!el) return false;
  if (el.isContentEditable) return true;
  const tag = el.tagName;
  if (tag === 'TEXTAREA' || tag === 'SELECT') return true;
  if (tag !== 'INPUT') return false;
  return !['checkbox', 'radio', 'button', 'submit', 'reset', 'range', 'color', 'file'].includes(el.type);
}

const isLetter = (k) => /^[a-z]$/.test(k);

function matches(combo, e, isMac) {
  const key = e.key.toLowerCase();
  if (key !== combo.key) return false;
  const mod = isMac ? e.metaKey : e.ctrlKey;
  const otherMod = isMac ? e.ctrlKey : e.metaKey;
  if (mod !== combo.mod || otherMod || e.altKey !== combo.alt) return false;
  // Symbols like "?" need shift on most layouts; only enforce shift for letters.
  return !isLetter(key) || e.shiftKey === combo.shift;
}

/**
 * @param {Binding[]} bindings
 * @param {{ isMac?: boolean, timeout?: number, now?: () => number }} [opts]
 */
export function createKeymap(bindings, { isMac = false, timeout = 1000, now = () => Date.now() } = {}) {
  const parsed = bindings.map((b) => ({ binding: b, seq: parseBinding(b.keys) }));
  let buffer = [];
  let last = 0;

  /** Handle a keydown. Returns the binding that ran, or null. */
  function handle(e, { onlyGlobal = false } = {}) {
    if (e.isComposing || e.keyCode === 229 || MODIFIERS.has(e.key)) return null;
    const restricted = onlyGlobal || isEditable(e.target);
    const t = now();
    if (t - last > timeout) buffer = [];
    last = t;
    buffer.push(e);

    for (const candidate of [buffer, [e]]) {
      let pending = false;
      for (const { binding, seq } of parsed) {
        if (restricted && !binding.global) continue;
        if (seq.length < candidate.length) continue;
        const prefixOk = candidate.every((ev, i) => matches(seq[i], ev, isMac));
        if (!prefixOk) continue;
        if (seq.length === candidate.length) {
          buffer = [];
          e.preventDefault?.();
          binding.run(e);
          return binding;
        }
        pending = true;
      }
      if (pending) {
        buffer = candidate;
        return null;
      }
    }
    buffer = [];
    return null;
  }

  return { handle, bindings };
}

/**
 * Bindings that can never fire because a shorter one is a prefix of them
 * (`c` swallows `c p`), or that are bound twice. Returns `[shorter, longer]` pairs.
 * @param {Array<{ keys: string }>} bindings
 */
export function findPrefixConflicts(bindings) {
  const norm = bindings.map((b) => ({ b, seq: parseBinding(b.keys).map((c) => `${c.mod}${c.shift}${c.alt}:${c.key}`) }));
  const out = [];
  for (const x of norm)
    for (const y of norm)
      if (x !== y && x.seq.length <= y.seq.length && x.seq.every((k, i) => k === y.seq[i]) && (x.seq.length < y.seq.length || norm.indexOf(x) < norm.indexOf(y)))
        out.push([x.b.keys, y.b.keys]);
  return out;
}

const LABELS = { escape: 'Esc', enter: '↵', arrowup: '↑', arrowdown: '↓', arrowleft: '←', arrowright: '→', ' ': 'Space' };

/** Display labels: one array of key caps per step of the sequence. */
export function formatKeys(keys, isMac) {
  return parseBinding(keys).map((c) => {
    const caps = [];
    if (c.mod) caps.push(isMac ? '⌘' : 'Ctrl');
    if (c.alt) caps.push(isMac ? '⌥' : 'Alt');
    if (c.shift && isLetter(c.key)) caps.push(isMac ? '⇧' : 'Shift');
    caps.push(LABELS[c.key] ?? (c.key.length === 1 ? c.key.toUpperCase() : c.key[0].toUpperCase() + c.key.slice(1)));
    return caps;
  });
}

export const isMacPlatform = () =>
  typeof navigator !== 'undefined' && /mac|iphone|ipad/i.test(navigator.userAgentData?.platform ?? navigator.platform ?? '');
