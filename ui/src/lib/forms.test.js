// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { firstInvalid, keepFocus } from './forms.js';

const form = (html) => Object.assign(document.createElement('form'), { innerHTML: html });

describe('firstInvalid', () => {
  it('is the first invalid field', () => {
    expect(firstInvalid(form('<input id="a"><input id="b" aria-invalid="true"><input aria-invalid="true">')).id).toBe('b');
    expect(firstInvalid(form('<input>'))).toBeNull();
    expect(firstInvalid(null)).toBeFalsy();
  });
  it('is a radio in an invalid group, which cannot have focus itself', () => {
    const group = (checked) => form(`<div role="radiogroup" aria-invalid="true"><input type="radio" id="a"><input type="radio" id="b" ${checked}></div>`);
    expect(firstInvalid(group('')).id).toBe('a');
    expect(firstInvalid(group('checked')).id).toBe('b');
  });
});

describe('keepFocus', () => {
  const buttons = () => {
    document.body.innerHTML = '<button id="a"></button><button id="b"></button>';
    return ['a', 'b'].map((id) => document.getElementById(id));
  };
  it('gives focus back to a button that lost it by being disabled for a while', async () => {
    const [a] = buttons();
    a.focus();
    const restore = keepFocus();
    a.blur(); // what browsers do to a focused button once it is disabled
    await restore();
    expect(document.activeElement).toBe(a);
  });
  it('leaves focus where it has moved meanwhile', async () => {
    const [a, b] = buttons();
    a.focus();
    const restore = keepFocus();
    b.focus();
    await restore();
    expect(document.activeElement).toBe(b);
  });
  it('goes to the page when the button is gone, or in a part that is switched off', async () => {
    for (const lose of [(a) => a.remove(), (a) => a.parentElement.setAttribute('inert', '')]) {
      document.body.innerHTML = '<main id="main" tabindex="-1"></main><div><button id="a"></button></div>';
      const a = document.getElementById('a');
      a.focus();
      const restore = keepFocus();
      a.blur();
      lose(a);
      await restore();
      expect(document.activeElement.id).toBe('main');
    }
  });
  it('goes to the button next to it when it stays disabled (maintenance mode)', async () => {
    const [a, b] = buttons();
    a.focus();
    const restore = keepFocus();
    a.blur();
    a.disabled = true;
    await restore();
    expect(document.activeElement).toBe(b);
  });
});
