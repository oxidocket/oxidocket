// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { MCP_GRANTS, MCP_ONLY, createPayload, restScopes, mcpSnippets, missingAccess } from './mcpGrants.js';

describe('MCP grants', () => {
  it('lists the closed enum the API accepts, in the API order', () => {
    expect(MCP_GRANTS.map((g) => g.id)).toEqual([
      'issues.search',
      'issues.read',
      'issues.create',
      'issues.update',
      'issues.delete',
      'users.find',
    ]);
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
