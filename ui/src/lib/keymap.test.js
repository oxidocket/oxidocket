// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it, vi } from 'vitest';
import { createKeymap, findPrefixConflicts, formatKeys, isEditable, isMacPlatform, parseBinding } from './keymap.js';

const key = (k, mods = {}) => ({ key: k, metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, target: null, ...mods });

describe('parseBinding', () => {
  it('parses chords and sequences', () => {
    expect(parseBinding('mod+k')).toEqual([{ key: 'k', mod: true, shift: false, alt: false }]);
    expect(parseBinding('g p')).toEqual([
      { key: 'g', mod: false, shift: false, alt: false },
      { key: 'p', mod: false, shift: false, alt: false },
    ]);
    expect(parseBinding('shift+?')[0]).toMatchObject({ key: '?', shift: true });
  });
});

describe('isEditable', () => {
  it('detects inputs, textareas, selects and contenteditable', () => {
    expect(isEditable({ tagName: 'INPUT', type: 'text' })).toBe(true);
    expect(isEditable({ tagName: 'TEXTAREA' })).toBe(true);
    expect(isEditable({ tagName: 'SELECT' })).toBe(true);
    expect(isEditable({ tagName: 'DIV', isContentEditable: true })).toBe(true);
    expect(isEditable({ tagName: 'INPUT', type: 'checkbox' })).toBe(false);
    expect(isEditable({ tagName: 'BUTTON' })).toBe(false);
    expect(isEditable(null)).toBe(false);
  });
});

describe('createKeymap', () => {
  const setup = (isMac = true) => {
    let t = 0;
    const palette = vi.fn();
    const goProjects = vi.fn();
    const goHome = vi.fn();
    const help = vi.fn();
    const km = createKeymap(
      [
        { keys: 'mod+k', run: palette, global: true },
        { keys: 'g p', run: goProjects },
        { keys: 'g h', run: goHome },
        { keys: '?', run: help },
      ],
      { isMac, timeout: 1000, now: () => t },
    );
    return { km, palette, goProjects, goHome, help, tick: (ms) => (t += ms) };
  };

  it('fires modifier chords using ⌘ on mac and Ctrl elsewhere', () => {
    const mac = setup(true);
    expect(mac.km.handle(key('k', { metaKey: true }))).toBeTruthy();
    expect(mac.palette).toHaveBeenCalled();
    expect(mac.km.handle(key('k', { ctrlKey: true }))).toBeNull();

    const pc = setup(false);
    pc.km.handle(key('k', { ctrlKey: true }));
    expect(pc.palette).toHaveBeenCalled();
  });

  it('matches uppercase keys from caps lock', () => {
    const s = setup();
    s.km.handle(key('K', { metaKey: true }));
    expect(s.palette).toHaveBeenCalled();
  });

  it('fires two-key sequences within the timeout', () => {
    const s = setup();
    expect(s.km.handle(key('g'))).toBeNull();
    s.tick(300);
    s.km.handle(key('p'));
    expect(s.goProjects).toHaveBeenCalled();
    expect(s.goHome).not.toHaveBeenCalled();
  });

  it('drops a sequence after the timeout', () => {
    const s = setup();
    s.km.handle(key('g'));
    s.tick(1500);
    s.km.handle(key('p'));
    expect(s.goProjects).not.toHaveBeenCalled();
  });

  it('matches symbol keys regardless of shift', () => {
    const s = setup();
    s.km.handle(key('?', { shiftKey: true }));
    expect(s.help).toHaveBeenCalled();
  });

  it('ignores plain keys while typing but keeps global chords', () => {
    const s = setup();
    const input = { tagName: 'INPUT', type: 'text' };
    s.km.handle(key('?', { target: input }));
    expect(s.help).not.toHaveBeenCalled();
    s.km.handle(key('k', { metaKey: true, target: input }));
    expect(s.palette).toHaveBeenCalled();
  });

  it('ignores bare modifier presses without breaking a sequence', () => {
    const s = setup();
    s.km.handle(key('g'));
    s.km.handle(key('Shift', { shiftKey: true }));
    s.km.handle(key('h'));
    expect(s.goHome).toHaveBeenCalled();
  });

  it('ignores keys with modifiers that the binding does not want', () => {
    const s = setup();
    s.km.handle(key('g', { metaKey: true }));
    s.km.handle(key('p'));
    expect(s.goProjects).not.toHaveBeenCalled();
  });

  it('only runs global bindings when asked (e.g. while a modal is open)', () => {
    const s = setup();
    s.km.handle(key('?'), { onlyGlobal: true });
    expect(s.help).not.toHaveBeenCalled();
    s.km.handle(key('k', { metaKey: true }), { onlyGlobal: true });
    expect(s.palette).toHaveBeenCalled();
  });

  it('prevents the browser default when a binding fires', () => {
    const s = setup();
    const ev = { ...key('k', { metaKey: true }), preventDefault: vi.fn() };
    s.km.handle(ev);
    expect(ev.preventDefault).toHaveBeenCalled();
  });

  it('skips IME composition', () => {
    const s = setup();
    s.km.handle(key('?', { isComposing: true }));
    // Some browsers report the key that ends a composition as keyCode 229 only.
    s.km.handle(key('?', { keyCode: 229 }));
    expect(s.help).not.toHaveBeenCalled();
  });
});

describe('isMacPlatform', () => {
  const withNavigator = (nav, fn) => {
    vi.stubGlobal('navigator', nav);
    try {
      fn();
    } finally {
      vi.unstubAllGlobals();
    }
  };
  it.each([
    [{ userAgentData: { platform: 'macOS' } }, true], // Chromium on macOS
    [{ platform: 'MacIntel' }, true], // Safari, Firefox
    [{ platform: 'iPhone' }, true],
    [{ userAgentData: { platform: 'Windows' }, platform: 'Win32' }, false],
    [{ platform: 'Linux x86_64' }, false],
    [{}, false],
  ])('%j -> %s', (nav, expected) => {
    withNavigator(nav, () => expect(isMacPlatform()).toBe(expected));
  });
});

describe('formatKeys', () => {
  it('renders platform-specific labels', () => {
    expect(formatKeys('mod+k', true)).toEqual([['⌘', 'K']]);
    expect(formatKeys('mod+k', false)).toEqual([['Ctrl', 'K']]);
    expect(formatKeys('g p', true)).toEqual([['G'], ['P']]);
    expect(formatKeys('?', true)).toEqual([['?']]);
    expect(formatKeys('escape', true)).toEqual([['Esc']]);
  });
});

describe("findPrefixConflicts", () => {
  it("reports single keys that swallow sequences, and duplicates", () => {
    expect(findPrefixConflicts([{ keys: "c" }, { keys: "c p" }, { keys: "g p" }])).toEqual([["c", "c p"]]);
    expect(findPrefixConflicts([{ keys: "s" }, { keys: "s" }])).toEqual([["s", "s"]]);
    expect(findPrefixConflicts([{ keys: "g p" }, { keys: "g h" }, { keys: "shift+c" }, { keys: "c" }])).toEqual([]);
  });
});
