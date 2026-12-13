// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// Sweep the real API description: every operation's request and response
// schemas list each property once and render. Regenerate the fixture with
//   cargo run -- openapi | ruby -rjson -e 'puts JSON.generate(JSON.parse($stdin.read))' > ui/src/routes/explorer/__fixtures__/openapi.json
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import SchemaView from './SchemaView.svelte';
import { objectProps, operations, resolve } from '../../lib/openapi.js';
import doc from './__fixtures__/openapi.json';

const ops = operations(doc);
const jsonSchema = (content) => content?.['application/json']?.schema ?? content?.['application/problem+json']?.schema;

/** Every schema an operation shows: request body and each response. */
function schemasOf(op) {
  const out = [];
  const body = jsonSchema(op.requestBody?.content);
  if (body) out.push(['request', body]);
  for (const [code, r] of Object.entries(op.responses)) {
    const s = jsonSchema(resolve(doc, r)?.content);
    if (s) out.push([code, s]);
  }
  return out;
}

/** Duplicate property names anywhere under `schema` (object props, array items, variants). */
function duplicates(schema, seen = new Set(), path = '') {
  if (!schema) return [];
  if (schema.$ref) {
    if (seen.has(schema.$ref)) return [];
    return duplicates(resolve(doc, schema), new Set(seen).add(schema.$ref), path);
  }
  const found = [];
  const props = objectProps(doc, schema, seen);
  if (props) {
    const names = props.map((p) => p.name);
    for (const n of new Set(names.filter((n, i) => names.indexOf(n) !== i))) found.push(`${path || '(root)'}.${n}`);
    for (const p of props) found.push(...duplicates(p.schema, seen, `${path}.${p.name}`));
  }
  if (schema.items) found.push(...duplicates(schema.items, seen, `${path}[]`));
  for (const v of schema.oneOf ?? schema.anyOf ?? []) found.push(...duplicates(v, seen, path));
  return found;
}

afterEach(() => document.body.replaceChildren());

describe('every operation in the live API description', () => {
  it('has the operations we expect to sweep', () => {
    expect(ops.length).toBeGreaterThan(140);
  });

  it('lists each property once in every request and response schema', () => {
    const bad = ops.flatMap((op) => schemasOf(op).flatMap(([where, s]) => duplicates(s).map((d) => `${op.id} ${where} ${d}`)));
    expect(bad).toEqual([]);
  });

  it('renders every schema without errors', () => {
    const errors = vi.spyOn(console, 'error').mockImplementation(() => {});
    const failures = [];
    for (const op of ops) {
      for (const [where, schema] of schemasOf(op)) {
        let component;
        try {
          component = mount(SchemaView, { target: document.body, props: { doc, schema } });
          flushSync();
        } catch (e) {
          failures.push(`${op.id} ${where}: ${e.message}`);
        } finally {
          if (component) unmount(component);
          document.body.replaceChildren();
        }
      }
    }
    expect(failures).toEqual([]);
    expect(errors).not.toHaveBeenCalled();
    errors.mockRestore();
  });
});
