// SPDX-License-Identifier: MPL-2.0

// The announcement banner's Markdown: the sanitised renderer (markdown.js),
// minus images, which have no place in a one-line notice above every page
// (and would load third-party URLs for every visitor).
import { renderMarkdown } from './markdown.js';

/**
 * Remove <img> elements from sanitised HTML. Serialised attribute values are
 * quoted but may contain `>`, so quoted runs are matched whole.
 */
export const withoutImages = (html) => html.replace(/<img\b(?:[^>"']|"[^"]*"|'[^']*')*>/gi, '');

export const renderBanner = (message) => withoutImages(renderMarkdown(message));
