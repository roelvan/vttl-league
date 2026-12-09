// Shapes of the server API (camelCase JSON from src/api.rs and src/tabt.rs).

export interface Account {
  account: string;
  member: number | null;
  memberName: string | null;
  club: string | null;
  /** A real upload with this account succeeded once. */
  canUpload: boolean;
}

export interface Venue {
  name: string;
  street: string;
  town: string;
  phone: string;
  comment: string;
}

export interface Club {
  id: string;
  name: string;
  longName: string;
  category: number;
  categoryName: string;
  venues: Venue[];
}

export interface Me {
  account: Account;
  club: Club | null;
  currentSeason: number | null;
  /** false = dry run: uploads are only logged on the server. */
  uploadEnabled: boolean;
}

export interface Member {
  position: number;
  uniqueIndex: number;
  rankingIndex: number;
  firstName: string;
  lastName: string;
  ranking: string;
  status: string;
  club: string;
  gender: string;
  category: string;
}

export interface Season {
  id: number;
  name: string;
  isCurrent: boolean;
}

export interface Team {
  teamId: string;
  letter: string;
  divisionId: number;
  divisionName: string;
  divisionCategory: number;
  matchType: number;
}

export interface ClubInfo {
  club: Club | null;
  teams: Team[];
  season: number;
}

export interface MatchRow {
  matchId: string;
  uniqueId: number;
  week: string;
  date: string;
  time: string;
  venue: Venue | null;
  homeClub: string;
  homeTeam: string;
  awayClub: string;
  awayTeam: string;
  score: string;
  divisionId: number;
  divisionCategory: number;
  isHomeForfeited: boolean;
  isAwayForfeited: boolean;
  isHomeWithdrawn?: boolean;
  isAwayWithdrawn?: boolean;
  isValidated: boolean;
  isLocked: boolean;
  isBye: boolean;
  isHome: boolean;
  teamLetter: string | null;
  divisionName: string | null;
  matchType: number | null;
  matchSystem: number | null;
  divisionLevel: number | null;
  /** Winner per game in VTTL order ("h", "a", "-" = not played); absent without results. */
  games?: string | null;
  /** The division page: a match without a team of the club on screen. */
  neutral?: boolean;
}

/** src/tabt.rs `Division`. */
export interface Division {
  id: number;
  name: string;
  category: number;
  level: number;
  matchType: number;
}

/** One team in the standings of a division (src/tabt.rs `RankingEntry`). */
export interface RankingEntry {
  position: number;
  team: string;
  teamClub: string;
  /** Team matches. */
  played: number;
  won: number;
  lost: number;
  draw: number;
  /** Individual games. */
  gamesWon: number;
  gamesLost: number;
  setsWon: number;
  setsLost: number;
  points: number;
}

/** A division with the matches of one week (src/public.rs `division`). */
export interface DivisionView {
  season: number;
  division: Division;
  /** The week of `rows`; "" for a division without matches. */
  week: string;
  /** In the order of play; `from` and `to` are the first and the last day. */
  weeks: { week: string; from: string; to: string }[];
  ranking: RankingEntry[];
  rows: MatchRow[];
  /** The same matches as `rows`, with the details of VTTL. */
  matches: TeamMatch[];
}

/** One singles game of a player (src/tabt.rs `PlayerResult`). */
export interface PlayerResult {
  /** YYYY-MM-DD */
  date: string;
  firstName: string;
  lastName: string;
  ranking: string;
  club: string;
  won: boolean;
  setsFor: number;
  setsAgainst: number;
  tournament: boolean;
}

/** One player with the results of the season, for the player widget (src/tabt.rs `PlayerInfo`). */
export interface PlayerInfo {
  uniqueIndex: number;
  firstName: string;
  lastName: string;
  ranking: string;
  club: string;
  elo: number | null;
  wins: number;
  losses: number;
  /** Wins and losses against the opponents of each ranking, best ranking first. */
  byRank: { ranking: string; wins: number; losses: number }[];
  /** The newest games first. */
  last: PlayerResult[];
  /** When VTTL gave this (Unix ms). */
  fetchedAt: number;
}

export interface MatchList {
  season: number;
  teams: Team[];
  matches: MatchRow[];
}

export interface Player {
  position: number;
  uniqueIndex: number;
  firstName: string;
  lastName: string;
  ranking: string;
  victoryCount: number;
  isForfeited: boolean;
}

export interface DoubleTeam {
  position: number;
  team: number;
  isForfeited: boolean;
}

export interface IndividualResult {
  position: number;
  homeIndexes: number[];
  awayIndexes: number[];
  homeSets: number;
  awaySets: number;
  isHomeForfeited: boolean;
  isAwayForfeited: boolean;
  scores: string;
}

export interface MatchDetails {
  detailsCreated: boolean;
  matchSystem: number;
  homeCaptain: number;
  awayCaptain: number;
  referee: number;
  homePlayers: Player[];
  awayPlayers: Player[];
  homeDoubles: DoubleTeam[];
  awayDoubles: DoubleTeam[];
  results: IndividualResult[];
  homeScore: number;
  awayScore: number;
}

export interface TeamMatch extends Omit<MatchRow, 'isHome' | 'teamLetter' | 'divisionName' | 'matchType' | 'matchSystem' | 'divisionLevel'> {
  venueClub: string;
  isHomeWithdrawn: boolean;
  isAwayWithdrawn: boolean;
  details: MatchDetails | null;
  /** When the server got this data from VTTL (epoch ms). Absent when it does not tell. */
  fetchedAt?: number | null;
}

export interface PlayerCategory {
  id: number;
  name: string;
  shortName: string;
  rankingCategory: number;
  sex: string;
  minAge: number | null;
  maxAge: number | null;
  isGroup: boolean;
  groupMembers: number[];
}

export interface MatchDef {
  position: number;
  kind: number;
  homeIndex: number;
  awayIndex: number;
  allowSubstitute: boolean;
}

export interface MatchSystem {
  id: number;
  name: string;
  setCount: number;
  pointCount: number;
  singleMatchCount: number;
  doubleMatchCount: number;
  forcedDoubleTeams: boolean;
  substituteCount: number;
  defs: MatchDef[];
}
