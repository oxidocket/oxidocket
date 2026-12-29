// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { GRANT_GROUPS, MCP_GRANTS, MCP_ONLY, createPayload, restScopes, mcpSnippets, missingAccess, accessSummary, settle, toolGrants } from './mcpGrants.js';

describe('MCP grants', () => {
  it('lists the closed enum the API accepts, in the API order', () => {
    expect(MCP_GRANTS.map((g) => g.id)).toEqual([
      'issues.search',
      'issues.read',
      'issues.create',
      'issues.update',
      'issues.delete',
      'users.find',
      'pages.search',
      'pages.read',
      'pages.create',
      'pages.update',
      'pages.delete',
      'spaces.include',
    ]);
    // Each is in one of the groups the screen shows, but for personal spaces.
    expect(GRANT_GROUPS.flatMap((group) => group.grants)).toHaveLength(MCP_GRANTS.length - 1);
    for (const g of MCP_GRANTS) {
      expect(g.label.length).toBeGreaterThan(0);
      expect(g.body.length).toBeGreaterThan(10);
    }
    // The one that cannot be undone says so.
    expect(MCP_GRANTS.find((g) => g.id === 'issues.delete').danger).toBe(true);
  });

  it('builds the create body: scopes and grants are independent', () => {
    expect(createPayload({ name: ' CI ', scopes: ['read'], grants: [], expires_at: null })).toEqual({
      name: 'CI',
      scopes: ['read'],
      mcp_grants: [],
      expires_at: null,
    });
    expect(createPayload({ name: 'agent', scopes: [], grants: ['issues.read'], expires_at: 'x' })).toEqual({
      name: 'agent',
      scopes: [],
      mcp_grants: ['issues.read'],
      expires_at: 'x',
    });
  });

  it('includes personal projects only with something that could reach them', () => {
    expect(settle([], ['issues.read', 'spaces.include'])).toEqual(['issues.read']);
    for (const [scopes, grants] of [
      [[], ['spaces.include', 'pages.search']],
      [['read'], ['spaces.include']],
    ])
      expect(settle(scopes, grants)).toBe(grants);
    // Said in words that do not leave out what is private.
    expect(MCP_GRANTS.find((g) => g.id === 'spaces.include').body).toMatch(/private/);
  });

  it('adds reading to what cannot do without', () => {
    expect(settle([], ['pages.update'])).toEqual(['pages.update', 'pages.read']);
    expect(settle([], ['pages.delete'])).toEqual(['pages.delete', 'pages.read']);
    expect(settle([], ['pages.create'])).toEqual(['pages.create']);
  });

  it('says in one place what a token can do altogether', () => {
    expect(accessSummary([], [])).toEqual([]);
    expect(accessSummary(['read'], [])).toEqual([
      'Read everything that you can, over the REST API. An agent that has the token can do this too.',
      'No tools for agents (MCP).',
      'Nothing in personal projects, not even in yours.',
    ]);
    expect(accessSummary([], ['pages.read', 'issues.read', 'spaces.include'])).toEqual([
      'Nothing over the REST API.',
      'As an agent (MCP): read issues, read pages.',
      'All of this also in your personal project, and in those of others that you can open.',
    ]);
    expect(accessSummary(['write', 'read'], [])[0]).toMatch(/^Read and change/);
    expect(accessSummary(['admin'], [])[0]).toMatch(/manage this instance/);
  });

  it('says that an administrator’s token opens accounts, with personal projects or without', () => {
    for (const grants of [[], ['spaces.include']])
      expect(accessSummary(['read', 'write', 'admin'], grants).at(-1)).toMatch(/reset the passwords of others.*personal projects included/);
    expect(accessSummary(['write'], ['spaces.include']).join()).not.toMatch(/passwords/);
  });

  it('tells grants that open tools from the one for personal projects', () => {
    expect(toolGrants(['spaces.include'])).toEqual([]);
    expect(toolGrants(['pages.read', 'spaces.include'])).toEqual(['pages.read']);
    expect(toolGrants(undefined)).toEqual([]);
  });

  it('asks for something to be chosen', () => {
    expect(missingAccess([], [])).toMatch(/at least one/i);
    expect(missingAccess(['read'], [])).toBeNull();
    expect(missingAccess([], ['users.find'])).toBeNull();
  });

  it('separates real REST scopes from the MCP-only marker', () => {
    expect(restScopes(['read', 'write'])).toEqual(['read', 'write']);
    expect(restScopes([MCP_ONLY])).toEqual([]);
    expect(restScopes(undefined)).toEqual([]);
  });

  it('shows how to connect an agent without ever putting the secret in a command line twice', () => {
    const s = mcpSnippets('https://oxi.example.com', 'odk_secret');
    expect(s.url).toBe('https://oxi.example.com/mcp');
    expect(s.cli).toContain('https://oxi.example.com/mcp');
    expect(s.cli).toContain('--transport http');
    expect(s.cli).not.toContain('odk_secret');
    expect(s.cli).toContain('$OXIDOCKET_TOKEN');
    expect(JSON.parse(s.json).mcpServers.oxidocket.url).toBe('https://oxi.example.com/mcp');
    expect(JSON.parse(s.json).mcpServers.oxidocket.headers.Authorization).toBe('Bearer odk_secret');
  });
});
