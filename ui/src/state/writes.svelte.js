// Adapter for instance-wide write pauses (maintenance mode). The admin team's
// state/instance.svelte.js provides `writesPaused()`; until it lands on
// develop nothing is ever paused here. To switch over, replace the function
// below with:
//
//   export { writesPaused } from './instance.svelte.js';
//
// and make issues/PausedNote.svelte re-export the admin team's PausedNote.
// Every issue screen reads it through ProjectMeta.canEdit, so write actions
// disable themselves while writes are paused.

/** Are writes paused instance-wide (maintenance)? */
export function writesPaused() {
  return false;
}
