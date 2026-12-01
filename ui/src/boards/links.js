// Board URLs, and the board you used last in each project (a per-viewer
// convenience: "Go to board" and the project's Boards link open it).

const KEY = 'oxidocket.lastBoard';

/** `/projects/OXI/boards/<id>[/tab]` */
export const boardHref = (projectKey, boardId, tab) => `/projects/${encodeURIComponent(projectKey)}/boards${boardId ? `/${boardId}` : ''}${tab ? `/${tab}` : ''}`;

function read() {
  try {
    return JSON.parse(globalThis.localStorage?.getItem(KEY) ?? '{}') ?? {};
  } catch {
    return {};
  }
}

export const lastBoard = (projectKey) => read()[String(projectKey).toUpperCase()] ?? null;

export function rememberBoard(projectKey, boardId) {
  try {
    const all = read();
    if (all[String(projectKey).toUpperCase()] === boardId) return;
    globalThis.localStorage?.setItem(KEY, JSON.stringify({ ...all, [String(projectKey).toUpperCase()]: boardId }));
  } catch {
    /* not remembered */
  }
}
