// SPDX-License-Identifier: MPL-2.0

// Choices shared by the board dialogs and settings.

export const SWIMLANES = [
  { value: 'none', label: 'None' },
  { value: 'assignee', label: 'By assignee' },
  { value: 'parent', label: 'By parent (epic)' },
  { value: 'priority', label: 'By priority' },
  { value: 'type', label: 'By type' },
];

export const ROLES = [
  { value: 'member', label: 'Members and admins' },
  { value: 'admin', label: 'Project admins only' },
];

export const ORDERINGS = [
  { value: 'project', label: 'Project order (shared with the issue list and other boards)' },
  { value: 'board', label: 'Board order (this board only)' },
];
