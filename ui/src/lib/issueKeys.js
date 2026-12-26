// SPDX-License-Identifier: MPL-2.0

/** Does this address show the issue: on its own page, or beside a list or board? */
export function showsIssue(href, key) {
  const url = new URL(href, 'http://x');
  const shown = url.searchParams.get('issue') ?? /^\/issues\/([^/]+)/.exec(url.pathname)?.[1];
  return shown?.toUpperCase() === key.toUpperCase();
}

// Single-key shortcuts of the issue screens, in one place so they can be
// checked against the shell's bindings (commands.test.js) and shown in help.
export const ISSUE_KEYS = {
  create: 'c',
  next: 'j',
  prev: 'k',
  select: 'x',
  open: 'enter',
  status: 's',
  assign: 'a',
  assignMe: 'i',
  priority: 'p',
  labels: 'l',
  comment: 'm',
  filter: 'f',
  editDescription: 'e',
};
