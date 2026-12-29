// SPDX-License-Identifier: MPL-2.0

// What an API key may do on the `/mcp` endpoint (see docs/mcp.md). The ids are
// the API's closed enum, in its order. A grant opens tools and says nothing about
// the REST API, but for `spaces.include`: that holds for the whole key. None goes
// beyond what the key's owner may do.

/** The scope the API reports for a key made only for `/mcp` (no REST access). */
export const MCP_ONLY = 'mcp';

/** Not a tool: with it, all that the key may do also covers personal spaces. */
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
  { id: 'pages.update', label: 'Edit pages', body: 'Change the title and text of pages, and move them within their project. Includes reading them.' },
  { id: 'pages.delete', label: 'Move pages to the trash', body: 'Along with the pages below them. They can be restored for 30 days. Includes reading them.' },
  {
    id: SPACES,
    label: 'Include personal projects',
    body: 'Your own, even if it is private, and those of others that you can open: whatever you allow above then holds there too, over the REST API and for agents. Without this, the token cannot see that there are any.',
  },
];

/** The one for personal spaces, which the screen shows on its own. */
export const SPACES_GRANT = MCP_GRANTS.find((g) => g.id === SPACES);

/** The others, as the screen groups them. */
export const GRANT_GROUPS = [
  { id: 'issues', label: 'Issues' },
  { id: 'pages', label: 'Pages' },
  { id: 'users', label: 'People' },
].map((group) => ({ ...group, grants: MCP_GRANTS.filter((g) => g.id.split('.')[0] === group.id) }));

const NEED_READING = ['pages.update', 'pages.delete'];

/** Whether `pages.read` comes with what else was chosen. */
export function needsReading(grants) {
  return grants.some((id) => NEED_READING.includes(id));
}

/** Personal spaces have pages: is there something that could reach those? */
export function allowsSpaces(scopes, grants) {
  return scopes.length > 0 || grants.some((id) => id.startsWith('pages.'));
}

/** What the server accepts of a choice: with what it needs, without what is of no use. */
export function settle(scopes, grants) {
  let all = grants;
  if (needsReading(all) && !all.includes('pages.read')) all = [...all, 'pages.read'];
  if (all.includes(SPACES) && !allowsSpaces(scopes, all)) all = all.filter((id) => id !== SPACES);
  return all;
}

const REST = {
  read: 'Read everything that you can, over the REST API',
  write: 'Read and change everything that you can, over the REST API',
  admin: 'Read and change everything that you can, and manage this instance, over the REST API',
};

// True with and without personal spaces: signed on as someone, all of theirs is open.
const RESETS =
  'It can reset the passwords of others. Whoever has the token can then sign on as them and see everything of theirs, personal projects included.';

/** The grants of a listed key that open tools to agents. */
export function toolGrants(grants) {
  return (grants ?? []).filter((g) => g !== SPACES);
}

/** All that a token with this access can do, in one short list. */
export function accessSummary(scopes, grants) {
  if (missingAccess(scopes, grants)) return [];
  const strongest = ['admin', 'write', 'read'].find((s) => scopes.includes(s));
  const open = toolGrants(grants);
  const tools = MCP_GRANTS.filter((g) => open.includes(g.id)).map((g) => g.label.toLowerCase());
  return [
    strongest ? `${REST[strongest]}. An agent that has the token can do this too.` : 'Nothing over the REST API.',
    tools.length ? `As an agent (MCP): ${tools.join(', ')}.` : 'No tools for agents (MCP).',
    grants.includes(SPACES)
      ? 'All of this also in your personal project, and in those of others that you can open.'
      : 'Nothing in personal projects, not even in yours.',
    ...(strongest === 'admin' ? [RESETS] : []),
  ];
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
