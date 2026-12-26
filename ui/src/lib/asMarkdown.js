// SPDX-License-Identifier: MPL-2.0

// Plain text as Markdown that reads as just that text.
import { stripBidi } from './text.js';

/** `text` with nothing in it that Markdown would read as more than text. */
export const escapeText = (text) => text.replace(/[\\`*_[\]<>&~@|!]/g, '\\$&').replace(/^(\s*)([#+=-]|\d+(?=[.)]))/gm, (_, space, mark) => (/\d/.test(mark) ? `${space}${mark}\\` : `${space}\\${mark}`));

/** A link; `href` is one of ours, or as the browser writes it. */
export const linkTo = (text, href) => `[${escapeText(stripBidi(text)).replace(/\s+/g, ' ')}](${/[()\s]/.test(href) ? `<${href}>` : href})`;

/** @param {string} markdown */
export const quote = (markdown) => markdown.replace(/^/gm, '> ').replace(/ +$/gm, '');
