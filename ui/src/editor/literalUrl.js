// SPDX-License-Identifier: MPL-2.0

// A micromark construct that reads a bare URL as one piece of text, so an `_`
// or `*` inside it is not emphasis. (The GFM extension does this too, but
// looks back over the whole paragraph for every letter that could start an
// address.) The reading view links the URL; here it stays the text it is.

const PREFIXES = ['http://', 'https://', 'www.'];
const TRAIL = new Set([...'!"\'),.:;?_~*'].map((c) => c.charCodeAt(0)));
const RIGHT_BRACKET = 93;

/** What a host can start with, as in the reading view. */
const startsHost = (code) => code !== null && code > 0 && /[a-z\d-]/i.test(String.fromCodePoint(code));
const isAsciiLetter = (code) => code !== null && code > 0 && /[a-z]/i.test(String.fromCodePoint(code));
const isWord = (code) => code !== null && code > 0 && /[\p{L}\p{N}]/u.test(String.fromCodePoint(code));
/** Line ends and tabs are negative codes, some spaces are beyond ASCII; `]` may end the text of a link. */
const isEnd = (code) => code === null || code <= 32 || code === 60 /* < */ || code === RIGHT_BRACKET || (code > 127 && /\s/.test(String.fromCodePoint(code)));

/** Punctuation up to the end of the URL: not part of it. */
const trail = {
  partial: true,
  tokenize(effects, ok, nok) {
    return run;
    function run(code) {
      if (isEnd(code)) return ok(code);
      if (!TRAIL.has(code)) return nok(code);
      effects.consume(code);
      return run;
    }
  },
};

function tokenize(effects, ok, nok) {
  let head = '';
  return (code) => {
    effects.enter('literalUrl');
    return prefix(code);
  };
  function prefix(code) {
    if (code === null || code < 0) return nok(code);
    head += String.fromCodePoint(code).toLowerCase();
    if (!PREFIXES.some((p) => p.startsWith(head))) return nok(code);
    effects.consume(code);
    return PREFIXES.includes(head) ? first : prefix;
  }
  function first(code) {
    return startsHost(code) ? body(code) : nok(code);
  }
  function body(code) {
    if (isEnd(code)) return end(code);
    // Looked at once per run of punctuation, not once per character of it.
    if (TRAIL.has(code)) return effects.check(trail, end, inside)(code);
    effects.consume(code);
    return body;
  }
  function inside(code) {
    if (!TRAIL.has(code)) return body(code);
    effects.consume(code);
    return inside;
  }
  function end(code) {
    effects.exit('literalUrl');
    return ok(code);
  }
}

// The reading view links `éhttps://…`, but not `ahttps://…`.
const http = { name: 'literalUrl', tokenize, previous: (code) => !isAsciiLetter(code) };
const www = { name: 'literalUrl', tokenize, previous: (code) => !isWord(code) };

/** The micromark extension, and what makes text of its token in mdast. */
export const literalUrl = { text: { 72: http, 104: http, 87: www, 119: www } };
export const literalUrlFromMarkdown = {
  enter: {
    literalUrl(token) {
      const value = this.sliceSerialize(token);
      // In a table cell, `\|` is how to write a `|`.
      this.enter({ type: 'text', value: this.data.inTable ? value.replaceAll('\\|', '|') : value }, token);
    },
  },
  exit: {
    literalUrl(token) {
      this.exit(token);
    },
  },
};
