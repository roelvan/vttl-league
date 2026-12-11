// Club night: one card per team match of the club on a day.

import type { MatchRow, RankingEntry } from './types';
import type { Sheet } from './sheet/types';
import { liveView, lineup, type LineRow, type TableView } from './live';
import { byTeam } from './format';
import { SYSTEMS } from './sheet/systems';

export function gameCountForSystem(sysId: number | null | undefined): number {
  return sysId != null ? (SYSTEMS[sysId]?.games.length ?? 0) : 0;
}

/** Expected number of rows per team in LineupDuels for this match system (0 when unknown). */
export function lineupRowCount(sysId: number | null | undefined): number {
  const sys = sysId != null ? SYSTEMS[sysId] : undefined;
  if (!sys) return 0;
  const used = new Set<number>();
  for (const g of sys.games) for (const s of g.home) used.add(s);
  return sys.slots.filter((s, i) => s.kind !== 'sub' && used.has(i)).length;
}

function gameCount(row: MatchRow) {
  return gameCountForSystem(row.matchType ?? row.matchSystem);
}

/** "Afdeling 1 - Prov. West-Vl. - Heren" -> "Afdeling 1 · Heren" */
export function shortDivision(name: string) {
  const p = name.split(' - ').map((x) => x.trim()).filter(Boolean);
  return p.length > 2 ? `${p[0]} · ${p.at(-1)}` : p.join(' · ');
}

/** "Afdeling 5C - Prov. West-Vl. - Heren" -> "5C". A name without "Afdeling" keeps its first part: "Super". */
export function divisionCode(name: string) {
  return (name.split(' - ')[0] ?? '').trim().replace(/^afdeling\s+/i, '');
}

/** The line of a team in the standings of its division: the same club and the same team letter. */
export function standingOf(ranking: RankingEntry[] | undefined, club: string, team: string): RankingEntry | undefined {
  if (!ranking) return undefined;
  const norm = (c: string) => c.replace('-', '').toUpperCase();
  // "T.T.C. Zonnebeke A" in the standings is "Zonnebeke A" in a match.
  const letter = (t: string) => t.trim().split(/\s+/).pop() ?? '';
  const ofClub = ranking.filter((e) => norm(e.teamClub) === norm(club));
  return ofClub.find((e) => letter(e.team) === letter(team)) ?? (ofClub.length === 1 ? ofClub[0] : undefined);
}

/** "Zonnebeke A" -> "ZON A": three letters of the club name and the team letter. */
export function teamCode(team: string) {
  const words = team.trim().split(/\s+/).filter(Boolean);
  const letter = words.length > 1 && /^[A-Z]{1,2}$/.test(words.at(-1)!) ? words.pop()! : '';
  // "T.T.C. Zonnebeke", "Sint-Niklase TTK": the club type is not the name.
  const named = words.filter((w) => !/^(k\.?)?t\.?t\.?[ck]\.?$/i.test(w));
  const code = (named.length ? named : words).join('').replace(/[^\p{L}\d]/gu, '').slice(0, 3).toUpperCase();
  return letter ? `${code} ${letter}` : code;
}

/** The colour class of a place: gold, silver, bronze, or none. */
export const placeClass = (position: number) => (position >= 1 && position <= 3 ? `p${position}` : '');

export type NightState = 'live' | 'final' | 'soon' | 'bye' | 'withdrawn';

/** Algemeen forfait (AF): one of the teams withdrew from the division. */
export const isWithdrawn = (row: Pick<MatchRow, 'score' | 'isHomeWithdrawn' | 'isAwayWithdrawn'>) =>
  !!row.isHomeWithdrawn || !!row.isAwayWithdrawn || /\(\s*af\s*\)/i.test(row.score);

export interface NightCard {
  row: MatchRow;
  division: string;
  isHome: boolean;
  /** A match without a team of the club on screen (the division page). */
  neutral: boolean;
  homeScore: number | null;
  awayScore: number | null;
  /** One entry per game: who won it, or live. Empty when the match system is unknown. */
  segments: ('h' | 'a' | 'live' | '')[];
  played: number;
  total: number;
  state: NightState;
  /** Team forfeit (FF): one of the teams forfeited the match. */
  forfeit: boolean;
  tables: string;
  /** From our point of view. */
  outcome: 'won' | 'lost' | 'draw' | null;
  /** The tables with a game in progress (own home matches only). */
  live: TableView[];
  /** Sets of a game in this match system. */
  boxes: number;
  /** The players of the two teams with their games; null when no player is known. */
  lineup: { home: LineRow[]; away: LineRow[] } | null;
  /** Expected rows per side in LineupDuels when the match has results (for the loading skeleton). */
  lineupRows: number;
}

function parseScore(s: string): [number, number] | null {
  const m = /^\s*(\d+)\s*-\s*(\d+)/.exec(s);
  return m ? [Number(m[1]), Number(m[2])] : null;
}

/** The line-ups of a match record, when it has a player. */
function lineupOf(sheet: Sheet | undefined): NightCard['lineup'] {
  if (!sheet) return null;
  try {
    const v = liveView(sheet);
    const l = { home: lineup(sheet, v, 'home'), away: lineup(sheet, v, 'away') };
    return [...l.home, ...l.away].some((r) => !r.double && r.person.full) ? l : null;
  } catch {
    return null; // unknown match system
  }
}

/**
 * `sheet` is the stored record: the live truth of a home match. `known` is any record of the
 * match on this device (also a copy of the VTTL data): it gives the line-ups.
 */
export function nightCard(row: MatchRow, sheet: Sheet | undefined, known: Sheet | undefined = sheet): NightCard {
  const division = shortDivision(row.divisionName ?? '');
  const neutral = !!row.neutral;
  if (row.isBye || isWithdrawn(row)) {
    return {
      row,
      division,
      isHome: row.isHome,
      neutral,
      homeScore: null,
      awayScore: null,
      segments: [],
      played: 0,
      total: 0,
      state: row.isBye ? 'bye' : 'withdrawn',
      forfeit: false,
      tables: '',
      outcome: null,
      live: [],
      boxes: 0,
      lineup: null,
      lineupRows: 0,
    };
  }
  let homeScore: number | null = null;
  let awayScore: number | null = null;
  let segments: NightCard['segments'] = [];
  let played = 0;
  let total = 0;
  let state: NightState = 'soon';
  let forfeit = false;
  let tables = row.isHome || neutral ? '' : 'Uit';
  let live: TableView[] = [];
  let boxes = 0;

  // Our own home matches: the stored record is the live truth. Away matches: VTTL only.
  if (sheet && row.isHome) {
    try {
      const v = liveView(sheet);
      homeScore = v.homeWins;
      awayScore = v.awayWins;
      total = v.games.length;
      played = v.games.filter((g) => g.state === 'final').length;
      segments = v.games.map((g) => (g.winner ?? (g.state === 'live' ? 'live' : '')));
      state = v.complete ? 'final' : v.started ? 'live' : 'soon';
      forfeit = sheet.home.forfeit || sheet.away.forfeit;
      if (forfeit) {
        total = 0;
        played = 0;
        segments = [];
      } else if (state === 'live') {
        live = v.tables.filter((t) => t.current);
      }
      boxes = v.sys.boxes;
    } catch {
      // Unknown match system: fall back to the VTTL row.
    }
  }
  if (homeScore === null) {
    const s = parseScore(row.score);
    total = gameCount(row);
    const hasNonZero = !!s && (s[0] > 0 || s[1] > 0);
    if (row.isHomeForfeited !== row.isAwayForfeited) {
      // Team forfeit (e.g. "16-0 ff"): no individual games were played.
      const winner: 'h' | 'a' = row.isAwayForfeited ? 'h' : 'a';
      [homeScore, awayScore] = hasNonZero ? s! : winner === 'h' ? [total, 0] : [0, total];
      played = 0;
      total = 0;
      state = 'final';
      forfeit = true;
      segments = [];
    } else if (s) {
      [homeScore, awayScore] = s;
      played = s[0] + s[1];
      forfeit = row.isHomeForfeited || row.isAwayForfeited || /\bff\b/i.test(row.score);
      state = row.isValidated || row.isLocked || forfeit || (total && played >= total) ? 'final' : 'live';
      if (forfeit) {
        played = 0;
        total = 0;
        segments = [];
      } else {
        // The real game order when VTTL has individual winners, else home wins first.
        const order = row.games && /[ha]/.test(row.games) ? row.games : '';
        segments = Array.from({ length: Math.max(total, played, order.length) }, (_, i) =>
          order ? (order[i] === 'h' ? 'h' : order[i] === 'a' ? 'a' : '') : i < s[0] ? 'h' : i < played ? 'a' : '',
        );
      }
    } else {
      // No score yet: 0–0 and one empty segment per game, as for a home match that did not start.
      homeScore = awayScore = 0;
      segments = Array.from({ length: total }, () => '' as const);
    }
  }
  if (homeScore !== null && state === 'soon' && (homeScore || awayScore)) state = 'live';

  const ours = row.isHome ? homeScore : awayScore;
  const theirs = row.isHome ? awayScore : homeScore;
  const outcome = !neutral && state === 'final' && ours !== null && theirs !== null ? (ours > theirs ? 'won' : ours < theirs ? 'lost' : 'draw') : null;
  const lineupData = forfeit ? null : lineupOf(known);
  const expectsLineup = !forfeit && (state === 'final' || state === 'live');
  const sysId = known?.matchSystemId ?? sheet?.matchSystemId ?? row.matchType ?? row.matchSystem;
  const lineupRows = expectsLineup ? (lineupRowCount(sysId) || (played >= 10 ? 4 : played > 0 ? 3 : 0)) : 0;
  return { row, division, isHome: row.isHome, neutral, homeScore, awayScore, segments, played, total, state, forfeit, tables, outcome, live, boxes, lineup: lineupData, lineupRows };
}

/**
 * True when the card opens its match. AF never opens; FF only opens for an own home match
 * that can still change (to edit or upload it).
 */
export const opens = (c: NightCard, isPublic: boolean) =>
  c.state !== 'withdrawn' && (!c.forfeit || (!isPublic && c.isHome && !c.neutral && !c.row.isValidated && !c.row.isLocked));

/** The matches of a day, best team first. */
export function matchesOn(rows: MatchRow[], day: string) {
  return rows.filter((m) => m.date === day).sort(byTeam);
}

/** The match days of the season, sorted. */
export function matchDays(rows: MatchRow[]) {
  return [...new Set(rows.filter((m) => m.date && !m.isBye).map((m) => m.date))].sort();
}
