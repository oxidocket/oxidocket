// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { capNesting, defuseEmphasis, imagePolicy, isSafeHref, safeHref, isSafeSrc, renderMarkdown, renderSafely } from './markdown.js';

const html = (md) => renderMarkdown(md);
/** Parse output into a fragment so assertions don't depend on serialisation details. */
const dom = (md) => {
  const t = document.createElement('template');
  t.innerHTML = html(md);
  return t.content;
};
const remote = (md) => {
  const t = document.createElement('template');
  t.innerHTML = renderMarkdown(md, { remoteImages: true });
  return t.content;
};
const attrsEverywhere = (frag) => [...frag.querySelectorAll('*')].flatMap((el) => [...el.attributes].map((a) => a.name));

describe('renderMarkdown', () => {
  it('renders common Markdown', () => {
    const f = dom('# Title\n\nSome **bold**, _em_, `code` and ~~gone~~.\n\n- one\n- two\n\n1. a\n2. b\n\n> quote\n\n```js\nlet x = 1 < 2;\n```');
    expect(f.querySelector('h1').textContent).toBe('Title');
    expect(f.querySelector('strong').textContent).toBe('bold');
    expect(f.querySelector('em').textContent).toBe('em');
    expect(f.querySelector('code').textContent).toBe('code');
    expect(f.querySelector('del').textContent).toBe('gone');
    expect(f.querySelectorAll('ul li')).toHaveLength(2);
    expect(f.querySelectorAll('ol li')).toHaveLength(2);
    expect(f.querySelector('blockquote')).not.toBeNull();
    expect(f.querySelector('pre code').textContent).toBe('let x = 1 < 2;\n');
  });

  it('renders GFM tables and task lists', () => {
    const f = dom('| a | b |\n|---|---|\n| 1 | 2 |\n\n- [x] done\n- [ ] todo');
    expect(f.querySelectorAll('td')).toHaveLength(2);
    const boxes = f.querySelectorAll('input[type="checkbox"]');
    expect(boxes).toHaveLength(2);
    expect(boxes[0].checked).toBe(true);
    expect(boxes[0].disabled).toBe(true);
    expect([...boxes].map((b) => b.getAttribute('aria-label'))).toEqual(['Done', 'To do']);
  });

  it('keeps dates and issue keys in a table on one line', () => {
    const f = dom(':::table{sort=1}\n| a-b | c |\n|---|---|\n| 2026-01-31 | x y |\n| OXI-12 | a-b c |\n:::');
    expect([...f.querySelectorAll('.md-word')].map((el) => el.textContent)).toEqual(['2026-01-31', 'OXI-12']);
    expect(f.querySelector('th').outerHTML).toBe('<th aria-sort="ascending" class="md-by-text">a-b</th>');
    for (const type of ['number', 'date']) expect(dom(`:::table{sort=1 type=${type}}\n| a |\n|---|\n| 1 |\n:::`).querySelector('th').className).toBe(`md-by-${type}`);
  });

  it('returns an empty string for empty input', () => {
    expect(html('')).toBe('');
    expect(html(null)).toBe('');
    expect(html(undefined)).toBe('');
  });

  it('opens safe links in a new tab without leaking the opener', () => {
    const a = dom('[docs](https://example.com/x?y=1)').querySelector('a');
    expect(a.getAttribute('href')).toBe('https://example.com/x?y=1');
    expect(a.getAttribute('target')).toBe('_blank');
    expect(a.getAttribute('rel')).toBe('noopener noreferrer nofollow');
  });

  it('keeps app-relative links and mailto', () => {
    expect(dom('[i](/issues/OXI-1)').querySelector('a').getAttribute('href')).toBe('/issues/OXI-1');
    expect(dom('[m](mailto:a@b.c)').querySelector('a').getAttribute('href')).toBe('mailto:a@b.c');
    expect(dom('<https://x.io>').querySelector('a').getAttribute('href')).toBe('https://x.io');
  });
});

describe('renderMarkdown XSS', () => {
  const payloads = [
    '<script>alert(1)</script>',
    '<img src=x onerror=alert(1)>',
    '<svg onload=alert(1)>',
    '<iframe src="javascript:alert(1)"></iframe>',
    '<a href="javascript:alert(1)">x</a>',
    '<details open ontoggle=alert(1)>',
    '<style>body{display:none}</style>',
    '<form action="https://evil"><input name=x></form>',
    '<math><mi xlink:href="javascript:alert(1)">x</mi></math>',
    '<div id="main" class="x" style="position:fixed">clobber</div>',
    '<noscript><p title="</noscript><img src=x onerror=alert(1)>">',
    '<!--><img src=x onerror=alert(1)>-->',
  ];

  it.each(payloads)('neutralises raw HTML: %s', (p) => {
    const f = dom(p);
    // Raw HTML is shown as text, never parsed into elements.
    expect(f.querySelectorAll('script, img, svg, iframe, style, form, input, math, details, noscript, div')).toHaveLength(0);
    expect(attrsEverywhere(f).filter((a) => /^on|^style$|^id$|^class$|^name$/.test(a))).toEqual([]);
  });

  it('lets no class through but those of layout blocks', () => {
    const f = dom('```md-word\nx\n```\n\n~~~"md-w-50 md-grid md-by-number\ny\n~~~\n\n:::figure{width=50}\n![a](/a.png)\n:::');
    expect(f.querySelectorAll('pre code')).toHaveLength(2);
    expect([...f.querySelectorAll('[class]')].map((el) => el.className)).toEqual(['md-figure md-align-center md-w-50']);
  });

  const badLinks = [
    '[x](javascript:alert(1))',
    '[x](JaVaScRiPt:alert(1))',
    '[x](  javascript:alert(1))',
    '[x](java&#x09;script:alert(1))',
    '[x](&#106;avascript:alert(1))',
    '[x](vbscript:msgbox(1))',
    '[x](data:text/html;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==)',
    '[x](//evil.example/path)',
    '[x](file:///etc/passwd)',
    '<javascript:alert(1)>',
    '[x][r]\n\n[r]: javascript:alert(1)',
  ];

  it.each(badLinks)('drops dangerous link targets: %s', (md) => {
    for (const a of dom(md).querySelectorAll('a')) {
      const href = a.getAttribute('href');
      expect(href === null || /^(https?:|mailto:|\/(?!\/)|#)/i.test(href)).toBe(true);
    }
    expect(html(md)).not.toMatch(/(href|src)="\s*(javascript|vbscript|data):/i);
  });

  it('links remote images instead of loading them unless allowed (they reveal your IP)', () => {
    const blocked = dom('![cat](https://img.example/cat.png)');
    expect(blocked.querySelector('img')).toBeNull();
    const a = blocked.querySelector('a');
    expect(a.getAttribute('href')).toBe('https://img.example/cat.png');
    expect(a.textContent).toBe('Image: cat (img.example)');
    // Same-origin images are not remote.
    expect(dom('![logo](/assets/logo.png)').querySelector('img').getAttribute('src')).toBe('/assets/logo.png');
  });

  it('only loads images over https, without a referrer', () => {
    const ok = remote('![cat](https://img.example/cat.png "Cat")').querySelector('img');
    expect(ok.getAttribute('src')).toBe('https://img.example/cat.png');
    expect(ok.getAttribute('referrerpolicy')).toBe('no-referrer');
    expect(ok.getAttribute('loading')).toBe('lazy');
    for (const md of ['![x](javascript:alert(1))', '![x](http://tracker/p.gif)', '![x](data:image/svg+xml,<svg onload=alert(1)>)']) {
      const img = remote(md).querySelector('img');
      expect(img?.getAttribute('src') ?? null).toBeNull();
    }
  });

  it('escapes attribute breakouts in titles and alt text', () => {
    const f = remote('[x](https://a.b "\" onmouseover=\"alert(1)") ![a" onerror="alert(1)](https://a.b/c.png)');
    expect(attrsEverywhere(f).some((a) => a.startsWith('on'))).toBe(false);
  });
});

describe('hostile structure', () => {
  it('renders absurdly deep nesting without blowing the stack', () => {
    for (const md of ['> '.repeat(3000) + 'deep quote', '- '.repeat(5000) + 'deep list', '  '.repeat(4000) + '- indented']) {
      const started = Date.now();
      const out = renderMarkdown(md);
      expect(out).toContain('deep'.slice(0, 2));
      expect(Date.now() - started).toBeLessThan(2000);
    }
  });

  it.each([
    ['_a runs', '_a'.repeat(50000)],
    ['*a runs', '*a'.repeat(50000)],
    ['**a runs', '**a'.repeat(33000)],
    ['~~a runs', '~~a'.repeat(33000)],
    ['brackets', '['.repeat(100000)],
    ['backticks', '`a'.repeat(50000)],
    ['angle brackets', '<a'.repeat(50000)],
    ['link openers', '[a]('.repeat(25000)],
    ['character references in an address', `https://x.io/?${'&amp;a'.repeat(15000)}`],
  ])('renders %s within the frame budget', (_, md) => {
    renderMarkdown('warm up *the* parser');
    const started = performance.now();
    const out = renderMarkdown(md);
    expect(performance.now() - started).toBeLessThan(200);
    expect(out.length).toBeGreaterThan(0);
  });

  it('escapes delimiters only in paragraphs that have absurdly many, never in code', () => {
    const heavy = '_a'.repeat(400);
    const escaped = '\\_a'.repeat(400);
    expect(defuseEmphasis(heavy)).toBe(escaped);
    expect(defuseEmphasis(`normal _one_\n\n${heavy}`)).toBe(`normal _one_\n\n${escaped}`);
    const fenced = ['```', heavy, '```'].join('\n');
    expect(defuseEmphasis(fenced)).toBe(fenced);
  });

  it('still renders ordinary emphasis', () => {
    expect(renderMarkdown('some _emphasis_ and **strong** text')).toContain('<em>emphasis</em>');
  });

  it('caps nesting markers and indentation but keeps the text', () => {
    expect(capNesting('> '.repeat(100) + 'x')).toBe('> '.repeat(16) + 'x');
    expect(capNesting('- '.repeat(100) + 'x')).toBe('- '.repeat(16) + 'x');
    expect(capNesting(' '.repeat(500) + 'x')).toBe(' '.repeat(64) + 'x');
    expect(capNesting('> - nested\n    code')).toBe('> - nested\n    code');
  });

  it('falls back to escaped text when the parser fails', () => {
    const out = renderSafely('<b>hi</b> & bye', () => {
      throw new RangeError('Maximum call stack size exceeded');
    });
    expect(out).toBe('<pre class="markdown-fallback">&lt;b&gt;hi&lt;/b&gt; &amp; bye</pre>');
  });

  it('drops bidi override controls that can disguise text', () => {
    expect(renderMarkdown('safe \u202Eevil\u202C text \u2066x\u2069')).not.toMatch(/[\u202A-\u202E\u2066-\u2069]/);
  });

  it('drops them also when they are written as references, wherever a text has any', () => {
    const refs = ['&#x202e;', '&#8238;', '&#x202E;', '&#x2066;', '&#x2069;'];
    for (const ref of refs) {
      for (const text of [`${ref}knab`, `[${ref}knab](https://moc.live/x)`, `[a](https://moc.live/x "${ref}knab")`, `![${ref}knab](https://moc.live/x.png)`, `![${ref}knab](/x.png "${ref}")`, `:::figure\n![x](/x.png)\n${ref}knab\n:::`, `| ${ref}a |\n|---|\n| ${ref}b |`]) {
        for (const remoteImages of [false, true]) {
          expect(renderMarkdown(text, { remoteImages })).not.toMatch(/[\u202A-\u202E\u2066-\u2069]/);
        }
      }
    }
    // Words about them stay words.
    expect(dom('`&#x202e;`').textContent.trim()).toBe('&#x202e;');
  });

  it('keeps the name of a remote image and its host apart', () => {
    const a = dom('![שלום (evil.example)](https://img.example/x.png)').querySelector('a');
    expect(a.textContent).toBe('Image: שלום (evil.example) (img.example)');
    expect([...a.querySelectorAll('bdi')].map((b) => b.textContent)).toEqual(['שלום (evil.example)', 'img.example']);
    expect(dom('<bdi>x</bdi>').querySelector('bdi')).toBeNull();
  });
});

// A browser drops tabs and line ends from a URL, trims control characters and
// reads `\` as `/`: what counts is where it ends up, not how it is spelled.
describe('addresses that say one thing and go elsewhere', () => {
  const TRICKS = [
    '/\t/evil.example/x.png',
    '/\n/evil.example/x.png',
    '/\r\n/evil.example/x.png',
    '\t//evil.example/x.png',
    '\u0001//evil.example/x.png',
    '\u0000/\t/evil.example/x.png',
    '/\\evil.example/x.png',
    '\\\\evil.example/x.png',
    '\\/evil.example/x.png',
    '/\t\\evil.example/x.png',
    '//evil.example/x.png',
    '///evil.example/x.png',
    'https:evil.example/x.png',
    'https:///evil.example/x.png',
    'https://good.example@evil.example/x.png',
    'https://good.example:pw@evil.example/x.png',
    'java\tscript:alert(1)',
    '\u0001javascript:alert(1)',
    'data:image/svg+xml,x',
    'https://',
  ];
  const place = (href) => new URL(href, location.href);

  it.each(TRICKS.map((t) => [JSON.stringify(t), t]))('%s is neither a link nor an image', (_, url) => {
    expect(isSafeHref(url)).toBe(false);
    expect(isSafeSrc(url)).toBe(false);
    expect(imagePolicy(url, 'x', false)).toBeNull();
    expect(imagePolicy(url, 'x', true)).toBeNull();
  });

  const spelled = TRICKS.flatMap((url) => [
    `![a](<${url}>) [b](<${url}>)`,
    `![a](${url}) [b](${url})`,
    `![a][r] [b][r]\n\n[r]: <${url}>`,
    `![a](${url.replaceAll('\t', '&Tab;').replaceAll('\n', '&NewLine;')}) [b](${url.replaceAll('\t', '&#9;')})`,
  ]);
  it.each(spelled.map((s) => [JSON.stringify(s), s]))('loads nothing from elsewhere: %s', (_, md) => {
    const out = dom(md);
    for (const img of out.querySelectorAll('img[src]')) expect(place(img.getAttribute('src')).origin).toBe(location.origin);
    for (const a of out.querySelectorAll('a[href]')) {
      const to = place(a.getAttribute('href'));
      // Linked as what it is, or not at all: never spelled as a path of ours.
      if (to.origin !== location.origin) expect(a.getAttribute('href')).toMatch(/^https:\/\/[^/@\\\s]/);
      expect(to.username).toBe('');
    }
  });

  // Each character of a trick, spelled as a character reference: read once, before the check.
  const REFS = { '\t': ['&Tab;', '&#9;', '&#x9;'], '\n': ['&NewLine;', '&#10;'], '\r': ['&#13;'], '/': ['&sol;', '&#47;', '&#x2F;'], '\\': ['&bsol;', '&#92;'], ':': ['&colon;', '&#58;'], '@': ['&commat;', '&#64;'], '\u0001': ['&#1;'], j: ['&#106;'] };
  const coded = TRICKS.flatMap((url) => [0, 1, 2].map((n) => [...url].map((c) => REFS[c]?.[n % REFS[c].length] ?? c).join('')));
  it.each([...new Set(coded)])('is not fooled by character references: %s', (url) => {
    const spellings = [`![a](<${url}>) [b](<${url}>)`, `![a](${url}) [b](${url})`, `![a][r] [b][r]\n\n[r]: <${url}>`, `:::figure\n![a](${url})\n:::`];
    for (const md of spellings) {
      for (const render of [dom, remote]) {
        const out = render(md);
        expect([...out.querySelectorAll('img[src], a[href]')].map((el) => el.outerHTML)).toEqual([]);
      }
    }
  });

  it.each(['/&amp;#9;/evil.example', '/&amp;Tab;/evil.example', '&amp;#47;/evil.example', '&#38;#106;avascript:alert(1)'])('reads a character reference once: %s', (url) => {
    for (const a of dom(`[a](${url})`).querySelectorAll('a[href]')) expect(place(a.getAttribute('href')).origin).toBe(location.origin);
  });

  it('reads the character references of an image name once, however it is formatted', () => {
    expect(remote('![&amp;amp;lt; **&amp;amp;**](/a.png)').querySelector('img').alt).toBe('&amp;lt; &amp;');
  });

  it('goes where the text says', () => {
    const to = 'https://x.io/?a=1&b=2';
    for (const md of ['https://x.io/?a=1&amp;b=2', '<https://x.io/?a=1&amp;b=2>', '[t](https://x.io/?a=1&#38;b=2)', '[t][r]\n\n[r]: https://x.io/?a=1&amp;b=2', '![i](https://x.io/?a=1&amp;b=2)', 'https://x.io/?a=1&b=2']) {
      const a = dom(md).querySelector('a');
      expect(a.getAttribute('href')).toBe(to);
      if (a.textContent.startsWith('http')) expect(a.textContent).toBe(to);
    }
    expect(remote('![q &amp; *r*](https://x.io/?a=1&amp;b=2 "s &quot;t&quot;")').querySelector('img').outerHTML).toContain('src="https://x.io/?a=1&amp;b=2" alt="q &amp; r" title="s &quot;t&quot;"');
    expect(dom('[t](/a "x &lt;b&gt;")').querySelector('a').title).toBe('x <b>');
  });

  it.each(['https://x.io/?a=1&copy=2&lang=3', 'https://x.io/?a&notit;', 'https://x.io/?a&foo;b', 'https://x.io/?a&;b'])('leaves what is no character reference: %s', (url) => {
    expect(dom(`[t](${url})`).querySelector('a').getAttribute('href')).toBe(url);
  });

  it.each(['&#x202e;', '&#x2066;', '\u202e', '&#9;&#x202c;'])('judges an address without what is taken out of it: %s', (hidden) => {
    for (const address of [`/${hidden}/evil.test/2.png`, `${hidden}//evil.test/2.png`, `/${hidden}\\\\evil.test/2.png`, `java${hidden}script:alert(1)`]) {
      for (const md of [`![x](${address}) [x](${address})`, `![x][r] [x][r]\n\n[r]: ${address}`, `:::figure\n![x](${address})\n:::`]) {
        for (const render of [dom, remote]) expect([...render(md).querySelectorAll('[src], [href]')].map((el) => el.outerHTML)).toEqual([]);
      }
    }
    expect(dom(`[x](/pro${hidden}jects)`).querySelector('a').getAttribute('href')).toBe('/projects');
  });

  it('writes the address the browser will use', () => {
    // `\` ends the host: this goes to evil.example, and says so.
    expect(imagePolicy('https:/\t/evil.example\\@good.example/x.png', 'x', false)).toMatchObject({ host: 'evil.example', href: 'https://evil.example/@good.example/x.png' });
    for (const host of ['@x.test', '\ufeffx.\u00adtest', 'x\u3002test', 'X.test:443']) expect(safeHref(`https://${host}/A?b=C`)).toBe('https://x.test/A?b=C');
    expect(safeHref('/a\\b?c=\\#\\')).toBe('/a/b?c=\\#\\');
    expect(dom('[a](<https://exa\tmple.com/x>)').querySelector('a').getAttribute('href')).toBe('https://example.com/x');
    for (const ok of ['/projects/A?x=1#y', '#top', 'https://example.com/a@b', 'http://example.com', 'mailto:ada@example.com']) expect(isSafeHref(ok)).toBe(true);
    for (const no of ['x/y', '?a', 'http://example.com/a.png', 'mailto:', '']) expect(isSafeSrc(no)).toBe(false);
  });
});
