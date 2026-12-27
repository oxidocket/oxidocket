// SPDX-License-Identifier: MPL-2.0

// Files on their way into a text.
//
// A file gets an id of its own at once, and the text names it by that, in an
// ordinary image or `::file` line. So it can be moved, cut, undone and written
// around like any other. That text stays inside the editor: `cleanText` makes
// the one that is saved, with the ids the server gave, and without the files
// that are not there yet. Undo can bring back an id at any time, so it means
// the same file as long as the tab is open.
import { api } from '../lib/api.js';
import { onForget } from '../lib/forget.js';
import { disposition, newFileId, replaceIds, sizeText, withoutFiles } from '../lib/attachments.js';
import { visibleName } from '../lib/fileNames.js';
import { errorText } from '../state/issues.svelte.js';
import { canShrink, isLarge, kindOfFile, smallerCopy, withoutItsPlace } from './photos.js';

/** The server takes four at a time from one person. One stays free for another tab. */
const AT_ONCE = 3;
const TRIES = 6;

/** @typedef {'waiting'|'running'|'done'|'asking'|'failed'|'canceled'} State 'asking': nothing is sent before the person has decided about the place in a photo */

/** @type {Upload[]} */
let all = $state.raw([]);
/** The uploads of the person who is signed on: how many run, and who waits. Someone else gets a new one. */
let turns = { running: 0, queue: [] };
const listeners = new Set();

/** Be told of every change, outside of Svelte. @returns {() => void} the way to stop */
export function watchUploads(listener) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export class Upload {
  /** @type {State} */
  state = $state('waiting');
  /** From 0 to 1. */
  progress = $state(0);
  /** Why it failed: `{ text, code }`. */
  problem = $state.raw(null);
  /** What the server made of it. */
  attachment = $state.raw(null);
  /** The place where a photo was taken (photos.js); 'kept': the person wants it to stay. Null until someone looked. @type {import('./photos.js').Place | 'kept' | null} */
  place = $state(null);
  /** Someone looks for the place in it, or for that in photos before it. */
  isChecking = $state(false);
  /** Its Content Credentials went with the place. */
  unsigned = $state(false);
  /** A copy for the screen is worth offering. */
  isLarge = $state(false);
  /** A copy for the screen can be made. */
  canShrink = $state(false);
  /** What is sent. */
  file = $state.raw(null);
  /** With the place, and without it. */
  #original = null;
  #clean = null;
  #abort = null;
  #preview = '';

  /** @param {{ id: string, project: string, file: File, kind: string|null, like?: Upload }} what `kind`: of image, if a text can show it; `like`: the same file, with what was decided about it */
  constructor({ id, project, file, kind, like }) {
    Object.assign(this, { id, project, file, kind });
    this.#original = file;
    if (!like) return;
    Object.assign(this, { place: like.place, unsigned: like.unsigned, isLarge: like.isLarge, canShrink: like.canShrink });
    this.#original = like.#original;
    this.#clean = like.#clean;
  }
  get name() {
    return visibleName(this.file.name) || (this.kind ? `Picture.${this.kind}` : 'File');
  }
  get isImage() {
    return !!this.kind;
  }
  get isUnderWay() {
    return this.state === 'waiting' || this.state === 'running';
  }
  /** An address in this tab for the picture. */
  get preview() {
    if (!this.kind) return '';
    return (this.#preview ||= URL.createObjectURL(this.file));
  }

  #set(state, more = {}) {
    Object.assign(this, { state, ...more });
    listeners.forEach((tell) => tell(this));
  }

  /** Upload it, from the start. */
  async start() {
    this.#abort?.abort();
    const abort = (this.#abort = new AbortController());
    const { signal } = abort;
    this.#set('waiting', { progress: 0, problem: null, attachment: null });
    try {
      await this.#check();
      if (this.place === null) await this.#look(signal);
      // Nobody may read it before the person has decided.
      if (this.place === 'unsure') return this.#set('asking');
      const attachment = await inTurn(signal, () => this.#send(signal));
      if (signal.aborted) return;
      if (this.kind && !attachment.inline) throw Object.assign(new Error('The server does not know this picture as an image it can show.'), { code: 'not_an_image' });
      this.#set('done', { progress: 1, attachment });
    } catch (e) {
      if (signal.aborted || e?.name === 'AbortError') return;
      this.#set('failed', { problem: { code: e?.code ?? e?.problem?.type ?? '', text: whyNot(e, this) } });
    }
  }

  /** What needs no upload to know. */
  async #check() {
    if (!this.file.size) throw Object.assign(new Error('The file is empty.'), { code: 'empty' });
    const max = (await usageOf(this.project).catch(() => null))?.max_file_bytes;
    if (max && this.file.size > max) {
      this.canShrink = await canShrink(this.file, this.kind);
      throw Object.assign(new Error(tooLarge(this, max)), { code: 'payload_too_large' });
    }
  }

  /** A photo loses the place where it was taken before anything is sent. */
  async #look(signal) {
    signal.throwIfAborted();
    this.#set('waiting', { isChecking: true });
    const { file, place, unsigned = false } = await withoutItsPlace(this.file, signal).finally(() => {
      // Canceled and started again: then the next check says it.
      if (!signal.aborted) this.#set('waiting', { isChecking: false });
    });
    const shrinks = await canShrink(file, this.kind);
    signal.throwIfAborted();
    if (place === 'removed') this.#clean = file;
    Object.assign(this, { file, place, unsigned, canShrink: shrinks, isLarge: shrinks && isLarge(file) });
  }

  async #send(signal) {
    this.#set('running');
    for (let tries = 1; ; tries++) {
      try {
        return await api.upload(`/projects/${encodeURIComponent(this.project)}/attachments`, this.file, {
          signal,
          headers: { 'Content-Disposition': disposition(this.name) },
          onProgress: (progress) => this.#set('running', { progress }),
        });
      } catch (e) {
        // Another tab uploads, too.
        if (e?.status !== 429 || tries === TRIES) throw e;
        await pause((e.retryAfter ?? 2) * 1000, signal);
      }
    }
  }

  stop() {
    this.#abort?.abort();
    this.#abort = null;
    if (this.isUnderWay) this.#set('canceled', { progress: 0, isChecking: false });
  }

  /** From now on the file as it was must not be saved: another is on its way. */
  #startOver() {
    const before = this.attachment;
    this.#abort?.abort();
    this.#abort = new AbortController();
    this.#set('waiting', { progress: 0, problem: null, attachment: null });
    if (before) discard(before);
    return this.#abort.signal;
  }

  /** Upload a photo with its place after all, or again without. */
  async keepPlace(keep = true) {
    this.#startOver();
    this.#set('waiting', { file: keep || !this.#clean ? this.#original : this.#clean, place: keep ? 'kept' : 'removed' });
    await this.start();
  }
  get canRemovePlace() {
    return !!this.#clean;
  }

  /** Go on with a copy for the screen. It holds nothing but the picture. */
  async useSmaller() {
    const signal = this.#startOver();
    let copy;
    try {
      copy = await smallerCopy(this.file, this.kind);
    } catch (e) {
      if (!signal.aborted) this.#set('failed', { isLarge: false, canShrink: false, problem: { code: 'no_copy', text: `The copy could not be made, so nothing was uploaded. “Try again” goes on with the photo as it is. (${errorText(e)})` } });
      return;
    }
    // Canceled meanwhile, or the person has signed out.
    if (signal.aborted) return;
    this.#original = copy;
    this.#clean = null;
    this.#set('waiting', { file: copy, place: 'none', isLarge: false, canShrink: false });
    await this.start();
  }
  keepLarge() {
    this.#set(this.state, { isLarge: false });
  }

  forget() {
    this.stop();
    URL.revokeObjectURL(this.#preview);
  }
}

/** Delete a file of ours that no text uses. If one does by now, it stays. */
const discard = ({ id }) => api.delete(`/attachments/${id}?unused_only=true`).catch(() => {});

// ---- in turn ----------------------------------------------------------------

async function inTurn(signal, run) {
  const mine = turns;
  const { queue } = mine;
  if (mine.running >= AT_ONCE) {
    await new Promise((go, stop) => {
      queue.push(go);
      signal.addEventListener('abort', () => {
        const at = queue.indexOf(go);
        if (at >= 0) queue.splice(at, 1);
        stop(new DOMException('canceled', 'AbortError'));
      });
    });
  } else mine.running++;
  try {
    return await run();
  } finally {
    // The place goes to the next one, or becomes free.
    const next = queue.shift();
    if (next) next();
    else mine.running--;
  }
}
const pause = (ms, signal) =>
  new Promise((done, stop) => {
    const timer = setTimeout(done, ms);
    signal.addEventListener('abort', () => (clearTimeout(timer), stop(new DOMException('canceled', 'AbortError'))), { once: true });
  });

// ---- limits and refusals ------------------------------------------------------

const FRESH = 30_000;
const usages = new Map();
/** The space of a project and its limits, not older than a moment. @returns {Promise<{ files: number, bytes: number, max_bytes: number, max_file_bytes: number }>} */
function usageOf(project) {
  const known = usages.get(project);
  if (known && Date.now() - known.at < FRESH) return known.answer;
  const answer = api.get(`/projects/${encodeURIComponent(project)}/attachments/usage`);
  usages.set(project, { at: Date.now(), answer });
  answer.catch(() => usages.delete(project));
  return answer;
}

const tooLarge = ({ file }, max) => `It is ${sizeText(file.size)}. A file can be up to ${sizeText(max)} here.`;

/** Why the server would not take a file, and what to do about it. */
function whyNot(e, upload) {
  const { status, problem } = e ?? {};
  if (e?.name === 'NotFoundError' || e?.name === 'NotReadableError') return 'It could not be read. It may be a folder, or it was moved or changed since.';
  if (problem?.type === 'payload_too_large' || status === 413) {
    const max = /(\d+) MiB/.exec(problem?.detail ?? '')?.[1];
    return max ? tooLarge(upload, max * 2 ** 20) : `It is ${sizeText(upload.file.size)}, which is larger than allowed here.`;
  }
  if (problem?.type === 'attachment_quota_exceeded') return 'There is no space left for files here. A project admin can free some, or an administrator can raise the limit.';
  if (problem?.type === 'unused_quota_exceeded') return 'You have too many files here that no text uses. Save your text first, or delete some of them.';
  if (status === 429) return 'Too many uploads at once. Try again in a moment.';
  if (status === 403 || status === 404) return 'You can no longer add files here.';
  return errorText(e);
}

// ---- the files of a text --------------------------------------------------------

/** The upload that a text in `project` means by `id`. */
export const uploadOf = (id, project) => all.find((u) => u.id === id && u.project === project) ?? null;
/** @param {string[]} ids @returns {Upload[]} */
export const uploadsIn = (ids, project) => ids.map((id) => uploadOf(id, project)).filter(Boolean);

function add(what) {
  const upload = new Upload(what);
  all = [...all, upload];
  upload.start();
  return upload;
}

/** Take files for a text in `project`. They start at once. @param {Iterable<File>} files @returns {Promise<Upload[]>} */
export async function take(files, project) {
  const mine = turns;
  const kinds = await Promise.all([...files].map(async (file) => ({ file, kind: await kindOfFile(file).catch(() => null) })));
  // Whoever chose them has signed out.
  if (mine !== turns) return [];
  return kinds.map(({ file, kind }) => takeKnown(file, kind, project));
}
/** The same for one file whose kind is known. */
export const takeKnown = (file, kind, project) => add({ id: newFileId(), project, file, kind });

/**
 * Files of this tab that a text in another project names now: the text was
 * pasted there, or its project was changed. They are uploaded again.
 */
export function follow(ids, project) {
  for (const id of ids) {
    if (uploadOf(id, project) || all.some((u) => u.attachment?.id === id && u.project === project)) continue;
    const known = all.find((u) => u.id === id || u.attachment?.id === id);
    if (!known || !project) continue;
    if (known.isUnderWay) known.stop();
    add({ id, project, file: known.file, kind: known.kind, like: known });
  }
}

/** Upload `file` in place of the one that a text calls `id`. */
export async function replaceFile(id, project, file) {
  const mine = turns;
  const kind = await kindOfFile(file);
  return mine === turns ? add({ id, project, file, kind }) : null;
}

/** Text with the ids that the server gave, for use outside of its editor (the clipboard). */
export const withRealIds = (text, project) => all.filter((u) => u.project === project && u.state === 'done').reduce((t, u) => t.replaceAll(u.id, u.attachment.id), text);

/**
 * The files that the saved text of a page names are in `project`: it moved
 * there, and they went along. So what a text there means by them need not be
 * uploaded again. @param {Map<string, string>} ids what each is called there, by its id until then
 */
export function wentAlong(ids, project) {
  const now = new Map(all.filter((u) => u.project !== project && ids.has(u.attachment?.id)).map((u) => [u.id, u]));
  for (const [id, was] of now) {
    const attachment = { ...was.attachment, id: ids.get(was.attachment.id) };
    const other = uploadOf(id, project);
    if (other?.attachment?.id === attachment.id) continue;
    other?.stop();
    const upload = new Upload({ id, project, file: was.file, kind: was.kind, like: was });
    Object.assign(upload, { state: 'done', progress: 1, attachment });
    all = [...all.filter((u) => u !== other), upload];
  }
}

/** The text to save, from the one in an editor. */
export function cleanText(text, project) {
  const mine = all.filter((u) => u.project === project && text.toLowerCase().includes(u.id));
  if (!mine.length) return text;
  const without = withoutFiles(text, mine.filter((u) => u.state !== 'done').map((u) => u.id));
  return replaceIds(without, new Map(mine.filter((u) => u.state === 'done').map((u) => [u.id, u.attachment.id])));
}

/** Someone else may sign on in this tab: what runs is stopped, and nothing of this person's files stays. */
export const forgetUploads = onForget(() => {
  turns = { running: 0, queue: [] };
  all.forEach((u) => u.forget());
  all = [];
  usages.clear();
});
