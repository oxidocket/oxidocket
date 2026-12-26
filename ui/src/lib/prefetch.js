// SPDX-License-Identifier: MPL-2.0

// Start requests before the component that needs them exists (e.g. an
// issue's activity while the issue itself is still loading), so a cold page
// costs one round trip less. Each prefetch is taken at most once.

/** The URLs of an issue's sections, shared by the prefetch and the sections themselves. */
export function issuePaths(key) {
  const k = encodeURIComponent(key);
  const project = encodeURIComponent(String(key).split('-')[0]);
  return {
    activity: `/issues/${k}/activity?limit=200`,
    links: `/issues/${k}/links`,
    watchers: `/issues/${k}/watchers`,
    children: `/projects/${project}/issues?parent=${k}&limit=200`,
  };
}

/**
 * @param {{ get: (path: string) => Promise<any>, now?: () => number, ttl?: number }} deps
 */
export function createPrefetcher({ get, now = () => Date.now(), ttl = 5000 }) {
  const started = new Map();
  return {
    prefetch(path) {
      const promise = get(path);
      promise.catch(() => {}); // reported to whoever takes it
      started.set(path, { at: now(), promise });
    },
    clear: () => started.clear(),
    /** The prefetched response promise, or null (then fetch it yourself). */
    take(path) {
      const hit = started.get(path);
      started.delete(path);
      return hit && now() - hit.at < ttl ? hit.promise : null;
    },
  };
}
