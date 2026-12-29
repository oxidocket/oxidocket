// SPDX-License-Identifier: MPL-2.0

import { afterEach, expect, it } from 'vitest';
import { placeOf, titleOf } from './cards.js';
import { spaces } from '../state/spaces.svelte.js';
import { projects } from '../state/projects.svelte.js';
import { session } from '../state/session.svelte.js';

const card = (more = {}) => ({ id: 'g', short_id: 'p4x8w2nc', title: 'Backups', path: '/x', project: { id: 'p', key: 'OPS', name: 'Operations', kind: 'team' }, space: null, ancestors: [], ...more });
const above = (...titles) => titles.map((title, i) => ({ id: `${i}`, short_id: `${i}`, title, slug: 's' }));

afterEach(() => {
  session.user = null;
  spaces.items = [];
  projects.items = [];
});

it('tells projects of the same name apart by their keys', () => {
  projects.items = [{ key: 'OPS', name: 'Operations' }, { key: 'OPE', name: 'Operations' }];
  expect(placeOf(card({ ancestors: above('Data') }))).toBe('Operations (OPS) / Data');
  projects.items = [{ key: 'OPS', name: 'Operations' }];
  expect(placeOf(card())).toBe('Operations');
});

it('says where a page is, from the outside in', () => {
  expect(placeOf(card())).toBe('Operations');
  expect(placeOf(card({ ancestors: above('Runbooks', 'Data') }))).toBe('Operations / Runbooks / Data');
});

it('shortens a deep place in its middle, as its ends say most', () => {
  expect(placeOf(card({ ancestors: above('A', 'B', 'C', 'D') }))).toBe('Operations / A / … / D');
});

it('names a personal project after its person, and your own as yours', () => {
  const inSpace = card({ project: { id: 's', key: null, name: 'ada', kind: 'personal' }, space: { name: 'ada' }, ancestors: above('Notes') });
  expect(placeOf(inSpace)).toBe('ada’s personal project / Notes');
  session.user = { id: 'a' };
  spaces.items = [{ id: 's', name: 'ada', owner: { id: 'a' } }];
  expect(placeOf(inSpace)).toBe('My personal project / Notes');
});

it('takes out what could turn the words around', () => {
  expect(titleOf(card({ title: 'pay\u202Eredlof' }))).toBe('payredlof');
  expect(placeOf(card({ ancestors: above('a\u2066b') }))).toBe('Operations / ab');
});
