// SPDX-License-Identifier: MPL-2.0

// What an API key may do on the `/mcp` endpoint (see docs/mcp.md). The ids are
// the API's closed enum, in its order. Grants are independent of the REST
// scopes, and a grant never goes beyond what the key's owner may do.

/** The scope the API reports for a key made only for `/mcp` (no REST access). */
export const MCP_ONLY = 'mcp';

/** Not a tool: the grants for pages also cover personal spaces. */
export const SPACES = 'spaces.include';

/** @type {{ id: string, label: string, body: string, danger?: boolean }[]} */
export const MCP_GRANTS = [
  { id: 'issues.search', label: 'Search issues', body: 'Find issues with OQL or plain text, in the projects you can see.' },
  { id: 'issues.read', label: 'Read issues', body: 'Open an issue with its comments.' },
  { id: 'issues.create', label: 'Create issues', body: 'Create issues in projects where you are a member.' },
  { id: 'issues.update', label: 'Edit issues', body: 'Change fields, move through the workflow, assign and comment.' },
  { id: 'issues.delete', label: 'Delete issues', body: 'Permanently delete issues you are allowed to delete. This cannot be undone.', danger: true },
  { id: 'users.find', label: 'Find users', body: 'Look people up by name or email address (email fragments: administrators only).' },
  { id: 'pages.search', label: 'Search pages', body: 'Find pages by words in their title or text, in the projects you can see.' },
  { id: 'pages.read', label: 'Read pages', body: 'List pages and read their text.' },
  { id: 'pages.create', label: 'Create pages', body: 'Create pages in projects where you are a member.' },
  { id: 'pages.update', label: 'Edit pages', body: 'Change the title and text of pages, and move them within their project.' },
  { id: 'pages.delete', label: 'Move pages to the trash', body: 'Along with the pages below them. They can be restored for 30 days.' },
  {
    id: SPACES,
    label: 'Include personal spaces',
    body: 'What you allow for pages above then also covers your personal space, even if it is private, and the spaces of others that you can open. Without this, an agent cannot see that they exist.',
  },
];

/** The grants as the screen groups them. */
export const GRANT_GROUPS = [
  { id: 'issues', label: 'Issues' },
  { id: 'pages', label: 'Pages' },
  { id: 'users', label: 'People' },
].map((group) => ({
  ...group,
  grants: MCP_GRANTS.filter((g) => (g.id === SPACES ? 'pages' : g.id.split('.')[0]) === group.id),
}));

/** Personal spaces only widen the grants for pages. */
export function allowsSpaces(grants) {
  return grants.some((id) => id.startsWith('pages.'));
}

/** `grants`, without personal spaces if there is no grant for pages. */
export function withSpaces(grants) {
  return allowsSpaces(grants) ? grants : grants.filter((id) => id !== SPACES);
}

/** The body of `POST /me/tokens`. */
export function createPayload({ name, scopes, grants, expires_at }) {
  return { name: name.trim(), scopes, mcp_grants: grants, expires_at };
}

/** An error to show when nothing is chosen, else null (the server checks too). */
export function missingAccess(scopes, grants) {
  return scopes.length || grants.length ? null : 'Choose at least one REST scope or MCP permission.';
}

/** The REST scopes of a listed key, without the MCP-only marker. */
export function restScopes(scopes) {
  return (scopes ?? []).filter((s) => s !== MCP_ONLY);
}

/**
 * How to connect an agent to this server. The command line reads the key from
 * `$OXIDOCKET_TOKEN`; the JSON form is for clients configured with a file.
 */
export function mcpSnippets(origin, token) {
  const url = `${origin}/mcp`;
  return {
    url,
    cli: `claude mcp add --transport http oxidocket ${url} --header "Authorization: Bearer $OXIDOCKET_TOKEN"`,
    json: JSON.stringify(
      { mcpServers: { oxidocket: { type: 'http', url, headers: { Authorization: `Bearer ${token}` } } } },
      null,
      2,
    ),
  };
}
