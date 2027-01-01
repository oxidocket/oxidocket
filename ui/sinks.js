// SPDX-License-Identifier: MPL-2.0

// Where a string becomes HTML or a script. The CSP lets only named policies do
// that (docs/ARCHITECTURE.md, "Trusted Types"). src/unsafeSinks.test.js holds
// our own code to a list of reviewed places, and the build does so for packages:
// some come with other code for browsers than for tests, so no test sees it.
// Patterns do not find everything, like a property whose name is computed, the
// `src` of a script or `eval`. The browser refuses all of these under our CSP.

const SINKS = {
  '{@html}': /\{@html\b/g,
  // Assigned, as a property or an attribute, or bound; not read.
  innerHTML: /(?:\b(?:inner|outer)HTML\b['"`\]]*\s*(?:[-+*/%&|?^<>]*=(?![=>]))|(?<![.\w])['"]?(?:inner|outer)HTML['"]?\s*[:,}]|bind:(?:inner|outer)HTML\b)/g,
  insertAdjacentHTML: /\binsertAdjacentHTML\b/g,
  'document.write': /\bdocument\s*\??\.\s*write(?:ln)?\b/g,
  srcdoc: /\bsrcdoc\b/gi,
  // The same by other names.
  parser: /\bnew\s+(?:\w+\.)*DOMParser\b|\b(?:createContextualFragment|setHTMLUnsafe|parseHTMLUnsafe|insertHTML)\b/g,
  worker: /\bnew\s+(?:Shared)?Worker\b|\bserviceWorker\b/g,
  policy: /\bcreatePolicy\s*\(/g,
};

/** Without comments at the start of a line. What comes after them on that line stays. */
export const withoutComments = (code) => code.replace(/^[ \t]*(?:\/\/.*|\*\/|(?:\/\*|\*(?=\s|$)).*?(?:\*\/|$))/gm, '');

/** How often each sink is in `code`. @param {string} code @returns {Record<string, number>} */
export const sinksIn = (code) =>
  Object.fromEntries(
    Object.entries(SINKS)
      .map(([name, pattern]) => [name, withoutComments(code).match(pattern)?.length ?? 0])
      .filter(([, n]) => n),
  );

/** What the packages in the app have. The names of their policies are in the CSP. */
const PACKAGES = {
  // `{@html}` and the templates of components; the other line is the text of an error.
  'svelte/src/internal/client/dom/operations.js': { innerHTML: 2 },
  'svelte/src/internal/client/dom/elements/customizable-select.js': { innerHTML: 1 },
  // A list of names.
  'svelte/src/utils.js': { innerHTML: 1 },
  'dompurify/dist/purify.es.mjs': { innerHTML: 1, parser: 1 },
  // Pasted HTML, in a document of its own.
  'prosemirror-view/dist/index.js': { innerHTML: 1 },
  // Its own class of that name, which reads nodes.
  'prosemirror-model/dist/index.js': { parser: 1 },
  // It starts none: we give it ours (src/files/pdfDocument.js), and the browser refuses these.
  'pdfjs-dist/legacy/build/pdf.min.mjs': { worker: 2 },
};

/** Ends the build when a package has a sink that nobody reviewed, as after an update. */
export function reviewedSinks() {
  return {
    name: 'reviewed-sinks',
    apply: 'build',
    transform(code, id) {
      const [, file] = /.*\/node_modules\/([^?]+\.[cm]?js)(?:\?|$)/.exec(id) ?? [];
      if (!file) return null;
      // Only our own code is held to a list of these: `{@html}` ends in an `innerHTML`, and the browser knows the policies.
      const { '{@html}': _, policy: __, ...sinks } = sinksIn(code);
      const [found, reviewed] = [sinks, PACKAGES[file] ?? {}].map((each) => JSON.stringify(Object.entries(each).sort()));
      if (found !== reviewed) throw new Error(`${file} makes HTML or scripts of strings: ${found}, reviewed was ${reviewed}. See sinks.js`);
      return null;
    },
  };
}
