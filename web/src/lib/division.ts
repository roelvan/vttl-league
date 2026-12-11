// All matches of a division in one week, from VTTL.

import { api } from './api';
import { todayIso } from './format';
import { isWithdrawn } from './night';
import { onServerEvent, watchDivision } from './workspace.svelte';
import type { DivisionView, RankingEntry } from './types';

/** Live/unvalidated weeks refresh at most once per minute (fallback alongside WebSocket push). */
const REFRESH_MS = 60_000;

/** The answers of this session, so a week seen before shows at once. */
const kept = new Map<string, DivisionView>();

// The last answers also stay on the device, so a week shows at once after a reload too.
// One item per answer: a new answer each minute then writes one week, not all of them.
const INDEX = 'vl.div';
const KEEP = 20;
const item = (key: string) => `${INDEX}.${key}`;

function keptView(key: string): DivisionView | null {
  let v = kept.get(key);
  if (!v) {
    try {
      const text = localStorage.getItem(item(key));
      if (text) {
        v = JSON.parse(text) as DivisionView;
        kept.set(key, v);
      }
    } catch {}
  }
  return v ?? null;
}

function keep(key: string, v: DivisionView) {
  kept.set(key, v);
  try {
    // The index has the keys, last used first. The answers past the limit go.
    const keys: string[] = JSON.parse(localStorage.getItem(INDEX) ?? '[]');
    const next = [key, ...keys.filter((k) => k !== key)];
    for (const k of next.splice(KEEP)) localStorage.removeItem(item(k));
    localStorage.setItem(item(key), JSON.stringify(v));
    localStorage.setItem(INDEX, JSON.stringify(next));
  } catch {}
}

function yesterdayIso(): string {
  const d = new Date();
  d.setDate(d.getDate() - 1);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
}

/**
 * True only when this division week can still change quickly (today, yesterday, or a past week
 * with unvalidated matches). Validated past weeks and future weeks do not poll every minute;
 * any rare server-side background change arrives via WebSocket push.
 */
export function shouldPollDivision(v: DivisionView | null): boolean {
  if (!v || !v.rows.length) return false;
  const active = v.rows.filter((r) => !r.isBye && !isWithdrawn(r) && r.date);
  if (!active.length) return false;
  const today = todayIso();
  const yesterday = yesterdayIso();
  // Strictly in the future: no 60 s polling needed.
  if (active.every((r) => r.date > today)) return false;
  // All matches validated/locked and older than yesterday: final past week, no polling needed.
  const allFinal = active.every((r) => r.isValidated || r.isLocked);
  const maxDate = active.reduce((max, r) => (r.date > max ? r.date : max), '');
  if (allFinal && maxDate < yesterday) return false;
  return true;
}

/**
 * Follows a division week. `on` gets the kept answer at once (or null; also after a reload), then
 * syncs once from the server (fast SQLite mirror). Only live/unvalidated weeks keep a 60 s timer;
 * background server changes for any week (including validated past weeks) arrive over WebSocket.
 * Returns the function that stops it.
 */
export function followDivision(club: string, division: number, week: string | null, on: (view: DivisionView | null, error: string) => void) {
  const key = (wk: string | null) => `${club}|${division}|${wk ?? ''}`;
  let current = keptView(key(week));
  on(current, '');
  let stop = false;
  let timer: ReturnType<typeof setInterval> | undefined;

  const syncTimer = () => {
    const need = shouldPollDivision(current);
    watchDivision(need && current ? division : null, need && current ? current.week : null);
    if (need && !timer) timer = setInterval(load, REFRESH_MS);
    else if (!need && timer) {
      clearInterval(timer);
      timer = undefined;
    }
  };

  const load = async () => {
    if (document.hidden) return;
    try {
      const v = await api.publicDivision(club, division, week);
      if (stop) return;
      current = v;
      keep(key(v.week), v);
      if (week !== v.week) keep(key(week), v);
      on(v, '');
      syncTimer();
    } catch (e) {
      if (!stop && !current) on(null, e instanceof Error ? e.message : 'Laden mislukt');
    }
  };

  const onVisible = () => {
    if (!document.hidden && (!current || shouldPollDivision(current))) load();
  };

  // Live background updates from the server's SQLite mirror revalidator.
  const unsub = onServerEvent((msg) => {
    if (stop) return;
    if (msg.type === 'ranking' && msg.divisionId === division && Array.isArray(msg.ranking) && current) {
      current = { ...current, ranking: msg.ranking as RankingEntry[] };
      keep(key(current.week), current);
      if (week !== current.week) keep(key(week), current);
      on(current, '');
    } else if (msg.type === 'division' && msg.divisionId === division) {
      const activeWeek = current?.week ?? week;
      if (!msg.week || !activeWeek || msg.week === activeWeek) load();
    }
  });

  load();
  syncTimer();
  document.addEventListener('visibilitychange', onVisible);
  return () => {
    stop = true;
    clearInterval(timer);
    watchDivision(null, null);
    unsub();
    document.removeEventListener('visibilitychange', onVisible);
  };
}
