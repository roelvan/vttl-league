// Fetch wrapper for the server API.
//
// The hall WiFi has a captive portal that asks for a new login about every 30 minutes.
// While it does, every request gets a redirect or an HTML page instead of our JSON.
// Those answers are reported as `offline` (kind "portal"), never as data.

import type { Me, Member, PlayerInfo, ClubInfo, MatchList, TeamMatch, DivisionView, RankingEntry, PlayerCategory, MatchSystem, Season, Club } from './types';
import type { Sheet } from './sheet/types';
import type { Op } from './sheet/ops';
import type { Device, BoardState, AutoSend } from './boards.svelte';

export interface BoardLink {
  device: string;
  sheet: string;
  game: number;
  player1: { first: string; last: string };
  player2: { first: string; last: string };
}

/** A club in the club search list. */
export interface ClubLine {
  id: string;
  name: string;
  longName: string;
  categoryName: string;
}

export interface StoredSheet {
  id: string;
  rev: number;
  day: string;
  season: number;
  doc: Sheet;
}

/** One club night in a single server round-trip: stored sheets, full VTTL matches and standings. */
export interface ClubDayView {
  season: number;
  day: string;
  sheets: StoredSheet[];
  matches: TeamMatch[];
  rankings: Record<string, RankingEntry[]>;
}

/** The result of an upload (src/uploader.rs `Outcome`). */
export interface UploadOutcome {
  ok: boolean;
  dryRun: boolean;
  partial: boolean;
  errors: string[];
  data: string;
  /** Read back from VTTL: true = VTTL holds it, false = VTTL differs, null = not checked. */
  confirmed?: boolean | null;
  diff?: string[];
  checkError?: string | null;
}

/** One row of the VTTL log of a match (src/uploader.rs `LogEntry`). */
export interface UploadLogEntry extends UploadOutcome {
  at: number;
  account: string;
  /** "auto" (after a change), "manual" (upload button) or "retry" (retry queue). */
  source: string;
  confirmed: boolean | null;
  diff: string[];
}

export class ApiError extends Error {
  constructor(
    public status: number,
    public code: string,
    message: string,
  ) {
    super(message);
  }
}

export class OfflineError extends Error {
  constructor(public kind: 'network' | 'portal') {
    super(kind === 'portal' ? 'De wifi vraagt om opnieuw aan te melden.' : 'Geen verbinding met de server.');
  }
}

type Listener = (online: boolean, kind?: 'network' | 'portal') => void;
const listeners = new Set<Listener>();
export function onConnectivity(l: Listener) {
  listeners.add(l);
  return () => listeners.delete(l);
}
function report(online: boolean, kind?: 'network' | 'portal') {
  for (const l of listeners) l(online, kind);
}

/** Called when the server says the session is gone (not for a wrong password at the login). */
let unauthorized: () => void = () => {};
export function onUnauthorized(f: () => void) {
  unauthorized = f;
}

export type ConditionalResult<T> = { notModified: true } | { notModified: false; data: T; etag: string | null };

async function requestConditional<T>(path: string, etag?: string | null): Promise<ConditionalResult<T>> {
  const headers: Record<string, string> = { accept: 'application/json' };
  if (etag) headers['if-none-match'] = etag;
  let res: Response;
  try {
    res = await fetch(path, {
      method: 'GET',
      redirect: 'manual',
      credentials: 'same-origin',
      headers,
    });
  } catch {
    report(false, 'network');
    throw new OfflineError('network');
  }
  if (res.type === 'opaqueredirect' || (res.status >= 300 && res.status < 400 && res.status !== 304)) {
    report(false, 'portal');
    throw new OfflineError('portal');
  }
  if (res.status === 304) {
    // Only trust a 304 from our own server (guard against a captive portal proxy).
    if (res.headers.get('x-vl-app') !== '1') {
      report(false, 'portal');
      throw new OfflineError('portal');
    }
    report(true);
    return { notModified: true };
  }
  const type = res.headers.get('content-type') ?? '';
  if (!type.includes('application/json')) {
    report(false, res.ok ? 'portal' : 'network');
    throw new OfflineError(res.ok ? 'portal' : 'network');
  }
  report(true);
  const data = await res.json();
  if (res.status === 401) unauthorized();
  if (!res.ok) throw new ApiError(res.status, data.error ?? 'error', data.message ?? res.statusText);
  return { notModified: false, data: data as T, etag: res.headers.get('etag') };
}

async function request<T>(method: string, path: string, body?: unknown): Promise<T> {
  let res: Response;
  try {
    res = await fetch(path, {
      method,
      redirect: 'manual',
      credentials: 'same-origin',
      headers: body === undefined ? { accept: 'application/json' } : { 'content-type': 'application/json', accept: 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  } catch {
    report(false, 'network');
    throw new OfflineError('network');
  }
  if (res.type === 'opaqueredirect' || (res.status >= 300 && res.status < 400)) {
    report(false, 'portal');
    throw new OfflineError('portal');
  }
  if (res.status === 204) {
    report(true);
    return undefined as T;
  }
  const type = res.headers.get('content-type') ?? '';
  if (!type.includes('application/json')) {
    // A portal page, or a proxy error page in front of the server.
    report(false, res.ok ? 'portal' : 'network');
    throw new OfflineError(res.ok ? 'portal' : 'network');
  }
  report(true);
  const data = await res.json();
  if (res.status === 401 && path !== '/api/login') unauthorized();
  if (!res.ok) throw new ApiError(res.status, data.error ?? 'error', data.message ?? res.statusText);
  return data as T;
}

const q = (season?: number) => (season ? `?season=${season}` : '');

export const api = {
  login: (account: string, password: string) => request<Me>('POST', '/api/login', { account, password }),
  logout: () => request<void>('POST', '/api/logout'),
  me: () => request<Me>('GET', '/api/me'),
  setMember: (uniqueIndex: number | null) => request<Me>('POST', '/api/me/member', { uniqueIndex }),
  searchMembers: (name: string) => request<Member[]>('GET', `/api/members/search?q=${encodeURIComponent(name)}`),
  player: (id: number) => request<PlayerInfo>('GET', `/api/player?id=${id}`),
  /** Asks the server to get these players from VTTL in the background (it skips the fresh ones). */
  warmPlayers: (ids: number[]) => request<void>('POST', '/api/players/warm', { ids }),
  seasons: () => request<Season[]>('GET', '/api/seasons'),
  club: (season?: number) => request<ClubInfo>('GET', `/api/club${q(season)}`),
  clubMatches: (season?: number) => request<MatchList>('GET', `/api/club/matches${q(season)}`),
  clubDay: (day: string, season?: number) =>
    request<ClubDayView>('GET', `/api/club/day?day=${encodeURIComponent(day)}${season ? `&season=${season}` : ''}`),
  clubDayConditional: (day: string, season?: number, etag?: string | null) =>
    requestConditional<ClubDayView>(`/api/club/day?day=${encodeURIComponent(day)}${season ? `&season=${season}` : ''}`, etag),
  match: (matchId: string, season?: number) =>
    request<TeamMatch>('GET', `/api/match?id=${encodeURIComponent(matchId)}${season ? `&season=${season}` : ''}`),
  members: (category: number, club?: string, season?: number) => {
    const p = new URLSearchParams({ category: String(category) });
    if (club) p.set('club', club);
    if (season) p.set('season', String(season));
    return request<Member[]>('GET', `/api/club/members?${p}`);
  },
  playerCategories: (season?: number) => request<PlayerCategory[]>('GET', `/api/player-categories${q(season)}`),
  matchSystems: () => request<MatchSystem[]>('GET', '/api/match-systems'),
  clubs: (season?: number) => request<Club[]>('GET', `/api/clubs${q(season)}`),
  sheetsOn: (day: string) => request<StoredSheet[]>('GET', `/api/sheets?day=${encodeURIComponent(day)}`),
  sheet: (id: string) => request<StoredSheet>('GET', `/api/sheet?id=${encodeURIComponent(id)}`),
  createSheet: (doc: Sheet) =>
    request<{ sheet: StoredSheet; created: boolean }>('PUT', '/api/sheet', { id: doc.id, day: doc.day, season: doc.season, doc }),
  upload: (id: string) => request<UploadOutcome>('POST', '/api/upload', { id }),
  uploadLog: (id: string) => request<UploadLogEntry[]>('GET', `/api/uploads?id=${encodeURIComponent(id)}`),
  devices: () => request<Device[]>('GET', '/api/devices'),
  saveDevice: (id: string, alias: string) => request<void>('PUT', '/api/devices', { id, alias }),
  deleteDevice: (id: string) => request<void>('DELETE', `/api/devices?id=${encodeURIComponent(id)}`),
  boardStates: () => request<BoardState[]>('GET', '/api/boards'),
  boardAutoSends: () => request<AutoSend[]>('GET', '/api/boards/auto-send'),
  linkBoard: (b: BoardLink) => request<BoardState>('POST', '/api/boards/link', b),
  unlinkBoard: (device: string) => request<void>('POST', '/api/boards/unlink', { device }),
  // Public, read-only (no login): anyone with the link follows live.
  publicClubs: () => request<ClubLine[]>('GET', '/api/public/clubs'),
  publicClub: (club: string) => request<MatchList & { club: Club | null }>('GET', `/api/public/club?club=${encodeURIComponent(club)}`),
  publicDay: (club: string, day: string) =>
    request<ClubDayView>('GET', `/api/public/day?club=${encodeURIComponent(club)}&day=${encodeURIComponent(day)}`),
  publicDayConditional: (club: string, day: string, etag?: string | null) =>
    requestConditional<ClubDayView>(`/api/public/day?club=${encodeURIComponent(club)}&day=${encodeURIComponent(day)}`, etag),
  /** The standings of the divisions of the teams of a club, by division id. */
  publicRankings: (club: string) => request<Record<string, RankingEntry[]>>('GET', `/api/public/rankings?club=${encodeURIComponent(club)}`),
  /** A division seen from a club; without `week`, the week in progress. */
  publicDivision: (club: string, id: number, week?: string | null) =>
    request<DivisionView>('GET', `/api/public/division?club=${encodeURIComponent(club)}&id=${id}${week ? `&week=${encodeURIComponent(week)}` : ''}`),
  publicDivisionConditional: (club: string, id: number, week?: string | null, etag?: string | null) =>
    requestConditional<DivisionView>(
      `/api/public/division?club=${encodeURIComponent(club)}&id=${id}${week ? `&week=${encodeURIComponent(week)}` : ''}`,
      etag,
    ),
  publicSheets: (club: string, day: string) =>
    request<StoredSheet[]>('GET', `/api/public/sheets?club=${encodeURIComponent(club)}&day=${encodeURIComponent(day)}`),
  publicSheet: (club: string, id: string) => request<StoredSheet>('GET', `/api/public/sheet?club=${encodeURIComponent(club)}&id=${encodeURIComponent(id)}`),
  publicMatch: (club: string, id: string) => request<TeamMatch>('GET', `/api/public/match?club=${encodeURIComponent(club)}&id=${encodeURIComponent(id)}`),
  /** Null when the player is not in a line-up of the club, or VTTL does not know the player. */
  publicPlayer: (club: string, id: number) => request<PlayerInfo | null>('GET', `/api/public/player?club=${encodeURIComponent(club)}&id=${id}`),
  /** As `warmPlayers`, for a spectator: the server only gets the players of a line-up of the club. */
  publicWarmPlayers: (club: string, ids: number[]) => request<void>('POST', '/api/public/players/warm', { club, ids }),
  publicBoards: (club: string) => request<{ devices: Device[]; states: BoardState[]; autoSends?: AutoSend[] }>('GET', `/api/public/boards?club=${encodeURIComponent(club)}`),
  sheetOps: (id: string, clientId: string, seq: number, ops: Op[]) =>
    request<{ rev: number; seq: number }>('POST', '/api/sheet/ops', { id, clientId, seq, ops }),
};
