// SPDX-License-Identifier: MPL-2.0

// Looks for the place in one photo, apart from the page (checkPlace.js).
import { withoutPlace } from './place.js';

onmessage = async ({ data: { bytes, kind } }) => {
  const answer = await withoutPlace(bytes, kind);
  postMessage(answer, { transfer: answer.bytes ? [answer.bytes.buffer] : [] });
};
