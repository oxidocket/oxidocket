// SPDX-License-Identifier: MPL-2.0

// The announcement banner's Markdown: without images, which have no place in a
// one-line notice above every page (and would load for every visitor).
import { trustedMarkdown } from './markdown.js';

export const renderBanner = (message) => trustedMarkdown(message, { images: false });
