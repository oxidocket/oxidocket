// SPDX-License-Identifier: MPL-2.0
import { describe, expect, it, vi } from 'vitest';
import { expectLinear } from './testing.js';
import { columnValues, kindOf, sortOrder } from './tableSort.js';
import { guessedThousands } from './cellValues.js';

/** The column as its reader sees it after a click: sorted by the kind that is found. */
const sorted = (texts, dir = 'asc') => sortOrder(texts, { dir, type: kindOf(texts) }).map((i) => texts[i]);

// Each list is in its right order; it is found again from the reverse.
const ORDERS = {
  number: [
    ['-3', '0', '2', '10', '1000'],
    ['−12.5', '-3', '0.5', '.75', '7'],
    ['$5', '$12.50', '$1,234.50', '$20,000'],
    ['5,5', '12,25', '1.234', '1.234.567'],
    ['3,50 €', '12,00 €', '1.234,50 €'],
    ['1 234', '12 345', '1 234 567'],
    ['12\u202f345,5', '1\u00a0234\u00a0567,0'],
    ["1'234.50", "12'345.00"],
    ['99,999', '1,00,000', '12,34,567'],
    ['(1,200)', '(40)', '0', '15'],
    ['-$7', '$-3', '$2'],
    ['CHF 5', 'CHF 12', 'EUR 100'],
    ['US$3', 'R$ 4', '¥500'],
    ['$1.50', '$2.5', '$10'],
    ['3 %', '12%', '100 %'],
    ['-2,5 %', '0,1 %', '33 %'],
    ['300 KB', '1.5 MB', '2 GB', '1 TB'],
    ['512 KiB', '1 MiB', '3 GiB'],
    ['950', '1.2k', '3M'],
    ['800 ms', '2 s', '1 min', '3 h', '2 days'],
    ['45m', '1h 30m', '2h', '1d 4h'],
    ['9 mm', '3 cm', '2 m', '1 km'],
    ['1 file', '3 files', '20 files'],
    ['~5', '<10', '≥ 20'],
    ['#2', '#10', '#100'],
    ['1e3', '2.5e4', '1e6'],
    ['٣', '١٢', '١٠٠'],
    ['５', '１２'],
    ['1998', '2005', '2026'],
    ['99 €', '350 €', '1.234 €', '2.500 €', '12.000 €'],
    ['EUR 99', 'EUR 1.234', 'EUR 12.000'],
    ['1.234', '7', '12.000', '99'],
    ['1.250 kg', '2.500 kg', '3 kg'],
    ['1.234 s', '2 s', '12.105 s'],
    ['0.750', '1.234', '99', '350'],
    ['1.234', '2.5', '99'],
    ['1.234', '99', '5000'],
    ['1.234', '2.500', '12.000'],
    ['1.250 KWD', '99 KWD'],
    ['20K', '900M', '1.5G', '10G', '2T'],
    ['3.2', '3.25', '3.5', '3.75'],
  ],
  date: [
    ['2025-12-31', '2026-01-02', '2026-10-01'],
    ['2026-03', '2026-11'],
    ['2026/3/5', '2026/12/1'],
    ['2026-03-01 09:05', '2026-03-01 14:00', '2026-03-02T08:00:00Z'],
    ['2026-03-01T10:00:00+02:00', '2026-03-01T09:00:00Z'],
    ['31.12.2025', '1.2.2026', '05.02.2026'],
    ['12/31/2025', '1/2/2026', '2/1/2026'],
    ['31/12/2025', '2/1/2026', '1/2/2026'],
    ['3/5/26 9:30 AM', '3/5/26 12:15 PM', '3/5/26 2:30 PM'],
    ['Dec 31, 2025', 'Jan 5, 2026', 'March 1st, 2026', 'Sept 2, 2026'],
    ['Wed, 31 Dec 2025', 'Fri, 2 Jan 2026'],
    ['31-Dec-25', '5-Jan-26'],
    ['May 2025', 'April 2026'],
    ['3 Feb', '20 Feb', '1 Nov'],
    ['24. Dezember 2025', '5. März 2026', '1. Mai 2026'],
    ['31 décembre 2025', '1er février 2026', '14 août 2026'],
    ['5 de enero de 2026', '1 de agosto de 2026'],
    ['31 grudnia 2025', '5 stycznia 2026', '1 października 2026'],
    ['31 декабря 2025', '5 января 2026', '1 мая 2026'],
    ['2025年12月31日', '2026年1月5日', '2026年10月1日'],
    ['2026. 3. 5.', '2026. 11. 1.'],
    ['Q4 2025', 'Q1 2026', 'Q2 2026'],
  ],
  text: [
    ['apple', 'Banana', 'cherry'],
    ['Ärger', 'Bär', 'Zebra'],
    ['OXI-9', 'OXI-12', 'OXI-100', 'WEB-1'],
    ['1.9', '1.10', '1.11'],
    ['1.9.3', '1.10.0', '1.10.2', '2.0'],
    ['3.8', '3.9', '3.11', '3.12'],
    ['1.9', '1.11', '2.0', '2.1'],
    ['v1.2', 'v1.10', 'v2.0-beta'],
    ['9:05', '12:45', '23:10'],
    ['10A', '10B', '10C', '12A'],
    ['192.168.0.9', '192.168.0.10'],
    ['5-10', '11-20', '21-50'],
    ['3 ago', 'Item 3', 'Item 20'],
    ['+1 555 123 4567', '+44 20 7946 0958'],
  ],
};
for (const [kind, lists] of Object.entries(ORDERS)) {
  describe(kind, () => {
    it.each(lists.map((list) => [list.join(' | '), list]))('%s', (_, list) => {
      expect(kindOf(list)).toBe(kind);
      expect(sorted(list.toReversed())).toEqual(list);
      expect(sorted(list, 'desc')).toEqual(list.toReversed());
    });
  });
}

describe('mixed columns', () => {
  it('puts what is of no use for the order last, and empty cells after that, either way', () => {
    const cells = ['', '7', 'n/a', '30', '—', '4', '12', '100', ' ', 'soon'];
    expect(kindOf(cells)).toBe('number');
    expect(sorted(cells)).toEqual(['4', '7', '12', '30', '100', 'n/a', '—', 'soon', '', ' ']);
    expect(sorted(cells, 'desc')).toEqual(['100', '30', '12', '7', '4', 'n/a', '—', 'soon', '', ' ']);
    expect(sorted(['b', '', '-', 'a'], 'desc')).toEqual(['b', 'a', '-', '']);
  });
  it('is text when many cells are not of one kind', () => {
    expect(kindOf(['3', 'many', '5', 'few'])).toBe('text');
    expect(kindOf(['2026-01-01', '5', 'x'])).toBe('text');
    expect(kindOf(['', '—'])).toBe('text');
    expect(kindOf([])).toBe('text');
  });
  it('takes `tbd` and `tba` for nothing', () => {
    expect(sorted(['TBD', '7', 'tba', '4'])).toEqual(['4', '7', 'TBD', 'tba']);
    expect(kindOf(['TBD', 'tba', '7'])).toBe('number');
  });
  it('knows the end of each month, and which way a time zone goes', () => {
    // A `Date` takes it for 3 March.
    expect(sortOrder(['2026-02-31', '2026-03-05'], { dir: 'asc', type: 'date' })).toEqual([1, 0]);
    expect(sorted(['2026-03-01T10:00:00-02:00', '2026-03-01T11:00:00Z'])).toEqual(['2026-03-01T11:00:00Z', '2026-03-01T10:00:00-02:00']);
  });
  it('takes an impossible day for no date', () => {
    expect(sortOrder(['2026-02-30', '2026-02-03'], { dir: 'asc', type: 'date' })).toEqual([1, 0]);
  });
  it('finds the number in a text when the author says it is one', () => {
    expect(sortOrder(['about 12 of 20', 'OXI-3', 'none', 'about 5'], { dir: 'asc', type: 'number' })).toEqual([1, 3, 0, 2]);
  });
  it('keeps the order of equal cells either way', () => {
    expect(sortOrder(['b', 'a', 'B', 'A'], { dir: 'asc', type: 'text' })).toEqual([1, 3, 0, 2]);
    expect(sortOrder(['b', 'a', 'B', 'A'], { dir: 'desc', type: 'text' })).toEqual([0, 2, 1, 3]);
  });
});

describe('a comparison', () => {
  const than = (texts, operand) => columnValues(texts, 'number', operand);
  it('reads what is compared as the column is written, and never the other way round', () => {
    expect(than(['1.234 €', '99 €'], '1.000').at(-1)).toBe(1000);
    expect(than(['1.234', '2.500'], '99').slice(0, 2)).toEqual([1.234, 2.5]);
    expect(than(['1.234', '2.500'], '1,5')).toEqual([1234, 2500, 1.5]);
    expect(than(['1.234,50 €', '2 €'], '1.5').slice(0, 2)).toEqual([1234.5, 2]);
  });
});

describe('the language of the reader', () => {
  const words = ['Zebra', 'Örn', 'Ärlig', 'Bo'];
  it('has no part in the author’s order', async () => {
    // As on a machine whose language is Swedish.
    const { Collator } = Intl;
    vi.stubGlobal('Intl', { ...Intl, Collator: function (language, options) { return new Collator(language ?? 'sv', options); } });
    vi.resetModules();
    try {
      const { sortOrder: order } = await import('./tableSort.js');
      const by = { dir: 'asc', type: 'text' };
      expect(order(words, by).map((i) => words[i])).toEqual(['Ärlig', 'Bo', 'Örn', 'Zebra']);
      expect(order(words, { ...by, own: true }).map((i) => words[i])).toEqual(['Bo', 'Zebra', 'Ärlig', 'Örn']);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

it('reads long columns and long cells in linear time', async () => {
  for (const cell of ['1,234.50 €', '1.50', '5 March 2026', '1.'.repeat(400), 'a'.repeat(900), '1 a'.repeat(300), `${' '.repeat(900)}x`]) {
    await expectLinear((n) => Array(n).fill(cell), kindOf, 200);
  }
});

it('knows when it can only guess what the points in amounts are', () => {
  expect(guessedThousands(['$3.459', '$4', ' $12.105 '])).toBe('3.459');
  expect(guessedThousands(['$3.459', '$4.00'])).toBe(null);
  expect(guessedThousands(['3.459', '4'])).toBe(null);
  expect(guessedThousands(['$1,234', '$4'])).toBe(null);
});
