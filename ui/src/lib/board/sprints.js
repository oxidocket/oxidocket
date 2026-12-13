// SPDX-License-Identifier: MPL-2.0

// Sprint facts for the board header and the backlog. Dates are ISO days
// (`YYYY-MM-DD`); `today` is passed in so tests don't depend on the clock.

import { isoDate, parseIso } from '../dates.js';
import { formatPoints } from '../format.js';

const DAY = 86_400_000;
const monthDay = (iso) => parseIso(iso).toLocaleDateString('en-US', { month: 'short', day: 'numeric' });
export const todayIso = () => isoDate(new Date());

/** Days left including today (1 on the last day), negative once past the end; null without an end. */
export function daysLeft(sprint, today = todayIso()) {
  if (!sprint.end_date) return null;
  const diff = Math.round((parseIso(sprint.end_date) - parseIso(today)) / DAY);
  return diff >= 0 ? diff + 1 : diff;
}

/** "Nov 24 – Dec 7 · 7 days left" */
export function sprintDates(sprint, today = todayIso()) {
  if (!sprint.start_date && !sprint.end_date) return 'No dates yet';
  const range = `${sprint.start_date ? monthDay(sprint.start_date) : '?'} – ${sprint.end_date ? monthDay(sprint.end_date) : '?'}`;
  if (sprint.state === 'closed' || sprint.state === 'future') return range;
  const left = daysLeft(sprint, today);
  if (left == null) return range;
  const when = left > 1 ? `${left} days left` : left === 1 ? 'last day' : `ended ${-left} ${left === -1 ? 'day' : 'days'} ago`;
  return `${range} · ${when}`;
}

/** Totals of the board, and of its done columns (every status in the `done` category). */
export function sprintTotals(model) {
  const isDone = (c) => c.status_ids.length > 0 && c.status_ids.every((s) => model.lookups.statuses?.[s]?.category === 'done');
  const out = { count: 0, done: 0, points: 0, donePoints: 0 };
  for (const c of model.columns) {
    out.count += c.count;
    out.points += c.points;
    if (isDone(c)) {
      out.done += c.count;
      out.donePoints += c.points;
    }
  }
  return out;
}

/**
 * Planned points against recent velocity (there is no capacity field:
 * the team's own history is the reference). Null without history.
 */
export function capacityNote(planned, velocity) {
  const n = velocity?.sprints?.length ?? 0;
  if (!n || !velocity.average_completed_points) return null;
  const avg = velocity.average_completed_points;
  const recent = n === 1 ? 'the last sprint completed' : `the last ${n} sprints averaged`;
  return { tone: planned > avg * 1.1 ? 'warn' : 'ok', text: `${formatPoints(planned)} points planned; ${recent} ${formatPoints(avg)}` };
}

