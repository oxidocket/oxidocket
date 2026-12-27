// SPDX-License-Identifier: MPL-2.0

// Part of both workers: an answer to a question between two pieces of work.
// A worker that does not answer is busy with something that has no end.
// PDF.js ignores messages that are not its own, here and in the page.
self.addEventListener('message', ({ data }) => {
  if (data === 'ping') self.postMessage('pong');
});
