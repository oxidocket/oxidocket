// SPDX-License-Identifier: MPL-2.0

// Tooltip attachment: `<button {@attach tooltip('Copy')}>`. One shared,
// fixed-position tooltip element; shown on hover (after a short delay) and on
// keyboard focus, hidden on Escape. Hover-only content is never essential:
// icon buttons also carry an aria-label.

import { place, viewport } from './position.js';

const DELAY = 450;
let el = null;
let timer = null;
let warmUntil = 0; // moving between tooltipped controls skips the delay

function ensure() {
  if (el) return el;
  el = document.createElement('div');
  el.className = 'odk-tooltip';
  el.id = 'odk-tooltip';
  el.setAttribute('role', 'tooltip');
  document.body.append(el);
  return el;
}

function show(node, text, placement) {
  const tip = ensure();
  tip.textContent = text;
  tip.dataset.open = 'true';
  const pos = place(node.getBoundingClientRect(), { width: tip.offsetWidth, height: tip.offsetHeight }, placement, viewport());
  tip.style.transform = `translate(${pos.left}px, ${pos.top}px)`;
  tip.dataset.placement = pos.placement;
}

function hide() {
  clearTimeout(timer);
  if (el?.dataset.open === 'true') warmUntil = Date.now() + 300;
  if (el) el.dataset.open = 'false';
}

/**
 * @param {string} text
 * @param {{ placement?: string, shortcut?: string, whenCut?: boolean }} [opts] `whenCut`: only while the element's own text doesn't fit
 */
export function tooltip(text, { placement = 'bottom', shortcut, whenCut = false } = {}) {
  /** @param {HTMLElement} node */
  return (node) => {
    if (!text) return;
    const label = shortcut ? `${text}  ${shortcut}` : text;
    const enter = () => {
      clearTimeout(timer);
      if (whenCut && node.scrollWidth <= node.clientWidth) return;
      timer = setTimeout(() => show(node, label, placement), Date.now() < warmUntil ? 0 : DELAY);
    };
    const focus = () => node.matches(':focus-visible') && show(node, label, placement);
    const key = (e) => e.key === 'Escape' && hide();
    node.addEventListener('pointerenter', enter);
    node.addEventListener('pointerleave', hide);
    node.addEventListener('focus', focus);
    node.addEventListener('blur', hide);
    node.addEventListener('keydown', key);
    node.addEventListener('pointerdown', hide);
    return () => {
      hide();
      node.removeEventListener('pointerenter', enter);
      node.removeEventListener('pointerleave', hide);
      node.removeEventListener('focus', focus);
      node.removeEventListener('blur', hide);
      node.removeEventListener('keydown', key);
      node.removeEventListener('pointerdown', hide);
    };
  };
}
