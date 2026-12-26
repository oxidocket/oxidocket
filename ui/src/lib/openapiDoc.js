// SPDX-License-Identifier: MPL-2.0

// The OpenAPI document, fetched once and shared by the explorer and the palette.
import { api } from './api.js';

let cached = null;
let paths = new Set();

export function loadOpenApi({ force = false } = {}) {
  if (!cached || force) {
    cached = api
      .get('/openapi.json', { anyone: true })
      .then((doc) => {
        paths = new Set(Object.keys(doc?.paths ?? {}));
        return doc;
      })
      .catch((e) => {
        cached = null;
        throw e;
      });
  }
  return cached;
}

/** Paths the server documents (empty until the document has loaded), for feature detection. */
export const knownApiPaths = () => paths;
