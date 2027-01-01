// SPDX-License-Identifier: MPL-2.0

// The workers of the app. The policy takes the name of one and not an address,
// so nothing else can run as a script here.
import painter from '../files/pdfPainter.worker.js?worker&url';
import reader from '../files/pdfReader.worker.js?worker&url';
import place from '../uploads/placeWorker.js?worker&url';
import { createPolicy } from './trustedTypes.js';

const WORKERS = new Map(Object.entries({ painter, reader, place }));
const policy = createPolicy('oxidocket-workers', {
  createScriptURL(name) {
    if (!WORKERS.has(name)) throw new TypeError(`There is no worker ${name}`);
    return WORKERS.get(name);
  },
});

/** @param {'painter'|'reader'|'place'} name */
export const startWorker = (name) => new Worker(policy.createScriptURL(name), { type: 'module' });
