// SPDX-License-Identifier: MPL-2.0

// Plain-language descriptions of issue history entries (`/issues/{key}/activity`).
// History stores references as the objects they were at the time
// (`{ name }`, `{ display_name }`, `{ key }`), so names stay as they were.
import { stripBidi } from './text.js';

const LINK_WORDS = { blocks: 'blocks', is_blocked_by: 'is blocked by', relates_to: 'relates to', duplicates: 'duplicates', is_duplicated_by: 'is duplicated by' };
const PRIORITY = { highest: 'Highest', high: 'High', medium: 'Medium', low: 'Low', lowest: 'Lowest' };

const person = (u) => u?.display_name || u?.username || 'someone';
const fmtDate = (d) => {
  const t = new Date(`${d}T00:00:00`);
  return Number.isNaN(t.getTime()) ? String(d) : t.toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' });
};

/**
 * @param {{ field?: string, old?: any, new?: any }} a
 * @returns {{ text: string, from?: string, to?: string }}
 */
export function describeChange(a) {
  const o = a.old ?? null;
  const n = a.new ?? null;
  switch (a.field) {
    case 'status':
      return { text: 'changed the status', from: o?.name, to: n?.name };
    case 'type':
      return { text: 'changed the type', from: o?.name, to: n?.name };
    case 'priority':
      return { text: 'changed the priority', from: PRIORITY[o] ?? o, to: PRIORITY[n] ?? n };
    case 'assignee':
      if (!n) return { text: `unassigned ${person(o)}` };
      return { text: o ? `reassigned from ${person(o)} to ${person(n)}` : `assigned ${person(n)}` };
    case 'summary':
      return { text: 'renamed the issue', from: stripBidi(o ?? ''), to: stripBidi(n ?? '') };
    case 'description':
      return { text: n ? (o ? 'edited the description' : 'added a description') : 'removed the description' };
    case 'labels': {
      const before = new Set(o ?? []);
      const after = new Set(n ?? []);
      const added = [...after].filter((l) => !before.has(l));
      const removed = [...before].filter((l) => !after.has(l));
      const parts = [];
      if (added.length) parts.push(`added ${added.length === 1 ? 'label' : 'labels'} ${added.join(', ')}`);
      if (removed.length) parts.push(`removed ${removed.length === 1 ? 'label' : 'labels'} ${removed.join(', ')}`);
      return { text: parts.join(' and ') || 'changed the labels' };
    }
    case 'due_date':
      return { text: n ? (o ? `moved the due date to ${fmtDate(n)}` : `set the due date to ${fmtDate(n)}`) : 'cleared the due date' };
    case 'estimate':
      return { text: n === null ? 'cleared the estimate' : `estimated ${n} ${n === 1 ? 'point' : 'points'}`, from: o === null ? undefined : String(o) };
    case 'parent':
      return { text: n ? `moved it under ${n.key}` : `detached it from ${o?.key ?? 'its parent'}` };
    case 'links':
      if (n) return { text: `linked: ${LINK_WORDS[n.kind] ?? n.kind} ${n.issue}` };
      return { text: `removed the link: ${LINK_WORDS[o?.kind] ?? o?.kind} ${o?.issue ?? ''}`.trim() };
    default:
      return { text: `changed ${String(a.field ?? 'the issue').replace('_', ' ')}` };
  }
}

/** Short words for a live update: "status", "assignee and priority". */
export function fieldsPhrase(fields = []) {
  const words = fields.filter((f) => f !== 'rank').map((f) => f.replace('_', ' '));
  if (!words.length) return fields.includes('rank') ? 'its position' : 'it';
  return words.length === 1 ? words[0] : `${words.slice(0, -1).join(', ')} and ${words.at(-1)}`;
}
