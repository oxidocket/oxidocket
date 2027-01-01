// SPDX-License-Identifier: MPL-2.0

// Picker options built from project metadata. Colours come from the API, so
// only plain hex values pass (safeColor).
import { safeColor } from '../lib/format.js';
import { PRIORITIES } from '../state/issues.svelte.js';

export const statusItems = (statuses) =>
  statuses.map((s) => ({ id: s.id, label: s.name, dot: safeColor(s.color, s.id), keywords: s.category.replace('_', ' ') }));

export const typeItems = (types) =>
  types.map((t) => ({ id: t.id, label: t.name, icon: t.icon, iconColor: safeColor(t.color, t.id) }));

/** Issues to choose from, by key. */
export const issueItems = (issues) =>
  issues.map((i) => ({ id: i.key, issueId: i.id, label: i.summary, hint: i.key, icon: i.type.icon, iconColor: safeColor(i.type.color, i.type.id), keywords: i.key }));

export const priorityItems = () => PRIORITIES.map((p) => ({ id: p.id, label: p.label, icon: p.icon }));


export const labelItems = (labels) => labels.map((l) => ({ id: l, label: l, icon: 'tag' }));

/** Labels are 1–50 characters without spaces or commas (server rule). */
export const validLabel = (s) => /^[^\s,]{1,50}$/u.test(s);
