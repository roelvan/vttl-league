// The match sheet document. Same content as the ScoreSheet `Match` entity
// (PieterP.ScoreSheet.Model/Database/Entities/Match.cs), so the export and upload work the same.
//
// Every field is a plain value, so a change is always "set this path to this value"
// (see ops.ts). Do not store derived values (scores, wins) in the document.

export interface SetScore {
  l: string;
  r: string;
}

/** One single-player slot. All values are text, as typed on the sheet. */
export interface SheetPlayer {
  name: string;
  computerNumber: string;
  /** Strength-list position ("volgnummer"). */
  position: string;
  index: string;
  ranking: string;
  captain: boolean;
}

export interface Person {
  name: string;
  computerNumber: string;
  clubName: string;
  clubId: string;
}

export interface SheetTeam {
  name: string;
  clubId: string;
  forfeit: boolean;
  /** One entry per single-player slot of the match system, in slot order. */
  players: SheetPlayer[];
  /** One entry per double slot: "1/2", "1/3", … */
  doubles: string[];
  /** One entry per substitute slot: the game position where the substitute plays, or null. */
  substitutes: (number | null)[];
}

export type Level = 'super' | 'national' | 'regional' | 'provincial';

/** What VTTL said when the sheet was made. The validations compare against it. */
export interface OfficialInfo {
  matchId: string;
  /** dd/mm/yyyy, "" for a bye without a date */
  date: string;
  series: string | null;
  homeTeam: string;
  awayTeam: string;
}

export interface Sheet {
  v: 1;
  id: string;
  season: number;
  /** ISO date the sheet belongs to (for the match-day list). */
  day: string;
  isOfficial: boolean;
  matchSystemId: number;
  playerCategory: number;
  official: OfficialInfo | null;

  address: string;
  /** dd/mm/yyyy, as on the paper sheet */
  date: string;
  startHour: string;
  endHour: string;
  matchId: string;
  series: string;
  level: Level;
  men: boolean;
  women: boolean;
  interclub: boolean;
  super: boolean;
  cup: boolean;
  youth: boolean;
  veterans: boolean;
  article632: boolean;
  comments: string;

  home: SheetTeam;
  away: SheetTeam;
  /** results[game][set] */
  results: SetScore[][];

  chiefReferee: Person;
  homeCaptain: Person;
  awayCaptain: Person;
  roomCommissioner: Person;

  /** Live follow: the line-up is done and the evening has started ("Start de ontmoeting"). */
  started?: boolean;
  /** Setup of table 1 and table 2. There are always two tables: odd games on table 1, even games on table 2. */
  tables?: TableSetup[];

  /** Point sequences of the games a scoreboard counted, by game index (for the stats). */
  boardPlay?: (BoardPlay | null)[];

  /** Set after the first full upload; live partial uploads stop then. */
  disablePartialUpload?: boolean;

  /** Last VTTL value seen per field (see vttl.ts `canonical`), for the two-way sync. */
  vttlSeen?: Record<string, string>;
  /** VTTL validated or locked the result: the sheet is read-only. */
  vttlLocked?: boolean;
  /** The last upload (or dry run) of this sheet. */
  upload?: UploadInfo;
}

/** A game counted on a scoreboard, as the server stores it when the game ends
 *  (src/boards.rs `board_play`). */
export interface BoardPlay {
  /** '0' = home won the point, '1' = away. */
  points: string;
  /** Board player (1 = home, 2 = away) who served first in set 1. */
  firstServer: 1 | 2;
  durationMs: number;
  /** [home, away] took their timeout; null = the board did not send it. */
  timeoutsUsed: [boolean, boolean] | null;
}

export interface TableSetup {
  /** Scoreboard device id on this table, or null for manual entry. */
  device: string | null;
}

export interface UploadInfo {
  at: number;
  by: string;
  ok: boolean;
  partial: boolean;
  dryRun: boolean;
  errors: string[];
  /** Read back from VTTL: true = VTTL holds what was sent, false = VTTL differs (see `diff`),
   *  null/absent = not checked (dry run, refused, or the read-back failed). */
  confirmed?: boolean | null;
  /** Canonical keys where VTTL differs (sheet/vttl.ts `keyLabel`). */
  diff?: string[];
  /** Why the read-back failed. */
  checkError?: string | null;
}

export const emptyPlayer = (): SheetPlayer => ({ name: '', computerNumber: '', position: '', index: '', ranking: '', captain: false });
export const emptyPerson = (): Person => ({ name: '', computerNumber: '', clubName: '', clubId: '' });
