// SPDX-License-Identifier: MPL-2.0

// Board URLs, the board you used last (a per-viewer convenience: "Go to
// board" and the project's Boards button open it), and palette commands
// for a project's boards.

import { onForget } from '../lib/forget.js';

const KEY = 'oxidocket.lastBoard';
const LAST = '*';

onForget(() => {
  try {
    globalThis.localStorage?.removeItem(KEY);
  } catch {
    /* nothing kept */
  }
});

/** `/projects/OXI/boards[/<id>[/tab]]` */
export const boardHref = (projectKey, boardId, tab) => `/projects/${encodeURIComponent(projectKey)}/boards${boardId ? `/${boardId}` : ''}${tab ? `/${tab}` : ''}`;

function read() {
  try {
    return JSON.parse(globalThis.localStorage?.getItem(KEY) ?? '{}') ?? {};
  } catch {
    return {};
  }
}

export const lastBoard = (projectKey) => read()[String(projectKey).toUpperCase()] ?? null;

/** The board used last in any project: `{ project, board }` or null. */
export const lastBoardAnywhere = () => read()[LAST] ?? null;

export function rememberBoard(projectKey, boardId) {
  const project = String(projectKey).toUpperCase();
  try {
    const all = read();
    if (all[project] === boardId && all[LAST]?.board === boardId) return;
    globalThis.localStorage?.setItem(KEY, JSON.stringify({ ...all, [project]: boardId, [LAST]: { project, board: boardId } }));
  } catch {
    /* not remembered */
  }
}

/** "Go to board X" for each of a project's boards but the one showing. */
export const boardCommands = (projectKey, boards, currentId, go) =>
  (boards ?? [])
    .filter((b) => b.id !== currentId)
    .map((b) => ({
      id: `board-go-${b.id}`,
      title: `Go to board ${b.name}`,
      group: 'Navigation',
      icon: b.kind === 'scrum' ? 'flag' : 'board',
      keywords: `${projectKey} board kanban scrum sprint`,
      run: () => go(boardHref(projectKey, b.id)),
    }));
