// SPDX-License-Identifier: MPL-2.0

// Place a floating element (menu, tooltip) next to an anchor rect, flipping
// to the opposite side when it would overflow and clamping to the viewport.

const GAP = 6;
const MARGIN = 8;

/**
 * @param {{top:number,bottom:number,left:number,right:number,width:number}} a anchor rect
 * @param {{width:number,height:number}} f floating size
 * @param {string} placement `top|bottom` with optional `-start|-end`
 * @param {{width:number,height:number}} vp viewport
 */
export function place(a, f, placement, vp) {
  let [side, align] = placement.split('-');
  if (side === 'left' || side === 'right') {
    const right = a.right + GAP;
    const left = a.left - GAP - f.width;
    if (side === 'right' && right + f.width > vp.width - MARGIN && left >= MARGIN) side = 'left';
    else if (side === 'left' && left < MARGIN) side = 'right';
    const top = Math.max(MARGIN, Math.min(a.top + (a.bottom - a.top) / 2 - f.height / 2, vp.height - MARGIN - f.height));
    return { top: Math.round(top), left: side === 'right' ? right : left, placement: side };
  }
  const above = a.top - GAP - f.height;
  const below = a.bottom + GAP;
  if (side === 'bottom' && below + f.height > vp.height - MARGIN && above >= MARGIN) side = 'top';
  else if (side === 'top' && above < MARGIN) side = 'bottom';

  let left = align === 'start' ? a.left : align === 'end' ? a.right - f.width : a.left + a.width / 2 - f.width / 2;
  left = Math.max(MARGIN, Math.min(left, vp.width - MARGIN - f.width));
  return { top: side === 'top' ? above : below, left: Math.round(left), placement: align ? `${side}-${align}` : side };
}

// The visible area, without scrollbars (innerWidth includes them).
export const viewport = () => ({ width: document.documentElement.clientWidth || window.innerWidth, height: document.documentElement.clientHeight || window.innerHeight });
