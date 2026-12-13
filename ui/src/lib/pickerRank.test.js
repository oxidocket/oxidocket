// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { rankOptions } from './pickerRank.js';

const labels = (list) => list.map((i) => i.label);
const priorities = ['Highest', 'High', 'Medium', 'Low', 'Lowest'].map((label) => ({ id: label.toLowerCase(), label }));
const statuses = ['To Do', 'In Progress', 'In Review', 'Done'].map((label) => ({ id: label, label }));

describe('rankOptions', () => {
  it('puts an exact label match first', () => {
    expect(labels(rankOptions('high', priorities))[0]).toBe('High');
    expect(labels(rankOptions('LOW', priorities))[0]).toBe('Low');
  });

  it('prefers a label prefix, then a word prefix, over fuzzy matches', () => {
    expect(labels(rankOptions('hig', priorities)).slice(0, 2)).toEqual(['High', 'Highest']);
    expect(labels(rankOptions('prog', statuses))[0]).toBe('In Progress');
    expect(labels(rankOptions('rev', statuses))[0]).toBe('In Review');
    expect(labels(rankOptions('in', statuses)).slice(0, 2).sort()).toEqual(['In Progress', 'In Review']);
  });

  it('still finds fuzzy matches, and keywords', () => {
    expect(labels(rankOptions('inpr', statuses))[0]).toBe('In Progress');
    const people = [
      { id: 'a', label: 'Ada Lovelace', keywords: 'ada' },
      { id: 'g', label: 'Grace Hopper', keywords: 'grace' },
    ];
    expect(labels(rankOptions('lovel', people))).toEqual(['Ada Lovelace']);
  });

  it('keeps the original order with an empty query', () => {
    expect(rankOptions('  ', priorities)).toEqual(priorities);
  });
});
