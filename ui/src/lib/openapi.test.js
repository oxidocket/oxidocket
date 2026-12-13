// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { curlFor, exampleFor, fillPath, groupByTag, objectProps, operations, adminOnly, opTitle, plainText, refName, requestExample, resolve, typeLabel } from './openapi.js';

const doc = {
  openapi: '3.1.0',
  tags: [{ name: 'projects', description: 'Project CRUD' }],
  paths: {
    '/api/v1/projects': {
      get: { tags: ['projects'], operationId: 'listProjects', summary: 'List projects.', responses: { 200: {} } },
      post: {
        tags: ['projects'],
        operationId: 'createProject',
        summary: 'Create a project.',
        requestBody: { content: { 'application/json': { schema: { $ref: '#/components/schemas/NewProject' } } } },
        responses: { 201: {} },
      },
    },
    '/api/v1/meta': { get: { tags: ['meta'], operationId: 'getMeta', security: [{}], responses: { 200: {} } } },
    '/api/v1/projects/{key}': {
      parameters: [{ name: 'key', in: 'path', required: true, schema: { type: 'string' } }],
      get: { tags: ['projects'], summary: 'Get a project.', responses: { 200: {} } },
    },
  },
  components: {
    schemas: {
      NewProject: {
        type: 'object',
        required: ['key', 'name'],
        properties: {
          key: { type: 'string', example: 'OXI' },
          name: { type: 'string' },
          visibility: { type: 'string', enum: ['private', 'public'] },
          lead_id: { type: ['string', 'null'], format: 'uuid' },
          tags: { type: 'array', items: { type: 'string' } },
          parent: { $ref: '#/components/schemas/NewProject' },
          when: { type: 'string', format: 'date-time' },
          count: { type: 'integer', minimum: 3 },
          flag: { type: 'boolean', default: true },
          choice: { oneOf: [{ type: 'null' }, { type: 'number' }] },
        },
      },
    },
  },
};

describe('operations', () => {
  const ops = operations(doc);
  it('flattens paths and strips the /api/v1 prefix', () => {
    expect(ops.map((o) => `${o.method} ${o.apiPath}`)).toEqual([
      'GET /projects',
      'POST /projects',
      'GET /meta',
      'GET /projects/{key}',
    ]);
  });
  it('derives a stable id when operationId is missing', () => {
    expect(ops[3].id).toBe('get-projects-key');
  });
  it('merges path-level parameters', () => {
    expect(ops[3].parameters.map((p) => p.name)).toEqual(['key']);
  });
  it('marks operations with empty security as public', () => {
    expect(ops.find((o) => o.id === 'getMeta').isPublic).toBe(true);
    expect(ops.find((o) => o.id === 'listProjects').isPublic).toBe(false);
  });
  it('tolerates an empty document', () => {
    expect(operations({})).toEqual([]);
  });
});

describe('groupByTag', () => {
  it('groups by first tag, alphabetically, with tag descriptions', () => {
    const groups = groupByTag(doc, operations(doc));
    expect(groups.map((g) => g.tag)).toEqual(['meta', 'projects']);
    expect(groups[1].description).toBe('Project CRUD');
    expect(groups[1].ops).toHaveLength(3);
  });
});

describe('resolve / refName', () => {
  it('follows local $refs', () => {
    expect(resolve(doc, { $ref: '#/components/schemas/NewProject' }).type).toBe('object');
    expect(refName('#/components/schemas/NewProject')).toBe('NewProject');
  });
  it('returns the schema untouched when there is no ref', () => {
    const s = { type: 'string' };
    expect(resolve(doc, s)).toBe(s);
  });
});

describe('requestExample (Try it)', () => {
  const schema = {
    type: 'object',
    required: ['name', 'visibility', 'due', 'lead_id', 'start'],
    properties: {
      name: { type: 'string' },
      visibility: { type: 'string', enum: ['internal', 'private'] },
      due: { type: 'string', format: 'date' },
      start: { type: 'string', format: 'date-time' },
      lead_id: { type: 'string', format: 'uuid' },
      description: { type: ['string', 'null'] },
      expected_version: { type: 'integer' },
      settings: { type: 'object', required: ['mode'], properties: { mode: { type: 'string', enum: ['fast'] }, extra: { type: 'string' } } },
    },
  };
  const now = Date.parse('2026-12-01T12:00:00Z');
  const ex = requestExample(doc, schema, now);

  it('sends only required fields', () => {
    expect(Object.keys(ex).sort()).toEqual(['due', 'lead_id', 'name', 'start', 'visibility']);
  });
  it('uses enum values, future dates and no made-up ids', () => {
    expect(ex.visibility).toBe('internal');
    expect(Date.parse(ex.due)).toBeGreaterThan(now);
    expect(Date.parse(ex.start)).toBeGreaterThan(now);
    expect(ex.lead_id).toBe(''); // to fill in: a fake UUID would only 404
  });
  it('drops version preconditions even when listed as fields', () => {
    const versioned = { type: 'object', required: ['version', 'name'], properties: { version: { type: 'integer' }, name: { type: 'string' } } };
    expect(requestExample(doc, versioned, now)).toEqual({ name: 'Sample project' });
  });
  it('recurses into required objects', () => {
    const nested = { type: 'object', required: ['settings'], properties: schema.properties };
    expect(requestExample(doc, nested, now)).toEqual({ settings: { mode: 'fast' } });
  });
});

describe('exampleFor', () => {
  it('builds a plausible example and stops at recursion', () => {
    const ex = exampleFor(doc, { $ref: '#/components/schemas/NewProject' });
    expect(ex.key).toBe('OXI');
    expect(ex.name).toBe('Sample project');
    expect(ex.visibility).toBe('private');
    expect(ex.lead_id).toMatch(/^[0-9a-f-]{36}$/);
    expect(ex.tags).toEqual(['string']);
    expect(ex.parent).toEqual({});
    expect(ex.when).toMatch(/^\d{4}-\d{2}-\d{2}T/);
    expect(ex.count).toBe(3);
    expect(ex.flag).toBe(true);
    expect(ex.choice).toBe(0);
  });
  it('generates realistic values from property names when there is no example', () => {
    const schema = {
      type: 'object',
      properties: {
        key: { type: 'string', pattern: '^[A-Z][A-Z0-9]{1,9}$' },
        color: { type: ['string', 'null'] },
        description: { type: ['string', 'null'] },
        email: { type: 'string' },
      },
    };
    const keys = new Set();
    for (let i = 0; i < 20; i++) {
      const ex = exampleFor(doc, schema);
      expect(ex.key).toMatch(/^[A-Z][A-Z0-9]{1,9}$/);
      expect(ex.color).toMatch(/^#[0-9a-f]{6}$/);
      expect(ex.description).toMatch(/^[A-Z].* .*\.$/);
      expect(ex.email).toMatch(/@example\.com$/);
      keys.add(ex.key);
    }
    expect(keys.size).toBeGreaterThan(1); // random, so repeated tries don't collide
  });
  it('prefers the schema example over generated values', () => {
    expect(exampleFor(doc, { type: 'object', properties: { key: { type: 'string', example: 'OXI' } } })).toEqual({ key: 'OXI' });
  });

  it('handles allOf by merging', () => {
    const ex = exampleFor(doc, { allOf: [{ properties: { a: { type: 'string' } } }, { properties: { b: { type: 'boolean' } } }] });
    expect(ex).toEqual({ a: 'string', b: false });
  });
  it('returns undefined for no schema', () => {
    expect(exampleFor(doc, undefined)).toBeUndefined();
  });
});

describe('typeLabel', () => {
  it('describes common shapes', () => {
    expect(typeLabel(doc, { type: 'string', format: 'uuid' })).toBe('string (uuid)');
    expect(typeLabel(doc, { type: ['string', 'null'] })).toBe('string | null');
    expect(typeLabel(doc, { $ref: '#/components/schemas/NewProject' })).toBe('NewProject');
    expect(typeLabel(doc, { type: 'array', items: { $ref: '#/components/schemas/NewProject' } })).toBe('NewProject[]');
    expect(typeLabel(doc, { oneOf: [{ $ref: '#/components/schemas/NewProject' }, { type: 'null' }] })).toBe('NewProject | null');
    expect(typeLabel(doc, { enum: ['a', 'b'], type: 'string' })).toBe('string');
    expect(typeLabel(doc, {})).toBe('any');
  });
});

describe('objectProps', () => {
  it('lists properties with required flags, merging allOf', () => {
    const props = objectProps(doc, { allOf: [{ $ref: '#/components/schemas/NewProject' }, { type: 'object', required: ['extra'], properties: { extra: { type: 'integer' } } }] });
    expect(props.find((p) => p.name === 'key').required).toBe(true);
    expect(props.find((p) => p.name === 'visibility').required).toBe(false);
    expect(props.at(-1)).toMatchObject({ name: 'extra', required: true });
  });
  it('merges allOf parts by name: one entry per property, the later part wins, required combined', () => {
    // Like ColumnView = allOf[ColumnStats, {...}] with `id` in both parts.
    const props = objectProps(doc, {
      allOf: [
        { type: 'object', required: ['id'], properties: { id: { type: 'string' }, count: { type: 'integer' } } },
        { type: 'object', required: ['name'], properties: { id: { type: 'string', format: 'uuid' }, name: { type: 'string' } } },
      ],
    });
    expect(props.map((p) => p.name)).toEqual(['id', 'count', 'name']);
    expect(props[0]).toEqual({ name: 'id', schema: { type: 'string', format: 'uuid' }, required: true });
    expect(props.find((p) => p.name === 'name').required).toBe(true);
  });
  it('returns null for non-objects', () => {
    expect(objectProps(doc, { type: 'string' })).toBeNull();
  });
});

describe('adminOnly', () => {
  it('reads only the server marker, never the wording', () => {
    const doc = { paths: {
      '/api/v1/imports/{id}': { get: { operationId: 'getImport', summary: 'Get an import.', 'x-oxidocket-admin': true } },
      '/api/v1/users': { post: { operationId: 'createUser', summary: 'Create a local user. Admin only.' } },
      '/api/v1/admin/notes': { get: { operationId: 'x', summary: '(administrators)' } },
    } };
    const byId = Object.fromEntries(operations(doc).map((o) => [o.id, adminOnly(o)]));
    expect(byId).toEqual({ getImport: true, createUser: false, x: false });
  });
});

describe("plainText / opTitle", () => {
  it("strips Markdown to readable text", () => {
    expect(plainText("Export the audit log, honouring\n`GET /admin/audit` filters. **Fast**, _quiet_ and [linked](https://x.test).")).toBe("Export the audit log, honouring GET /admin/audit filters. Fast, quiet and linked.");
    expect(plainText(null)).toBe("");
  });
  it("titles an operation by its first sentence, without the full stop", () => {
    expect(opTitle({ id: "getUser", summary: "Get a user by id or username." })).toBe("Get a user by id or username");
    expect(opTitle({ id: "updateAuthSettings", summary: "Update instance-wide login settings. Disabling local login requires\nmore." })).toBe("Update instance-wide login settings");
    expect(opTitle({ id: "x", summary: "Uses `e.g.` and v1.2 safely. Next." })).toBe("Uses e.g. and v1.2 safely");
  });
  it("falls back to the operation id and caps long titles", () => {
    expect(opTitle({ id: "getMeta", summary: "" })).toBe("getMeta");
    const long = opTitle({ id: "x", summary: "a".repeat(120) });
    expect(long.length).toBeLessThanOrEqual(72);
    expect(long.endsWith("…")).toBe(true);
    const words = opTitle({ id: "x", summary: "Export the audit log for compliance, newest first, honouring the same\nfilters as `GET /admin/audit`. Streams NDJSON." });
    expect(words).toBe("Export the audit log for compliance, newest first, honouring the same…");
  });
});

describe('fillPath', () => {
  it('substitutes and encodes path params and appends non-empty query params', () => {
    expect(fillPath('/projects/{key}/issues', { key: 'A/B' }, { q: 'x y', limit: '' })).toBe('/projects/A%2FB/issues?q=x+y');
  });
  it('leaves missing params as placeholders', () => {
    expect(fillPath('/projects/{key}', {}, {})).toBe('/projects/{key}');
  });
});

describe('curlFor', () => {
  it('renders a copy-pasteable command using a token variable', () => {
    const cmd = curlFor({ method: 'POST', url: 'https://odk.test/api/v1/projects', body: '{"key":"O\'X"}' });
    expect(cmd).toContain("curl -X POST 'https://odk.test/api/v1/projects'");
    expect(cmd).toContain('-H "Authorization: Bearer $OXIDOCKET_TOKEN"');
    expect(cmd).toContain("--data '{\"key\":\"O'\\''X\"}'");
  });
  it('includes header parameters, safely quoted', () => {
    const cmd = curlFor({ method: 'PATCH', url: 'https://x/a', body: '{}', headers: { 'If-Match': '"7"', 'X-Note': "it's" } });
    expect(cmd).toContain(`-H 'If-Match: "7"'`);
    expect(cmd).toContain(`-H 'X-Note: it'\\''s'`);
  });
  it('omits the method flag and body for GET', () => {
    expect(curlFor({ method: 'GET', url: 'https://x/a' })).not.toMatch(/-X|--data/);
  });
});
