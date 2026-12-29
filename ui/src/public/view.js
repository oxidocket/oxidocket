// SPDX-License-Identifier: MPL-2.0

// What people can read without signing on, for the address of a screen. The answers
// have no people in them, and what is not public is not there (404).
import { api } from '../lib/api.js';

const at = encodeURIComponent;
/** `auth: false`: nobody has to be signed on, so nobody is signed out by it. */
export const getPublic = (path) => api.get(`/public${path}`, { auth: false });

/** The issues of a project, `open` ones, done ones or (null) all. */
export const publicIssues = (key, open = null, cursor = null) =>
  getPublic(`/projects/${at(key)}/issues?limit=50${open === null ? '' : `&open=${open}`}${cursor ? `&cursor=${at(cursor)}` : ''}`);
export const publicComments = (key, cursor = null) => getPublic(`/issues/${at(key)}/comments${cursor ? `?cursor=${at(cursor)}` : ''}`);

const outline = async (project) => ({ kind: 'pages', project, nodes: await getPublic(`/projects/${at(project.key)}/pages`) });
const projectOf = (key) => getPublic(`/projects/${at(key)}`);

/**
 * What to show at an address, or null if nothing there is public.
 * @param {{ name: string, params: Record<string, string|undefined>, path: string }} address
 */
export async function publicView({ name, params, path }) {
  try {
    if (name === 'issue') {
      const [issue, comments] = await Promise.all([getPublic(`/issues/${at(params.key)}`), publicComments(params.key)]);
      return { kind: 'issue', project: await projectOf(issue.project_key), issue, comments };
    }
    if (name === 'page' && (params.path || params.id)) {
      const page = await getPublic(params.id ? `/pages/${at(params.id)}` : `/pages/resolve?path=${at(path)}`);
      return { ...(await outline(await projectOf(page.project_key))), kind: 'page', page };
    }
    if (!params.key) return null;
    const project = await projectOf(params.key);
    if (name === 'page' || !project.issues) return project.pages ? await outline(project) : null;
    return { kind: 'issues', project };
  } catch (e) {
    if (e?.status === 404) return null;
    throw e;
  }
}
