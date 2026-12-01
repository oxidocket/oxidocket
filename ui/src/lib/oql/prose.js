// Server messages about OQL are sentence fragments with `code` in
// backticks ("expected `,` or `)` in the list"). Shown as text plus code.

/** "text `code` text" as `[{ code, t }]`, starting with a capital. */
export function prose(text, { capital = false } = {}) {
  const s = String(text ?? '');
  const parts = (capital ? s.charAt(0).toUpperCase() + s.slice(1) : s).split('`');
  // An unmatched backtick stays literal.
  if (parts.length % 2 === 0) return [{ code: false, t: s }];
  return parts.map((t, i) => ({ code: i % 2 === 1, t })).filter((p) => p.t);
}
