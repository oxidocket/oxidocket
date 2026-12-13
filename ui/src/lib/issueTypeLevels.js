// SPDX-License-Identifier: MPL-2.0

// Issue type levels (the hierarchy: a parent is one level above), in words.
// Each names its usual type as an example, except for that type itself.

const BASE = [
  { value: '1', text: 'Parent: groups other issues', examples: ['epic'], example: '(like an epic)' },
  { value: '0', text: 'Standard', examples: ['story', 'task', 'bug'], example: '(story, task, bug)' },
  { value: '-1', text: 'Child: a step within another issue', examples: ['sub-task', 'subtask'], example: '(like a sub-task)' },
];

/** Options for a level select. */
export const LEVELS = BASE.map((l) => ({ value: l.value, label: `${l.text} ${l.example}` }));

/** A level in words for a type (named), without itself as the example. */
export function levelLabel(level, typeName = '') {
  const l = BASE.find((x) => Number(x.value) === level);
  if (!l) return `Level ${level}`;
  return l.examples.includes(typeName.trim().toLowerCase()) ? l.text : `${l.text} ${l.example}`;
}
