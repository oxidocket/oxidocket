// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0
import { describe, expect, it, vi } from 'vitest';
import { contentUrl } from '../lib/attachments.js';
import { holdsFiles, pastedFiles, takePictures } from './fromClipboard.js';

const ID = '0197f0a2-1111-4abc-8def-0123456789ab';
const PNG = `data:image/png;base64,${btoa('\x89PNG\r\n\x1a\nrest')}`;

describe('pastedFiles', () => {
  const data = (html) => ({ files: ['a'], getData: () => html });
  it.each([
    ['', ['a']],
    // A picture copied in a browser.
    ['<meta charset="utf-8"><img src="https://img.example/a.png">', ['a']],
    // Office programs and spreadsheets add a picture of the text.
    ['<p>Some text</p>', []],
    ['<table><tr><td><img src="x"></td></tr></table>', []],
    ['<img src="a"><img src="b">', []],
  ])('of %j', (html, files) => expect(pastedFiles(data(html))).toEqual(files));
  it('takes nothing for nothing', () => expect(pastedFiles(null)).toEqual([]));
});

it('knows files from text that is dragged', () => {
  expect(holdsFiles({ types: ['text/plain', 'Files'] })).toBe(true);
  expect(holdsFiles({ types: ['text/plain'] })).toBe(false);
  expect(holdsFiles(null)).toBe(false);
});

describe('takePictures', () => {
  it('takes those in the text, and leaves those on the web', () => {
    const take = vi.fn(() => ID);
    const { html, lost } = takePictures(`<p>x <img src="${PNG}" alt="Chart"> <img src="https://img.example/a.png"></p>`, take);
    expect(take).toHaveBeenCalledOnce();
    expect(take.mock.calls[0][0].name).toBe('Chart.png');
    expect(take.mock.calls[0][1]).toBe('png');
    expect(html).toContain(`src="${contentUrl(ID)}"`);
    expect(html).toContain('https://img.example/a.png');
    expect(lost).toBe(0);
  });
  it('counts what it cannot reach, and drawings that could hold a script', () => {
    const take = vi.fn();
    const { html, lost } = takePictures('<img src="file:///a.png"><img src="blob:x"><img src="data:image/svg+xml,<svg onload=alert(1)>">', take);
    expect([take.mock.calls.length, lost]).toEqual([0, 3]);
    expect(html).not.toContain('<img');
  });
  it('leaves other text as it is', () => expect(takePictures('<b>x</b>', vi.fn())).toEqual({ html: '<b>x</b>', lost: 0 }));
});
