// Reference data from VTTL, cached in memory and in local storage so the sheet keeps
// working (and validating) when the hall WiFi drops.

import { api } from './api';
import { idbGet, idbSet } from './idb';
import type { Club, MatchList, MatchRow, Member, PlayerCategory, RankingEntry, TeamMatch } from './types';
import { menCategory } from './sheet/create';

function load<T>(key: string): T | undefined {
  try {
    const v = localStorage.getItem(key);
    return v ? (JSON.parse(v) as T) : undefined;
  } catch {
    return undefined;
  }
}
function save(key: string, v: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(v));
  } catch {}
}

export const data = $state({
  categories: load<PlayerCategory[]>('vl.cats') ?? [],
  clubs: [] as Club[],
  matches: load<MatchList>('vl.matches.current') ?? null,
  /** Match lists of other clubs (public pages), by club id. The last one is kept on the device. */
  publicMatches: {} as Record<string, PublicList>,
  /** Standings by club id, then by division id: the place of a team in the club night cards. */
  rankings: {} as Record<string, Record<string, RankingEntry[]>>,
  /** "club|category" -> strength list (persisted in IndexedDB, not localStorage). */
  members: {} as Record<string, Member[]>,
});

// Hydrate large read-only reference lists from IndexedDB (migrating any legacy localStorage copies
// so localStorage stays small and reliable for offline score saving).
(function hydrateReferenceIdb() {
  const legacyClubs = load<Club[]>('vl.clubs');
  if (legacyClubs?.length) {
    data.clubs = legacyClubs;
    void idbSet('ref:clubs', legacyClubs).then(() => {
      try { localStorage.removeItem('vl.clubs'); } catch {}
    });
  } else {
    void idbGet<Club[]>('ref:clubs').then((c) => {
      if (c?.length && !data.clubs.length) data.clubs = c;
    });
  }

  const legacyMembers = load<Record<string, Member[]>>('vl.members');
  if (legacyMembers && Object.keys(legacyMembers).length) {
    data.members = { ...legacyMembers, ...data.members };
    void idbSet('ref:members', $state.snapshot(data.members)).then(() => {
      try { localStorage.removeItem('vl.members'); } catch {}
    });
  } else {
    void idbGet<Record<string, Member[]>>('ref:members').then((m) => {
      if (m) data.members = { ...m, ...data.members };
    });
  }
})();

type PublicList = MatchList & { club: Club | null };

export const defaultCategory = () => menCategory(data.categories);

const inflight = new Map<string, Promise<unknown>>();
function once<T>(key: string, f: () => Promise<T>): Promise<T> {
  let p = inflight.get(key) as Promise<T> | undefined;
  if (!p) {
    p = f().finally(() => inflight.delete(key));
    inflight.set(key, p);
  }
  return p;
}

export function loadCategories() {
  return once('cats', async () => {
    data.categories = await api.playerCategories();
    save('vl.cats', data.categories);
    return data.categories;
  });
}

export function loadClubs() {
  return once('clubs', async () => {
    data.clubs = await api.clubs();
    void idbSet('ref:clubs', $state.snapshot(data.clubs));
    return data.clubs;
  });
}

export function loadMatches(season?: number) {
  return once(`matches.${season ?? 'current'}`, async () => {
    const m = await api.clubMatches(season);
    if (!season) {
      data.matches = m;
      save('vl.matches.current', m);
    }
    return m;
  });
}

export function loadPublicMatches(club: string) {
  // The copy on the device shows at once; the server answer replaces it.
  if (!data.publicMatches[club]) {
    const kept = load<{ club: string; list: PublicList }>('vl.public');
    if (kept?.club === club) data.publicMatches[club] = kept.list;
  }
  return once(`public.${club}`, async () => {
    data.publicMatches[club] = await api.publicClub(club);
    save('vl.public', { club, list: data.publicMatches[club] });
    return data.publicMatches[club];
  });
}

/** The standings of the divisions of a club. A failure leaves the cards without a place. */
export function loadRankings(club: string) {
  return once(`rankings.${club}`, async () => {
    data.rankings[club] = await api.publicRankings(club);
    return data.rankings[club];
  });
}

/** Merges standings for one or more divisions of a club (from a batch day response or WS push). */
export function mergeRankings(club: string, byDiv: Record<string, RankingEntry[]>) {
  if (!club) return;
  const cur = data.rankings[club];
  if (!cur) {
    data.rankings[club] = { ...byDiv };
    return;
  }
  for (const [id, list] of Object.entries(byDiv)) cur[id] = list;
}

/** Updates one division's standings in place (from a WebSocket `"ranking"` push). */
export function mergeRanking(club: string, divisionId: number, ranking: RankingEntry[]) {
  if (!club) return;
  const cur = data.rankings[club];
  if (!cur) data.rankings[club] = { [String(divisionId)]: ranking };
  else cur[String(divisionId)] = ranking;
}

/**
 * New VTTL data from the server (the "vttl" push): replaces the rows of the changed matches.
 * `club` = the public club on screen, or null for the own club.
 */
export function mergeMatchRows(club: string | null, season: number, rows: MatchRow[]) {
  const list = club ? data.publicMatches[club] : data.matches;
  if (!list || list.season !== season) return;
  for (const r of rows) {
    const i = list.matches.findIndex((m) => m.matchId === r.matchId);
    if (i >= 0) list.matches[i] = r;
    else list.matches.push(r);
  }
  if (club) save('vl.public', { club, list: $state.snapshot(list) });
  else save('vl.matches.current', $state.snapshot(list));
}

/** Winner per game in VTTL order ("h", "a", "-" = not played), or null without any decided game. */
export function gameWinners(m: TeamMatch): string | null {
  const results = m.details?.results;
  if (!results?.length) return null;
  const out = [...results]
    .sort((a, b) => a.position - b.position)
    .map((g) => {
      if (!g.isHomeForfeited && g.isAwayForfeited) return 'h';
      if (g.isHomeForfeited && !g.isAwayForfeited) return 'a';
      if (g.homeSets > g.awaySets) return 'h';
      if (g.awaySets > g.homeSets) return 'a';
      return '-';
    })
    .join('');
  return /[ha]/.test(out) ? out : null;
}

/**
 * Updates one row in the club's match list from a `TeamMatch` answer (for example when opening a
 * match), so the sidebar stays in sync with the open match.
 */
export function syncMatchRow(club: string | null, m: TeamMatch) {
  const list = club ? data.publicMatches[club] : data.matches;
  if (!list) return;
  const i = list.matches.findIndex((r) => r.matchId === m.matchId);
  if (i < 0) return;
  const cur = list.matches[i];
  const games = gameWinners(m);
  const matchSystem = m.details?.matchSystem || cur.matchSystem;
  const next: MatchRow = {
    ...cur,
    uniqueId: m.uniqueId,
    score: m.score,
    isHomeForfeited: m.isHomeForfeited,
    isAwayForfeited: m.isAwayForfeited,
    isHomeWithdrawn: m.isHomeWithdrawn,
    isAwayWithdrawn: m.isAwayWithdrawn,
    isValidated: m.isValidated,
    isLocked: m.isLocked,
    matchSystem,
    games,
  };
  if (
    cur.uniqueId === next.uniqueId &&
    cur.score === next.score &&
    (cur.games ?? null) === (next.games ?? null) &&
    cur.isValidated === next.isValidated &&
    cur.isLocked === next.isLocked &&
    cur.isHomeForfeited === next.isHomeForfeited &&
    cur.isAwayForfeited === next.isAwayForfeited &&
    !!cur.isHomeWithdrawn === !!next.isHomeWithdrawn &&
    !!cur.isAwayWithdrawn === !!next.isAwayWithdrawn &&
    cur.matchSystem === next.matchSystem
  ) {
    return;
  }
  list.matches[i] = next;
  if (club) save('vl.public', { club, list: $state.snapshot(list) });
  else save('vl.matches.current', $state.snapshot(list));
}

export const memberKey = (club: string, category: number) => `${club.replace('-', '').toUpperCase()}|${category}`;

const membersFetchedAt = new Map<string, number>();
const MEMBERS_FRESH_MS = 30 * 60_000;

export function loadMembers(club: string, category: number, force = false) {
  const key = memberKey(club, category);
  const existing = data.members[key];
  const at = membersFetchedAt.get(key) ?? 0;
  if (!force && existing && Date.now() - at < MEMBERS_FRESH_MS) return Promise.resolve(existing);
  return once(`members.${key}`, async () => {
    const m = await api.members(category, club);
    data.members[key] = m;
    membersFetchedAt.set(key, Date.now());
    void idbSet('ref:members', $state.snapshot(data.members));
    return m;
  });
}

/** Cached strength list, or undefined (and a background load) when not known yet. */
export function members(club: string, category: number): Member[] | undefined {
  if (!club || club === '-') return undefined;
  const m = data.members[memberKey(club, category)];
  if (!m) loadMembers(club, category).catch(() => {});
  return m;
}

export function clubName(id: string): string {
  const norm = id.replace('-', '').toUpperCase();
  return data.clubs.find((c) => c.id.replace('-', '').toUpperCase() === norm)?.name ?? '';
}

export function clubExists(id: string): boolean | undefined {
  if (!data.clubs.length) return undefined;
  const norm = id.replace('-', '').toUpperCase();
  return data.clubs.some((c) => c.id.replace('-', '').toUpperCase() === norm);
}
