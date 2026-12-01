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
        // Set by the server on operations only instance administrators may call.
        adminOnly: op['x-oxidocket-admin'] === true,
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

const WEEK = 7 * 864e5;
// Dates are a week ahead, so due dates and sprint ends pass "not in the past" checks.
const STRING_FORMATS = {
  uuid: (opts) => (opts.requiredOnly ? '' : '01936f7e-4c2a-7d10-9b3e-5a4f2c1d0e8b'),
  'date-time': (opts) => new Date((opts.now ?? Date.now()) + WEEK).toISOString(),
  date: (opts) => new Date((opts.now ?? Date.now()) + WEEK).toISOString().slice(0, 10),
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
 * `opts.requiredOnly` (see requestExample) keeps only required properties.
 */
export function exampleFor(doc, schema, seen = new Set(), name = undefined, opts = {}) {
  if (!schema) return undefined;
  if (schema.$ref) {
    if (seen.has(schema.$ref)) return {};
    return exampleFor(doc, resolve(doc, schema), new Set(seen).add(schema.$ref), name, opts);
  }
  if (schema.example !== undefined) return schema.example;
  if (schema.default !== undefined) return schema.default;
  if (schema.enum) return schema.enum[0];
  if (schema.const !== undefined) return schema.const;
  const variants = schema.oneOf ?? schema.anyOf;
  if (variants) {
    const choice = variants.find((v) => firstType(resolve(doc, v)?.type) !== 'null') ?? variants[0];
    return exampleFor(doc, choice, seen, name, opts);
  }
  if (schema.allOf) return Object.assign({}, ...schema.allOf.map((s) => exampleFor(doc, s, seen, undefined, opts)));

  const type = firstType(schema.type) ?? (schema.properties ? 'object' : undefined);
  switch (type) {
    case 'object':
    {
      const required = new Set(schema.required ?? []);
      const keep = ([k]) => !opts.requiredOnly || (required.has(k) && !VERSION_FIELD.test(k));
      return Object.fromEntries(Object.entries(schema.properties ?? {}).filter(keep).map(([k, v]) => [k, exampleFor(doc, v, seen, k, opts)]));
    }
    case 'array':
      return schema.items ? [exampleFor(doc, schema.items, seen, undefined, opts)] : [];
    case 'string':
      return BY_NAME[name]?.() ?? STRING_FORMATS[schema.format]?.(opts) ?? 'string';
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

// Optimistic-concurrency preconditions: sent deliberately, never as a guess.
const VERSION_FIELD = /(^|_)version$/;

/**
 * The body Try it starts from: only required fields, so it is valid as sent;
 * enum values, dates in the future, and an empty string (to fill in) rather
 * than a made-up id that would only 404. Version preconditions are left out.
 */
export const requestExample = (doc, schema, now = Date.now()) => exampleFor(doc, schema, new Set(), undefined, { requiredOnly: true, now });

/**
 * Is this operation for instance administrators only? The server marks them
 * (`x-oxidocket-admin`, kept honest by tests/admin_marker.rs), so clients
 * like the palette don't offer what would be refused.
 */
export const adminOnly = (op) => op?.adminOnly === true;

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
    // Parts can repeat a property (ColumnView = allOf[ColumnStats, {...}], both
    // with `id`): one entry per name, the later part's schema, required if any
    // part requires it. Order of first appearance is kept.
    const byName = new Map();
    for (const p of schema.allOf.flatMap((s) => objectProps(doc, s, seen) ?? [])) {
      const prev = byName.get(p.name);
      byName.set(p.name, { ...p, required: p.required || !!prev?.required });
    }
    return [...byName.values()];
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

export function curlFor({ method, url, body, headers = {} }) {
  const lines = [`curl${method === 'GET' ? '' : ` -X ${method}`} ${shellQuote(url)}`, '-H "Authorization: Bearer $OXIDOCKET_TOKEN"'];
  for (const [name, value] of Object.entries(headers)) lines.push(`-H ${shellQuote(`${name}: ${value}`)}`);
  if (body && method !== 'GET') lines.push("-H 'Content-Type: application/json'", `--data ${shellQuote(body)}`);
  return lines.join(' \\\n  ');
}
