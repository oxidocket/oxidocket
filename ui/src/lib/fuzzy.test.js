// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { score, rank, highlight, filterList } from './fuzzy.js';

describe('score', () => {
  it('returns null when the query is not a subsequence', () => {
    expect(score('xyz', 'Projects')).toBeNull();
    expect(score('ptt', 'Projects')).toBeNull();
  });

  it('matches everything for an empty query', () => {
    expect(score('', 'Anything')).toEqual({ score: 0, indices: [] });
  });

  it('is case-insensitive and reports matched indices', () => {
    expect(score('prj', 'Projects').indices).toEqual([0, 1, 3]);
  });

  it('ranks prefix over mid-word matches', () => {
    expect(score('set', 'Settings').score).toBeGreaterThan(score('set', 'Reset theme').score);
  });

  it('ranks contiguous over scattered matches', () => {
    expect(score('tok', 'API tokens').score).toBeGreaterThan(score('tok', 'Theme: dark (toggle) k').score);
  });

  it('rewards word-boundary acronyms', () => {
    expect(score('gp', 'Go to projects').score).toBeGreaterThan(score('gp', 'Logging pipeline').score);
  });

  it('prefers shorter candidates for equal matches', () => {
    expect(score('api', 'API').score).toBeGreaterThan(score('api', 'API explorer and more').score);
  });

  it('finds the best alignment, not just the first', () => {
    // greedy matching would take the "t" in "Sett" and miss the word start "T"
    const r = score('st', 'Settings: Tokens');
    expect(r.indices).toEqual([0, 10]);
    expect(score('tok', 'Settings: Tokens').indices).toEqual([10, 11, 12]);
  });

  it('ignores whitespace in the query', () => {
    expect(score('go p', 'Go to projects')).not.toBeNull();
  });
});

describe('rank', () => {
  const items = [
    { title: 'Go to home' },
    { title: 'Go to projects' },
    { title: 'Create API token', keywords: 'pat personal access' },
    { title: 'Switch to light theme' },
  ];

  it('orders matches by score and drops non-matches', () => {
    const r = rank('proj', items, (i) => i.title);
    expect(r.map((x) => x.item.title)).toEqual(['Go to projects']);
  });

  it('can match on secondary keywords with a lower weight', () => {
    const r = rank('pat', items, (i) => i.title, (i) => i.keywords);
    expect(r[0].item.title).toBe('Create API token');
    expect(r[0].indices).toEqual([]);
  });

  it('matches a hyphenated query on keyword words, as the keywords are split', () => {
    const r = rank('sign-in', [{ title: 'Go to admin sign-on', keywords: 'sign in sso' }], (i) => i.title, (i) => i.keywords);
    expect(r.map((x) => x.item.title)).toEqual(['Go to admin sign-on']);
  });

  it('preserves input order for an empty query', () => {
    expect(rank('', items, (i) => i.title).map((x) => x.item)).toEqual(items);
  });
});

describe('filterList', () => {
  const projects = [
    { name: 'Platform', key: 'PLAT', desc: 'Kubernetes and CI' },
    { name: 'Payments', key: 'PAY', desc: 'Checkout and billing' },
    { name: 'Security', key: 'SEC', desc: 'Audits, pentest findings and hardening' },
  ];
  const run = (q) => filterList(q, projects, (p) => `${p.name} ${p.key}`, (p) => p.desc).map((p) => p.key);

  it('fuzzy-matches the primary text but only substring-matches the rest', () => {
    expect(run('pla')).toEqual(['PLAT']);
    expect(run('pa')).toEqual(['PAY']); // not P…a scattered in "Platform"
    expect(run('billing')).toEqual(['PAY']);
  });
  it('returns everything for an empty query', () => {
    expect(run(' ')).toEqual(['PLAT', 'PAY', 'SEC']);
  });
});

describe('highlight', () => {
  it('splits text into matched and unmatched runs', () => {
    expect(highlight('Projects', [0, 1, 3])).toEqual([
      { text: 'Pr', match: true },
      { text: 'o', match: false },
      { text: 'j', match: true },
      { text: 'ects', match: false },
    ]);
  });
});
