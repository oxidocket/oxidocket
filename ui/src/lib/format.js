// SPDX-License-Identifier: MPL-2.0

// Small presentation helpers shared across screens.

/** First letters of the first and last words. Letters only, so names full of markup or emoji stay clean. */
export function initials(name = '') {
  const words = name.match(/\p{L}+/gu) ?? [];
  if (!words.length) return '?';
  const first = words[0][0];
  const last = words.length > 1 ? words[words.length - 1][0] : '';
  return (first + last).toUpperCase();
}

/** A stable hue (0–359) for a string, for avatars and project swatches. */
export function hueFor(seed = '') {
  let h = 0;
  for (const c of String(seed)) h = (h * 31 + c.codePointAt(0)) >>> 0;
  return h % 360;
}

const rtf = typeof Intl !== 'undefined' ? new Intl.RelativeTimeFormat(undefined, { numeric: 'auto' }) : null;
const UNITS = [
  ['year', 31536000],
  ['month', 2592000],
  ['week', 604800],
  ['day', 86400],
  ['hour', 3600],
  ['minute', 60],
];

/** "3 days ago", "in 2 hours", "just now". */
export function relativeTime(iso, now = Date.now()) {
  if (!iso) return '';
  const secs = (new Date(iso).getTime() - now) / 1000;
  if (Number.isNaN(secs)) return '';
  if (Math.abs(secs) < 45) return 'just now';
  for (const [unit, size] of UNITS) {
    if (Math.abs(secs) >= size || unit === 'minute') return rtf.format(Math.round(secs / size), unit);
  }
  return '';
}

const counts = new Intl.NumberFormat('en-US');
const points = new Intl.NumberFormat('en-US', { maximumFractionDigits: 1 });
/** 20345 → "20,345" */
export const formatCount = (n) => counts.format(Number(n) || 0);
/** Story points: at most one decimal ("12", "12.3"). */
export const formatPoints = (n) => points.format(Number(n) || 0);

export function formatDate(iso) {
  if (!iso) return '';
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? '' : d.toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' });
}

export function formatDateTime(iso) {
  if (!iso) return '';
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? '' : d.toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
}

/**
 * A URL we're willing to load or link to: https, or a same-origin path. Never
 * javascript:, data: or protocol-relative (`//host`). `allowHttp` admits plain
 * http for things like a local SSO provider.
 */
export function isSafeUrl(u, { allowHttp = false } = {}) {
  if (typeof u !== 'string') return false;
  if (/^\/(?![/\\])/.test(u)) return true;
  return (allowHttp ? /^https?:\/\/[^/\\]/i : /^https:\/\/[^/\\]/i).test(u);
}

/** A project colour from the API, only if it is a plain hex colour; else a stable hue. */
export function safeColor(color, seed = '') {
  return /^#[0-9a-f]{6}$/i.test(color ?? '') ? color : `hsl(${hueFor(seed)} 45% 52%)`;
}

/** A rough, human label for a user agent string. */
export function describeAgent(ua = '') {
  const browser = /Edg\//.test(ua) ? 'Edge' : /Firefox\//.test(ua) ? 'Firefox' : /Chrome\//.test(ua) ? 'Chrome' : /Safari\//.test(ua) ? 'Safari' : /curl|HTTPie|python|Go-http/i.test(ua) ? 'API client' : 'Browser';
  const os = /iPhone|iPad/.test(ua) ? 'iOS' : /Android/.test(ua) ? 'Android' : /Mac OS X|Macintosh/.test(ua) ? 'macOS' : /Windows/.test(ua) ? 'Windows' : /Linux/.test(ua) ? 'Linux' : '';
  return { browser, os, mobile: /iPhone|Android|Mobile/.test(ua) };
}
