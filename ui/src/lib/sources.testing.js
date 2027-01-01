// SPDX-License-Identifier: MPL-2.0

// What the app is made of, for tests that read the source itself.
import { readdirSync, readFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { withoutComments } from '../../sinks.js';

const SRC = join(import.meta.dirname, '..');

/** The files that become part of the app, from `src`. */
export const files = readdirSync(SRC, { recursive: true })
  .map((f) => relative(SRC, join(SRC, f)))
  .filter((f) => /\.(js|svelte)$/.test(f) && !/\.test\.js$|^mock\/|__fixtures__|testing\.js$/.test(f));

export const read = (file) => readFileSync(join(SRC, file), 'utf8');
/** Without comments that have a line of their own. */
export const readCode = (file) => withoutComments(read(file));
