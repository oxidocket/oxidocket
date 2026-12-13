// SPDX-License-Identifier: MPL-2.0

// The `?` overlay's sections: keys of the page you are on (the board, the
// backlog, an open issue: commands a screen registers) first, then the
// global ones. Commands without keys are palette-only and not listed, nor
// are keys marked `help: false` (bound, but not yours to use here: e.g. a
// viewer's `c` still explains why it can't create).

/**
 * @param {any[]} context commands registered by the current screen
 * @param {any[]} base global commands
 * @param {any[]} extras general keys documented but not commands
 * @returns {{ name: string, current: boolean, commands: any[] }[]}
 */
export function helpGroups(context, base, extras = []) {
  const ids = new Set(context.map((c) => c.id));
  const groups = new Map();
  const add = (c, current) => {
    if (!c.keys || c.help === false) return;
    if (!groups.has(c.group)) groups.set(c.group, { name: c.group, current, commands: [] });
    groups.get(c.group).commands.push(c);
  };
  context.forEach((c) => add(c, true));
  base.filter((c) => !ids.has(c.id)).forEach((c) => add(c, false));
  extras.forEach((c) => add(c, false));
  return [...groups.values()];
}
