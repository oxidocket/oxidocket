// The OpenAPI document, fetched once and shared by the explorer and the palette.
import { api } from './api.js';

let cached = null;
export function loadOpenApi({ force = false } = {}) {
  if (!cached || force) {
    cached = api.get('/openapi.json').catch((e) => {
      cached = null;
      throw e;
    });
  }
  return cached;
}
