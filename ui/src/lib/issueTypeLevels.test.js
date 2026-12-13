// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { LEVELS, levelLabel } from './issueTypeLevels.js';

describe('issue type levels', () => {
  it('describes each level with its usual type as an example', () => {
    expect(LEVELS.map((l) => l.label)).toEqual(['Parent: groups other issues (like an epic)', 'Standard (story, task, bug)', 'Child: a step within another issue (like a sub-task)']);
    expect(levelLabel(1, 'Initiative')).toBe('Parent: groups other issues (like an epic)');
  });
  it('leaves out the example when it is the type itself', () => {
    expect(levelLabel(1, 'Epic')).toBe('Parent: groups other issues');
    expect(levelLabel(-1, 'Sub-task')).toBe('Child: a step within another issue');
    expect(levelLabel(0, 'Bug')).toBe('Standard');
    expect(levelLabel(0, 'Spike')).toBe('Standard (story, task, bug)');
    expect(levelLabel(5)).toBe('Level 5');
  });
});
