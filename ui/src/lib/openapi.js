// Helpers for the API explorer: flatten an OpenAPI 3.1 document into
// operations, resolve refs and synthesise example request bodies.

import { BASE } from './api.js';

const METHODS = ['get', 'post', 'put', 'patch', 'delete'];

export const refName = (ref) => ref?.split('/').pop();

/** Follow a local `$ref` (one level at a time). */
export function resolve(doc, schema) {
  if (!schema?.$ref) return schema;
  const path = schema.$ref.replace(/^#\//, '').split('/');
  return path.reduce((node, key) => node?.[key], doc) ?? {};
}

/** All operations in document order. */
export function operations(doc) {
  const out = [];
  for (const [path, item] of Object.entries(doc?.paths ?? {})) {
    for (const method of METHODS) {
      const op = item[method];
      if (!op) continue;
      const apiPath = path.startsWith(BASE) ? path.slice(BASE.length) || '/' : path;
      const id = op.operationId ?? `${method}${apiPath.replace(/[{}]/g, '').replace(/\W+/g, '-')}`.replace(/-$/, '');
      out.push({
        id,
        method: method.toUpperCase(),
        path,
        apiPath,
        tag: op.tags?.[0] ?? 'other',
        summary: op.summary ?? '',
        description: op.description ?? '',
        parameters: [...(item.parameters ?? []), ...(op.parameters ?? [])].map((p) => resolve(doc, p)),
        requestBody: resolve(doc, op.requestBody),
        responses: op.responses ?? {},
        isPublic: Array.isArray(op.security) && op.security.every((s) => Object.keys(s).length === 0),
        deprecated: !!op.deprecated,
      });
    }
  }
  return out;
}

export function groupByTag(doc, ops) {
  const descriptions = Object.fromEntries((doc?.tags ?? []).map((t) => [t.name, t.description]));
  const groups = new Map();
  for (const op of ops) {
    if (!groups.has(op.tag)) groups.set(op.tag, { tag: op.tag, description: descriptions[op.tag] ?? '', ops: [] });
    groups.get(op.tag).ops.push(op);
  }
  return [...groups.values()].sort((a, b) => a.tag.localeCompare(b.tag));
}

const firstType = (t) => (Array.isArray(t) ? (t.find((x) => x !== 'null') ?? 'null') : t);

const STRING_FORMATS = {
  uuid: () => '01936f7e-4c2a-7d10-9b3e-5a4f2c1d0e8b',
  'date-time': () => new Date('2026-01-15T09:30:00Z').toISOString(),
  date: () => '2026-01-15',
  email: () => 'ada@example.com',
  uri: () => 'https://example.com',
};

const pick = (list) => list[Math.floor(Math.random() * list.length)];
const LETTERS = "ABCDEFGHJKLMNPQRSTUVWXYZ";

// Realistic strings by property name, so a generated body is valid as sent
// (a fresh project key, a real hex colour) rather than "string".
const BY_NAME = {
  key: () => `EX${pick([...LETTERS])}${pick([...LETTERS])}${pick([...LETTERS])}`,
  color: () => pick(["#3fb889", "#4f8fd8", "#9a6fe0", "#d9594f", "#d9894a", "#d4b13f"]),
  name: () => "Sample project",
  title: () => "Investigate the flaky sign-in test",
  summary: () => "Investigate the flaky sign-in test",
  description: () => "Created from the API explorer to try things out.",
  display_name: () => "Ada Lovelace",
  username: () => "ada",
  email: () => "ada@example.com",
  password: () => "correct horse battery staple",
  current_password: () => "correct horse battery staple",
  new_password: () => "a longer passphrase for 2027",
  avatar_url: () => "https://example.com/avatar.png",
};

/**
 * A plausible example value for a schema. Uses the schema example when there
 * is one, then the property name, then the format. Recursion yields `{}`.
 */
export function exampleFor(doc, schema, seen = new Set(), name = undefined) {
  if (!schema) return undefined;
  if (schema.$ref) {
    if (seen.has(schema.$ref)) return {};
    return exampleFor(doc, resolve(doc, schema), new Set(seen).add(schema.$ref), name);
  }
  if (schema.example !== undefined) return schema.example;
  if (schema.default !== undefined) return schema.default;
  if (schema.enum) return schema.enum[0];
  if (schema.const !== undefined) return schema.const;
  const variants = schema.oneOf ?? schema.anyOf;
  if (variants) {
    const choice = variants.find((v) => firstType(resolve(doc, v)?.type) !== 'null') ?? variants[0];
    return exampleFor(doc, choice, seen, name);
  }
  if (schema.allOf) return Object.assign({}, ...schema.allOf.map((s) => exampleFor(doc, s, seen)));

  const type = firstType(schema.type) ?? (schema.properties ? 'object' : undefined);
  switch (type) {
    case 'object':
      return Object.fromEntries(Object.entries(schema.properties ?? {}).map(([k, v]) => [k, exampleFor(doc, v, seen, k)]));
    case 'array':
      return schema.items ? [exampleFor(doc, schema.items, seen)] : [];
    case 'string':
      return BY_NAME[name]?.() ?? STRING_FORMATS[schema.format]?.() ?? 'string';
    case 'integer':
    case 'number':
      return schema.minimum ?? 0;
    case 'boolean':
      return false;
    case 'null':
      return null;
    default:
      return undefined;
  }
}

/**
 * Is this operation for instance administrators only? Everything under
 * /admin, plus operations whose docs say so ("Admin only.", "(administrators").
 * Used to keep the palette from offering endpoints a user can't call; the
 * server still authorises every request.
 */
export function adminOnly(op) {
  if (/^\/admin(\/|$)/.test(op?.apiPath ?? '')) return true;
  const text = `${op?.summary ?? ''} ${op?.description ?? ''}`;
  return /\badmin only\b|\([^)]*\badministrators\b/i.test(text);
}

/** Markdown (as found in OpenAPI summaries) to plain readable text. */
export function plainText(md) {
  if (!md) return '';
  return String(md)
    .replace(/`([^`]*)`/g, '$1')
    .replace(/\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/(\*\*|__)(.+?)\1/g, '$2')
    .replace(/(\*|_)(\S(?:.*?\S)?)\1/g, '$2')
    .replace(/\s+/g, ' ')
    .trim();
}

const TITLE_MAX = 72;

/** A human title for an operation: the summary's first sentence, plain, no full stop. */
export function opTitle(op) {
  const text = plainText(op?.summary);
  if (!text) return op?.id ?? '';
  const first = text.split(/(?<=\.)\s+(?=[A-Z])/)[0].replace(/\.$/, '');
  if (first.length <= TITLE_MAX) return first;
  // Cut at a word boundary when there is one in the second half of the limit.
  const cut = first.slice(0, TITLE_MAX - 1);
  const space = cut.lastIndexOf(' ');
  return `${(space > TITLE_MAX / 2 ? cut.slice(0, space) : cut).replace(/[\s,;:]+$/, '')}…`;
}

/** A short human label for a schema's type: `string (uuid)`, `Project[]`, `UserRef | null`. */
export function typeLabel(doc, schema) {
  if (!schema) return 'any';
  if (schema.$ref) return refName(schema.$ref);
  const variants = schema.oneOf ?? schema.anyOf;
  if (variants) return variants.map((v) => typeLabel(doc, v)).join(' | ');
  if (schema.allOf) return schema.allOf.map((v) => typeLabel(doc, v)).join(' & ');
  const types = Array.isArray(schema.type) ? schema.type : schema.type ? [schema.type] : [];
  if (!types.length) return schema.properties ? 'object' : 'any';
  return types
    .map((t) => {
      if (t === 'array') return `${typeLabel(doc, schema.items)}[]`;
      if (t === 'string' && schema.format) return `string (${schema.format})`;
      return t;
    })
    .join(' | ');
}

/**
 * The properties of an object schema (following refs and merging allOf), or
 * null when the schema isn't an object.
 * @returns {Array<{ name: string, schema: any, required: boolean }>|null}
 */
export function objectProps(doc, schema, seen = new Set()) {
  if (!schema) return null;
  if (schema.$ref) {
    if (seen.has(schema.$ref)) return null;
    return objectProps(doc, resolve(doc, schema), new Set(seen).add(schema.$ref));
  }
  if (schema.allOf) {
    const parts = schema.allOf.map((s) => objectProps(doc, s, seen) ?? []);
    return parts.flat();
  }
  if (!schema.properties) return null;
  const required = new Set(schema.required ?? []);
  return Object.entries(schema.properties).map(([name, s]) => ({ name, schema: s, required: required.has(name) }));
}

/** Substitute `{param}`s (encoded) and append non-empty query params. */
export function fillPath(path, pathParams = {}, query = {}) {
  const filled = path.replace(/\{(\w+)\}/g, (m, k) => (pathParams[k] ? encodeURIComponent(pathParams[k]) : m));
  const qs = new URLSearchParams(Object.entries(query).filter(([, v]) => v !== '' && v != null)).toString();
  return qs ? `${filled}?${qs}` : filled;
}

const shellQuote = (s) => `'${String(s).replace(/'/g, `'\\''`)}'`;

export function curlFor({ method, url, body }) {
  const lines = [`curl${method === 'GET' ? '' : ` -X ${method}`} ${shellQuote(url)}`, '-H "Authorization: Bearer $OXIDOCKET_TOKEN"'];
  if (body && method !== 'GET') lines.push("-H 'Content-Type: application/json'", `--data ${shellQuote(body)}`);
  return lines.join(' \\\n  ');
}
