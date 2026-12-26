// SPDX-License-Identifier: MPL-2.0

// Opening issues by key, from the palette, links and shortcuts.
import { nav, navigate } from '../state/nav.svelte.js';
import { issueUi } from '../state/issueUi.svelte.js';
import { parseIssueKey, toSearch } from '../lib/issueFilters.js';

/**
 * Open an issue: in the side panel when you're on its project's list or read a
 * page (so you keep your place), otherwise on its own page.
 * @param {string} key
 */
export function openIssue(key) {
  const project = key.split('-')[0];
  const reading = nav.route?.name === 'page' && !nav.query.view && (nav.params.path || nav.params.id);
  if (reading || (nav.route?.name === 'project' && nav.params.key?.toUpperCase() === project)) {
    navigate(`${nav.path}${toSearch({ ...nav.query, issue: key })}`, { scroll: false });
  } else {
    navigate(`/issues/${encodeURIComponent(key)}`);
  }
}

/** A palette command for a typed issue key (`oxi-42`), or a bare number inside a project. */
export function issueJumpCommand(query) {
  let key = parseIssueKey(query);
  if (!key && /^\s*#?\d{1,9}\s*$/.test(query) && issueUi.contextProject) key = parseIssueKey(`${issueUi.contextProject}-${query.replace(/[#\s]/g, '')}`);
  if (!key) return null;
  return { id: `jump-${key}`, title: `Open ${key}`, group: 'Issue', icon: 'ticket', hint: 'Enter', transient: true, run: () => openIssue(key) };
}
