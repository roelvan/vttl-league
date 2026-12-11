// All matches of a division in one week, from VTTL.

import { api } from './api';
import { todayIso } from './format';
import { idbGet, idbPrune, idbSet } from './idb';
import { isWithdrawn } from './night';
import { onServerEvent, watchDivision } from './workspace.svelte';
import type { DivisionView, RankingEntry } from './types';

/** Live/unvalidated weeks refresh at most once per minute (fallback alongside WebSocket push). */
const REFRESH_MS = 60_000;
const DIV_PREFIX = 'div:';
const MAX_KEPT_DIVS = 80;

interface CachedDiv {
  view: DivisionView;
  etag: string | null;
}

/** The answers of this session, so a week seen before shows at once (0 ms). */
const kept = new Map<string, CachedDiv>();

// Free any legacy localStorage `vl.div*` entries so localStorage stays lean for offline scoring.
let cleanedLegacy = false;
function cleanLegacyLocalStorage() {
  if (cleanedLegacy || typeof localStorage === 'undefined') return;
  cleanedLegacy = true;
  try {
    const raw = localStorage.getItem('vl.div');
    if (raw) {
      for (const k of JSON.parse(raw) as string[]) localStorage.removeItem(`vl.div.${k}`);
      localStorage.removeItem('vl.div');
    }
  } catch {}
}

const idbKey = (key: string) => `${DIV_PREFIX}${key}`;

function keep(key: string, view: DivisionView, etag: string | null) {
  const entry: CachedDiv = { view, etag };
  kept.set(key, entry);
  void idbSet(idbKey(key), entry).then(() => idbPrune(DIV_PREFIX, MAX_KEPT_DIVS));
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
 * Follows a division week. `on` gets the cached copy at once (memory 0 ms, else IndexedDB ~1 ms
 * after a reload), then validates against the server using `If-None-Match` (`304 Not Modified`
 * costs 0 bytes and skips re-rendering). Only live/unvalidated weeks keep a 60 s timer + WS watch.
 * Returns the function that stops it.
 */
export function followDivision(club: string, division: number, week: string | null, on: (view: DivisionView | null, error: string) => void) {
  cleanLegacyLocalStorage();
  const key = (wk: string | null) => `${club}|${division}|${wk ?? ''}`;
  const mem = kept.get(key(week));
  let current: DivisionView | null = mem?.view ?? null;
  let currentEtag: string | null = mem?.etag ?? null;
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
      const res = await api.publicDivisionConditional(club, division, week, currentEtag);
      if (stop) return;
      if (res.notModified) {
        syncTimer();
        return;
      }
      current = res.data;
      currentEtag = res.etag;
      keep(key(res.data.week), res.data, res.etag);
      if (week !== res.data.week) keep(key(week), res.data, res.etag);
      on(res.data, '');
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
      // Ranking changed via WS push: invalidate ETag so the next load sees the full state cleanly.
      currentEtag = null;
      keep(key(current.week), current, null);
      if (week !== current.week) keep(key(week), current, null);
      on(current, '');
    } else if (msg.type === 'division' && msg.divisionId === division) {
      const activeWeek = current?.week ?? week;
      if (!msg.week || !activeWeek || msg.week === activeWeek) load();
    }
  });

  // Hydrate from IndexedDB first after a hard refresh so we send If-None-Match and paint immediately.
  if (!current) {
    idbGet<CachedDiv>(idbKey(key(week))).then((cached) => {
      if (stop) return;
      if (cached && !current) {
        current = cached.view;
        currentEtag = cached.etag;
        kept.set(key(week), cached);
        on(current, '');
        syncTimer();
      }
      load();
    });
  } else {
    load();
    syncTimer();
  }

  document.addEventListener('visibilitychange', onVisible);
  return () => {
    stop = true;
    clearInterval(timer);
    watchDivision(null, null);
    unsub();
    document.removeEventListener('visibilitychange', onVisible);
  };
}
