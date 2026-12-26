// SPDX-License-Identifier: MPL-2.0

// A text can name a file that its readers will never see: an address copied
// from another project, or a file that is gone. The server refuses it to
// everyone else, while the person who uploaded it still sees it. So the editor
// asks about each file that comes into a text, and says what is wrong.
import { SvelteMap } from 'svelte/reactivity';
import { api } from '../lib/api.js';
import { contentUrl } from '../lib/attachments.js';
import { replaceFile, uploadOf } from './uploads.svelte.js';

const UUID = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;
const HERE = 'here';
/** By project and file: `here`, or a stranger `{ id, name, elsewhere }`. */
const known = new SvelteMap();
const homes = new Map();
const keyOf = (id, project) => `${project} ${id}`;

/** The id of a project, from its key. */
function homeOf(project) {
  if (UUID.test(project)) return project;
  if (!homes.has(project)) {
    const answer = api.get(`/projects/${encodeURIComponent(project)}`).then((p) => p.id);
    homes.set(project, answer);
    answer.catch(() => homes.delete(project));
  }
  return homes.get(project);
}

/** Ask about the files that nothing is known of yet. */
export function askAbout(ids, project) {
  if (!project) return;
  for (const id of ids) {
    const key = keyOf(id, project);
    if (known.has(key) || uploadOf(id, project)) continue;
    known.set(key, HERE);
    Promise.all([api.get(`/attachments/${id}`), homeOf(project)])
      .then(([file, home]) => file.project_id !== home && known.set(key, { id, name: file.name, elsewhere: true }))
      // Anything but a clear no can be asked again.
      .catch((e) => (e?.status === 404 ? known.set(key, { id, name: '', elsewhere: false }) : known.delete(key)));
  }
}

/** The files of a text that its readers cannot see. */
export const strangersIn = (ids, project) =>
  ids
    .filter((id) => !uploadOf(id, project))
    .map((id) => known.get(keyOf(id, project)))
    .filter((s) => s && s !== HERE);

/** Upload a file of another project to this one, in its place in the text. */
export async function bringHere({ id, name }, project) {
  const answer = await fetch(contentUrl(id));
  if (!answer.ok) throw new Error('The file could not be read.');
  return replaceFile(id, project, new File([await answer.blob()], name));
}

/** For the next person who signs on in this tab. */
export function forgetStrangers() {
  known.clear();
  homes.clear();
}
