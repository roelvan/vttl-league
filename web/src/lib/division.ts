// All matches of a division in one week, from VTTL.

import { api } from './api';
import type { DivisionView } from './types';

/** VTTL has new data after a minute at the earliest (the cache of the server). */
const REFRESH_MS = 60_000;

/** The answers of this session, so a week seen before shows at once. */
const kept = new Map<string, DivisionView>();

/**
 * Follows a division week. `on` gets the kept answer at once (or null), then a new answer each
 * minute while the page is visible. An error only comes when there is no kept answer.
 * Returns the function that stops it.
 */
export function followDivision(club: string, division: number, week: string | null, on: (view: DivisionView | null, error: string) => void) {
  const key = (wk: string | null) => `${club}|${division}|${wk ?? ''}`;
  on(kept.get(key(week)) ?? null, '');
  let stop = false;
  const load = async () => {
    if (document.hidden) return;
    try {
      const v = await api.publicDivision(club, division, week);
      if (stop) return;
      kept.set(key(week), v);
      kept.set(key(v.week), v);
      on(v, '');
    } catch (e) {
      if (!stop && !kept.has(key(week))) on(null, e instanceof Error ? e.message : 'Laden mislukt');
    }
  };
  load();
  const timer = setInterval(load, REFRESH_MS);
  document.addEventListener('visibilitychange', load);
  return () => {
    stop = true;
    clearInterval(timer);
    document.removeEventListener('visibilitychange', load);
  };
}
