// Match awards ("Hoogtepunten"): pure derivation from a match sheet and its LiveView.
//
// Computes per-team MVPs, total points comparison, and a curated mix of serious stats
// (most points, upsets, thrillers, clutch play) and memorable/fun highlights (comebacks,
// bagels, hard-luck losses, plus scoreboard-powered streaks, saved match points, serve %,
// and marathon duration when `sheet.boardPlay` is present).

import type { Sheet, SetScore } from './sheet/types';
import { gameSlots, setWinner } from './sheet/score';
import { shortName, tally, type GameView, type LiveView, type Person, type Side } from './live';
import { clock, playStats } from './boardStats';
import type { IconName } from '../components/Icon.svelte';

export interface Mvp {
  side: Side;
  /** Tally row key (e.g. "home:0"), used to highlight the player's games. */
  key: string;
  person: Person;
  wins: number;
  losses: number;
  /** Compact stat proof, e.g. "4/4 en +38 pt saldo" or "3/4 en 2 stunts". */
  meta: string;
  games: number[];
}

export interface TeamPoints {
  home: number;
  away: number;
  /** True when the match is complete and the losing team scored more total points. */
  loserScoredMore: boolean;
}

export interface Award {
  id: string;
  icon: IconName;
  /** Short Dutch title, e.g. "Puntenmachine", "Comeback", "Stunt". */
  title: string;
  /** Winner display name(s), e.g. "J. Debruyne" or "J. Debruyne / W. Lemahieu". */
  winner: string;
  /** Stat proof shown underneath, e.g. "198 ptn · 15 sets" or "0–2 → 3–2 tegen K. Ostyn". */
  detail: string;
  /** Team colour accent, or null for neutral (e.g. a shared thriller between two players). */
  side: Side | null;
  /** Game indexes in `view.games` linked to this award (for hover/click highlight). */
  games: number[];
  /** Optional single player for the player popover (when the award belongs to one player). */
  person?: Person;
}

export interface MatchAwardsData {
  /** True while the match is still running (fewer than all games decided). */
  provisional: boolean;
  mvps: Partial<Record<Side, Mvp>>;
  points: TeamPoints;
  highlights: Award[];
}

interface ParsedSet {
  index: number;
  home: number;
  away: number;
  winner: Side;
}

interface PlayerAgg {
  side: Side;
  slot: number;
  key: string;
  person: Person;
  /** Non-WO singles wins & losses (used for fair MVP / points ranking). */
  realWins: number;
  realLosses: number;
  /** Total tally wins & losses (including WO and doubles for display). */
  totalWins: number;
  totalLosses: number;
  doublesWins: number;
  setsWon: number;
  setsLost: number;
  pointsFor: number;
  pointsAgainst: number;
  playedSingles: number;
  upsets: number;
  upsetGap: number;
  tightWon: number;
  tightLost: number;
  decidersWon: number;
  decidersLost: number;
  games: number[];
  tightGames: number[];
  deciderLossGames: number[];
  /** Scoreboard-only serve stats across singles games. */
  serveWon: number;
  served: number;
  boardGames: number[];
}

const otherSide = (s: Side): Side => (s === 'home' ? 'away' : 'home');

function parseNumericSets(sets: SetScore[], view: LiveView): ParsedSet[] {
  const out: ParsedSet[] = [];
  for (let i = 0; i < view.sys.boxes; i++) {
    const s = sets[i];
    if (!s) continue;
    const l = s.l.trim();
    const r = s.r.trim();
    if (!/^\d+$/.test(l) || !/^\d+$/.test(r)) continue;
    const w = setWinner(i, s, view.sys);
    if (w !== 'home' && w !== 'away') continue;
    out.push({ index: i, home: Number(l), away: Number(r), winner: w });
  }
  return out;
}

function whoText(people: Person[]): string {
  const named = people.filter((p) => p.full);
  if (!named.length) return '–';
  if (named.length === 1) return named[0].full;
  return named.map(shortName).join(' / ');
}

function shortWhoText(people: Person[]): string {
  const named = people.filter((p) => p.full);
  if (!named.length) return '–';
  return named.map(shortName).join(' / ');
}

function singlePlayer(g: GameView, side: Side): Person | undefined {
  return !g.double && g[side].people.length === 1 && g[side].people[0].full ? g[side].people[0] : undefined;
}

function fmtSigned(n: number): string {
  return n > 0 ? `+${n}` : `${n}`;
}

/**
 * Position on the VTTL ranking ladder (lower is stronger, 1 unit = 1 ranking step):
 * A = 0, B0..B6 = 1..4, C0..C6 = 5..8, D0..D6 = 9..12, E0..E6 = 13..16, NG = 17.
 */
const STEP_LETTERS = 'BCDE';
export function rankStep(ranking: string): number | null {
  const r = ranking.trim().toUpperCase();
  if (!r) return null;
  if (r === 'NG') return 17;
  if (/^A\d*$/.test(r)) return 0;
  const m = /^([BCDE])\s*([0246])$/.exec(r);
  if (!m) return null;
  return 1 + STEP_LETTERS.indexOf(m[1]) * 4 + Number(m[2]) / 2;
}

/**
 * Counts how many match points `winner` survived in a scoreboard point sequence before winning.
 * Also returns the largest single-set point deficit `winner` overcame in any set they won.
 */
function boardDrama(points: string, firstServer: 1 | 2, bestOf: number, winnerSide: Side) {
  const st = playStats(points, firstServer, bestOf);
  const wIdx = winnerSide === 'home' ? 0 : 1;
  const lIdx = 1 - wIdx;
  const need = Math.floor(bestOf / 2) + 1;

  let matchPointsSaved = 0;
  let setsW = 0;
  let setsL = 0;
  let bestSetComeback: { deficit: number; from: [number, number]; to: [number, number]; setNo: number } | null = null;

  for (const set of st.sets) {
    if (!set.finished) continue;
    const loserAtMatchPoint = setsL === need - 1;
    const wonThisSet = set.score[wIdx] > set.score[lIdx];

    let maxDeficit = 0;
    let atScore: [number, number] = [0, 0];

    for (let i = 0; i < set.progression.length - 1; i++) {
      const cur = set.progression[i];
      const next = set.progression[i + 1];
      const wPts = cur[wIdx];
      const lPts = cur[lIdx];

      // Was the loser one point from winning the match, and did the winner win this point?
      if (loserAtMatchPoint && lPts >= 10 && lPts > wPts && next[wIdx] > cur[wIdx]) {
        matchPointsSaved++;
      }

      if (wonThisSet && lPts - wPts > maxDeficit) {
        maxDeficit = lPts - wPts;
        atScore = [wPts, lPts];
      }
    }

    if (wonThisSet && maxDeficit > 0) {
      const cand = {
        deficit: maxDeficit,
        from: atScore,
        to: [set.score[wIdx], set.score[lIdx]] as [number, number],
        setNo: set.index + 1,
      };
      if (!bestSetComeback || cand.deficit > bestSetComeback.deficit) {
        bestSetComeback = cand;
      }
    }

    if (wonThisSet) setsW++;
    else setsL++;
  }

  return {
    stats: st,
    matchPointsSaved,
    bestSetComeback,
  };
}

/**
 * Computes match awards, per-team MVPs, and team point totals.
 * Returns `null` when no played games have been decided yet (or the match is a forfeit).
 */
export function matchAwards(sheet: Sheet, view: LiveView): MatchAwardsData | null {
  if (sheet.home.forfeit || sheet.away.forfeit) return null;

  const { sys } = view;
  const setCount = sys.setCount;
  const pc = sys.pointCount;

  // Played games that finished normally (no WO, no FF, no error).
  const normalGames: { game: GameView; winner: Side; sets: ParsedSet[]; homePts: number; awayPts: number }[] = [];
  let teamHomePts = 0;
  let teamAwayPts = 0;
  let decidedAny = 0;

  for (const g of view.games) {
    const parsed = parseNumericSets(sheet.results[g.index] ?? [], view);
    const hp = parsed.reduce((acc, s) => acc + s.home, 0);
    const ap = parsed.reduce((acc, s) => acc + s.away, 0);
    teamHomePts += hp;
    teamAwayPts += ap;

    if (g.winner) decidedAny++;

    if ((g.result === 'home' || g.result === 'away') && parsed.length >= setCount) {
      normalGames.push({
        game: g,
        winner: g.result,
        sets: parsed,
        homePts: hp,
        awayPts: ap,
      });
    }
  }

  // Wait until the match is complete or enough games have been played for meaningful awards.
  const minPlayed = Math.min(4, sys.games.length);
  if (!normalGames.length) return null;
  if (!view.complete && decidedAny < minPlayed) return null;

  // Build per-player aggregates from tally rows (single slots only).
  const players = new Map<string, PlayerAgg>();
  for (const side of ['home', 'away'] as Side[]) {
    for (const row of tally(sheet, view, side)) {
      const slot = Number(row.key.split(':')[1]);
      if (sys.slots[slot]?.kind !== 'single') continue;
      if (!row.person.full) continue;
      players.set(row.key, {
        side,
        slot,
        key: row.key,
        person: row.person,
        realWins: 0,
        realLosses: 0,
        totalWins: row.wins,
        totalLosses: row.losses,
        doublesWins: 0,
        setsWon: 0,
        setsLost: 0,
        pointsFor: 0,
        pointsAgainst: 0,
        playedSingles: 0,
        upsets: 0,
        upsetGap: 0,
        tightWon: 0,
        tightLost: 0,
        decidersWon: 0,
        decidersLost: 0,
        games: row.games,
        tightGames: [],
        deciderLossGames: [],
        serveWon: 0,
        served: 0,
        boardGames: [],
      });
    }
  }

  // Track candidates for game-level awards.
  interface UpsetBest {
    gap: number;
    setsLost: number;
    ptDiff: number;
    side: Side;
    game: GameView;
    winnerRank: string;
    loserRank: string;
    score: string;
    person?: Person;
  }
  const best: { upset: UpsetBest | null } = { upset: null };
  let reverseSweepBest: { deficit: number; deciderMargin: number; side: Side; game: GameView; fromSets: string; score: string; opp: string; person?: Person } | null = null;
  let lateComebackBest: { deficit: number; deciderMargin: number; side: Side; game: GameView; opp: string; person?: Person } | null = null;
  let setComebackBest: { deficit: number; from: [number, number]; to: [number, number]; setNo: number; side: Side; game: GameView; person?: Person } | null = null;
  let matchPointsBest: { saved: number; side: Side; game: GameView; opp: string; person?: Person } | null = null;
  let streakBest: { streak: number; side: Side; game: GameView; person?: Person } | null = null;
  let thrillerBest: { fullDist: boolean; ptDiff: number; totalPts: number; deciderTotal: number; winner: Side; game: GameView; score: string; deciderScore: string } | null = null;
  let marathonSetBest: { winPts: number; losePts: number; setNo: number; side: Side; game: GameView; opp: string; person?: Person } | null = null;
  let bagelBest: { count: number; setNo: number; side: Side; game: GameView; opp: string; person?: Person } | null = null;
  let dominantBest: { conceded: number; side: Side; game: GameView; opp: string; person?: Person } | null = null;
  let heartbreakerPtsBest: { diff: number; wonPts: number; lostPts: number; side: Side; game: GameView; score: string; person?: Person } | null = null;
  let durationBest: { ms: number; winner: Side; game: GameView; score: string } | null = null;
  let boardDurationCount = 0;

  for (const ng of normalGames) {
    const { game: g, winner, sets, homePts, awayPts } = ng;
    const loser = otherSide(winner);
    const winSets = winner === 'home' ? g.home.sets : g.away.sets;
    const loseSets = winner === 'home' ? g.away.sets : g.home.sets;
    const winPts = winner === 'home' ? homePts : awayPts;
    const losePts = winner === 'home' ? awayPts : homePts;
    const isFullDist = winSets === setCount && loseSets === setCount - 1;

    // 1. Update individual singles player stats (fair across systems with doubles).
    if (!g.double) {
      const hSlots = gameSlots(sheet, sys, g.index, 'home');
      const aSlots = gameSlots(sheet, sys, g.index, 'away');
      const hp = hSlots.length === 1 ? players.get(`home:${hSlots[0]}`) : undefined;
      const ap = aSlots.length === 1 ? players.get(`away:${aSlots[0]}`) : undefined;

      const updatePlayer = (p: PlayerAgg, opp: PlayerAgg | undefined, won: boolean, pPts: number, oPts: number, pSets: number, oSets: number) => {
        p.playedSingles++;
        if (won) p.realWins++;
        else p.realLosses++;
        p.setsWon += pSets;
        p.setsLost += oSets;
        p.pointsFor += pPts;
        p.pointsAgainst += oPts;

        if (isFullDist) {
          if (won) p.decidersWon++;
          else {
            p.decidersLost++;
            p.deciderLossGames.push(g.index);
          }
        }

        // Tight sets (won/lost by exactly 2 points).
        let hadTight = false;
        for (const s of sets) {
          if (Math.abs(s.home - s.away) === 2) {
            hadTight = true;
            if (s.winner === p.side) p.tightWon++;
            else p.tightLost++;
          }
        }
        if (hadTight) p.tightGames.push(g.index);

        // Ranking upset check (in VTTL ladder steps: 1 step = e.g. C2->C4 or C6->D0).
        if (won && opp) {
          const myStep = rankStep(p.person.ranking);
          const oppStep = rankStep(opp.person.ranking);
          if (myStep !== null && oppStep !== null && myStep > oppStep) {
            const gap = myStep - oppStep;
            p.upsets++;
            p.upsetGap += gap;
            // "Stunt van de avond" requires beating someone at least 2 ranking steps higher.
            if (gap >= 2) {
              const cand = {
                gap,
                setsLost: oSets,
                ptDiff: pPts - oPts,
                side: p.side,
                game: g,
                winnerRank: p.person.ranking,
                loserRank: opp.person.ranking,
                score: `${pSets}–${oSets}`,
                person: p.person,
              };
              if (
                !best.upset ||
                cand.gap > best.upset.gap ||
                (cand.gap === best.upset.gap &&
                  (cand.setsLost < best.upset.setsLost || (cand.setsLost === best.upset.setsLost && cand.ptDiff > best.upset.ptDiff)))
              ) {
                best.upset = cand;
              }
            }
          }
        }
      };

      if (hp) updatePlayer(hp, ap, winner === 'home', homePts, awayPts, g.home.sets, g.away.sets);
      if (ap) updatePlayer(ap, hp, winner === 'away', awayPts, homePts, g.away.sets, g.home.sets);
    } else {
      // Credit doubles win as a tiebreaker for MVP on the winning pair.
      const winSlots = gameSlots(sheet, sys, g.index, winner);
      for (const sIdx of winSlots) {
        const slot = sys.slots[sIdx];
        if (slot?.kind === 'double') {
          const pair = (sheet[winner].doubles[slot.double] ?? '')
            .split('/')
            .map((x) => Number(x) - 1)
            .filter((i) => i >= 0);
          for (const pi of pair) {
            const p = players.get(`${winner}:${pi}`);
            if (p) p.doublesWins++;
          }
        } else if (slot?.kind === 'single') {
          const p = players.get(`${winner}:${sIdx}`);
          if (p) p.doublesWins++;
        }
      }
    }

    // 2. Comebacks (sets-based): 0-(setCount-1) reverse sweep, or trailing 1-(setCount-1) after losing set 1.
    if (isFullDist && setCount >= 3) {
      let wRun = 0;
      let lRun = 0;
      let downZero = false;
      let deficitAtZero = 0;
      let downOne = false;
      let deficitAtOne = 0;
      let wPtsSoFar = 0;
      let lPtsSoFar = 0;

      for (const s of sets) {
        const wp = winner === 'home' ? s.home : s.away;
        const lp = winner === 'home' ? s.away : s.home;
        wPtsSoFar += wp;
        lPtsSoFar += lp;
        if (s.winner === winner) wRun++;
        else lRun++;

        if (lRun === setCount - 1 && wRun === 0) {
          downZero = true;
          deficitAtZero = lPtsSoFar - wPtsSoFar;
        } else if (lRun === setCount - 1 && wRun === 1) {
          downOne = true;
          deficitAtOne = lPtsSoFar - wPtsSoFar;
        }
      }

      const lastSet = sets[sets.length - 1];
      const deciderMargin = Math.abs(lastSet.home - lastSet.away);

      if (downZero) {
        const cand = {
          deficit: deficitAtZero,
          deciderMargin,
          side: winner,
          game: g,
          fromSets: `0–${setCount - 1}`,
          score: `${winSets}–${loseSets}`,
          opp: shortWhoText(g[loser].people),
          person: singlePlayer(g, winner),
        };
        if (
          !reverseSweepBest ||
          cand.deficit > reverseSweepBest.deficit ||
          (cand.deficit === reverseSweepBest.deficit && cand.deciderMargin < reverseSweepBest.deciderMargin)
        ) {
          reverseSweepBest = cand;
        }
      } else if (downOne && (deciderMargin === 2 || deficitAtOne >= 6)) {
        const cand = {
          deficit: deficitAtOne,
          deciderMargin,
          side: winner,
          game: g,
          opp: shortWhoText(g[loser].people),
          person: singlePlayer(g, winner),
        };
        if (
          !lateComebackBest ||
          cand.deficit > lateComebackBest.deficit ||
          (cand.deficit === lateComebackBest.deficit && cand.deciderMargin < lateComebackBest.deciderMargin)
        ) {
          lateComebackBest = cand;
        }
      }
    }

    // 3. Thriller (Nagelbijter): 5-setter or deuce battle with close total points.
    const totalPts = homePts + awayPts;
    const ptDiff = Math.abs(homePts - awayPts);
    const hasDeuce = sets.some((s) => Math.max(s.home, s.away) > pc);
    if (isFullDist || (hasDeuce && ptDiff <= 4 && sets.length >= setCount + 1)) {
      const last = sets[sets.length - 1];
      const deciderTotal = last.home + last.away;
      const deciderScore = winner === 'home' ? `${last.home}–${last.away}` : `${last.away}–${last.home}`;
      const cand = {
        fullDist: isFullDist,
        ptDiff,
        totalPts,
        deciderTotal,
        winner,
        game: g,
        score: `${winSets}–${loseSets}`,
        deciderScore,
      };
      if (
        !thrillerBest ||
        Number(cand.fullDist) > Number(thrillerBest.fullDist) ||
        (cand.fullDist === thrillerBest.fullDist &&
          (cand.ptDiff < thrillerBest.ptDiff ||
            (cand.ptDiff === thrillerBest.ptDiff &&
              (cand.totalPts > thrillerBest.totalPts || (cand.totalPts === thrillerBest.totalPts && cand.deciderTotal > thrillerBest.deciderTotal)))))
      ) {
        thrillerBest = cand;
      }
    }

    // 4. Deep deuce set ("Marathonsessie", >= pc + 3, e.g. 14-12 or higher) & 11-0 bagel ("Nul op het bord").
    let bagelsForWinner = 0;
    let firstBagelSet = 0;
    for (const s of sets) {
      const hi = Math.max(s.home, s.away);
      const lo = Math.min(s.home, s.away);
      if (hi >= pc + 3) {
        const setW = s.winner;
        const setL = otherSide(setW);
        const cand = {
          winPts: hi,
          losePts: lo,
          setNo: s.index + 1,
          side: setW,
          game: g,
          opp: shortWhoText(g[setL].people),
          person: singlePlayer(g, setW),
        };
        if (!marathonSetBest || cand.winPts > marathonSetBest.winPts) {
          marathonSetBest = cand;
        }
      }
      if (lo === 0 && hi === pc) {
        if (s.winner === winner) {
          bagelsForWinner++;
          if (!firstBagelSet) firstBagelSet = s.index + 1;
        } else {
          // Even a bagel won in a lost match is noteworthy!
          const setW = s.winner;
          const setL = otherSide(setW);
          if (!bagelBest) {
            bagelBest = {
              count: 1,
              setNo: s.index + 1,
              side: setW,
              game: g,
              opp: shortWhoText(g[setL].people),
              person: singlePlayer(g, setW),
            };
          }
        }
      }
    }
    if (bagelsForWinner > 0) {
      const cand = {
        count: bagelsForWinner,
        setNo: firstBagelSet,
        side: winner,
        game: g,
        opp: shortWhoText(g[loser].people),
        person: singlePlayer(g, winner),
      };
      if (!bagelBest || cand.count > bagelBest.count) {
        bagelBest = cand;
      }
    }

    // 5. Dominant sweep ("Korte metten"): straight sets with very few points conceded.
    const dominantMax = Math.round(setCount * pc * 0.5); // e.g. <= 16 pts in 3x11
    if (loseSets === 0 && losePts <= dominantMax) {
      const cand = {
        conceded: losePts,
        side: winner,
        game: g,
        opp: shortWhoText(g[loser].people),
        person: singlePlayer(g, winner),
      };
      if (!dominantBest || cand.conceded < dominantBest.conceded) {
        dominantBest = cand;
      }
    }

    // 6. Heartbreaker ("Pechvogel"): lost the game despite scoring more total points!
    if (losePts > winPts) {
      const diff = losePts - winPts;
      const cand = {
        diff,
        wonPts: losePts,
        lostPts: winPts,
        side: loser,
        game: g,
        score: `${loseSets}–${winSets}`,
        person: singlePlayer(g, loser),
      };
      if (!heartbreakerPtsBest || cand.diff > heartbreakerPtsBest.diff) {
        heartbreakerPtsBest = cand;
      }
    }

    // 7. Scoreboard-powered awards (`sheet.boardPlay`).
    const play = sheet.boardPlay?.[g.index];
    if (play && play.points.length > 0) {
      const drama = boardDrama(play.points, play.firstServer, sys.boxes, winner);

      // Match points saved ("Negen levens")
      if (drama.matchPointsSaved >= 1) {
        const cand = {
          saved: drama.matchPointsSaved,
          side: winner,
          game: g,
          opp: shortWhoText(g[loser].people),
          person: singlePlayer(g, winner),
        };
        if (!matchPointsBest || cand.saved > matchPointsBest.saved) {
          matchPointsBest = cand;
        }
      }

      // Single-set comeback of >= 5 points deficit
      if (drama.bestSetComeback && drama.bestSetComeback.deficit >= 5) {
        const cb = drama.bestSetComeback;
        const cand = {
          deficit: cb.deficit,
          from: cb.from,
          to: cb.to,
          setNo: cb.setNo,
          side: winner,
          game: g,
          person: singlePlayer(g, winner),
        };
        if (!setComebackBest || cand.deficit > setComebackBest.deficit) {
          setComebackBest = cand;
        }
      }

      // Longest point streak ("Op dreef") — either side, >= 6 points in a row
      for (const s of ['home', 'away'] as Side[]) {
        const sIdx = s === 'home' ? 0 : 1;
        const streak = drama.stats.match[sIdx].bestStreak;
        if (streak >= 6 && (!streakBest || streak > streakBest.streak)) {
          streakBest = { streak, side: s, game: g, person: singlePlayer(g, s) };
        }
      }

      // Serve stats per singles player
      if (!g.double) {
        const hSlots = gameSlots(sheet, sys, g.index, 'home');
        const aSlots = gameSlots(sheet, sys, g.index, 'away');
        const hp = hSlots.length === 1 ? players.get(`home:${hSlots[0]}`) : undefined;
        const ap = aSlots.length === 1 ? players.get(`away:${aSlots[0]}`) : undefined;
        if (hp) {
          hp.serveWon += drama.stats.match[0].serveWon;
          hp.served += drama.stats.match[0].served;
          hp.boardGames.push(g.index);
        }
        if (ap) {
          ap.serveWon += drama.stats.match[1].serveWon;
          ap.served += drama.stats.match[1].served;
          ap.boardGames.push(g.index);
        }
      }

      // Duration ("Langste partij")
      if (play.durationMs > 0) {
        boardDurationCount++;
        if (play.durationMs >= 15 * 60 * 1000 && (!durationBest || play.durationMs > durationBest.ms)) {
          durationBest = { ms: play.durationMs, winner, game: g, score: `${winSets}–${loseSets}` };
        }
      }
    }
  }

  // ---- Per-team MVPs ----
  const mvps: Partial<Record<Side, Mvp>> = {};
  for (const side of ['home', 'away'] as Side[]) {
    const teamPlayers = [...players.values()].filter((p) => p.side === side && p.playedSingles > 0);
    if (!teamPlayers.length) continue;
    teamPlayers.sort(
      (a, b) =>
        b.realWins - a.realWins ||
        b.doublesWins - a.doublesWins ||
        b.totalWins - a.totalWins ||
        b.upsets - a.upsets ||
        b.upsetGap - a.upsetGap ||
        b.setsWon - b.setsLost - (a.setsWon - a.setsLost) ||
        b.pointsFor - b.pointsAgainst - (a.pointsFor - a.pointsAgainst) ||
        b.pointsFor - a.pointsFor,
    );
    const top = teamPlayers[0];
    const wl = `${top.totalWins}/${top.totalWins + top.totalLosses}`;
    const ptDiff = top.pointsFor - top.pointsAgainst;
    const extra =
      top.upsets > 0
        ? `${top.upsets} ${top.upsets === 1 ? 'stunt' : 'stunts'}`
        : ptDiff !== 0
          ? `${fmtSigned(ptDiff)} pt saldo`
          : `${top.setsWon}–${top.setsLost} sets`;
    mvps[side] = {
      side,
      key: top.key,
      person: top.person,
      wins: top.totalWins,
      losses: top.totalLosses,
      meta: `${wl} en ${extra}`,
      games: top.games,
    };
  }

  // ---- Team Total Points ----
  const points: TeamPoints = {
    home: teamHomePts,
    away: teamAwayPts,
    loserScoredMore:
      view.complete &&
      ((view.homeWins > view.awayWins && teamAwayPts > teamHomePts) || (view.awayWins > view.homeWins && teamHomePts > teamAwayPts)),
  };

  // ---- Curated Highlight Awards ----
  const highlights: Award[] = [];
  const allPlayers = [...players.values()].filter((p) => p.playedSingles > 0);

  // 1. Puntenmachine (most total points scored by a single player, unrelated to win/loss)
  const scorerPool = allPlayers.filter((p) => p.pointsFor > 0 && (view.complete || p.playedSingles >= 2));
  if (scorerPool.length) {
    scorerPool.sort((a, b) => b.pointsFor - a.pointsFor || b.realWins - a.realWins || b.setsWon - a.setsWon);
    const p = scorerPool[0];
    const setsPlayed = p.setsWon + p.setsLost;
    highlights.push({
      id: 'points',
      icon: 'flame',
      title: 'Puntenmachine',
      winner: p.person.full,
      detail: `${p.pointsFor} ptn in ${setsPlayed} sets (${p.totalWins}/${p.totalWins + p.totalLosses})`,
      side: p.side,
      games: p.games,
      person: p.person,
    });
  }

  // 2. Comeback van de avond (0-2 reverse sweep > big in-set board comeback > 1-2 comeback)
  if (reverseSweepBest) {
    const c = reverseSweepBest;
    highlights.push({
      id: 'comeback',
      icon: 'rotate-ccw',
      title: 'Comeback',
      winner: whoText(c.game[c.side].people),
      detail: `${c.fromSets} → ${c.score} tegen ${c.opp}`,
      side: c.side,
      games: [c.game.index],
      person: c.person,
    });
  } else if (setComebackBest) {
    const c = setComebackBest;
    highlights.push({
      id: 'comeback',
      icon: 'rotate-ccw',
      title: 'Comeback',
      winner: whoText(c.game[c.side].people),
      detail: `${c.from[0]}–${c.from[1]} → ${c.to[0]}–${c.to[1]} in set ${c.setNo}`,
      side: c.side,
      games: [c.game.index],
      person: c.person,
    });
  } else if (lateComebackBest) {
    const c = lateComebackBest;
    highlights.push({
      id: 'comeback',
      icon: 'rotate-ccw',
      title: 'Comeback',
      winner: whoText(c.game[c.side].people),
      detail: `1–${setCount - 1} → ${setCount}–${setCount - 1} tegen ${c.opp}`,
      side: c.side,
      games: [c.game.index],
      person: c.person,
    });
  }

  // 3. Negen levens (match points saved — scoreboard only)
  if (matchPointsBest) {
    const m = matchPointsBest;
    highlights.push({
      id: 'saved-mp',
      icon: 'sparkles',
      title: 'Negen levens',
      winner: whoText(m.game[m.side].people),
      detail: `${m.saved} ${m.saved === 1 ? 'matchpunt' : 'matchpunten'} gered tegen ${m.opp}`,
      side: m.side,
      games: [m.game.index],
      person: m.person,
    });
  }

  // 4. Stunt van de avond (biggest ranking upset)
  if (best.upset) {
    const u = best.upset;
    highlights.push({
      id: 'upset',
      icon: 'trending-up',
      title: 'Stunt van de avond',
      winner: whoText(u.game[u.side].people),
      detail: `${u.winnerRank} verslaat ${u.loserRank} (${u.score})`,
      side: u.side,
      games: [u.game.index],
      person: u.person,
    });
  }

  // 5. Nul op het bord (11-0 bagel)
  if (bagelBest) {
    const b = bagelBest;
    highlights.push({
      id: 'bagel',
      icon: 'zap',
      title: 'Nul op het bord',
      winner: whoText(b.game[b.side].people),
      detail: b.count > 1 ? `${b.count}× ${pc}–0 tegen ${b.opp}` : `${pc}–0 in set ${b.setNo} tegen ${b.opp}`,
      side: b.side,
      games: [b.game.index],
      person: b.person,
    });
  }

  // 6. Op dreef (longest point streak >= 6 — scoreboard only)
  if (streakBest) {
    const s = streakBest;
    highlights.push({
      id: 'streak',
      icon: 'bolt',
      title: 'Op dreef',
      winner: whoText(s.game[s.side].people),
      detail: `${s.streak} punten op rij (wed. ${s.game.pos})`,
      side: s.side,
      games: [s.game.index],
      person: s.person,
    });
  }

  // 7. Nagelbijter (closest thriller)
  if (thrillerBest) {
    const t = thrillerBest;
    const loser = otherSide(t.winner);
    highlights.push({
      id: 'thriller',
      icon: 'swords',
      title: 'Nagelbijter',
      winner: `${shortWhoText(t.game[t.winner].people)} – ${shortWhoText(t.game[loser].people)}`,
      detail: t.fullDist
        ? `${t.score} · ${t.totalPts} ptn (${t.deciderScore} in de belle)`
        : `${t.score} · ${t.totalPts} ptn (verschil ${t.ptDiff})`,
      side: null,
      games: [t.game.index],
    });
  }

  // 8. Marathonsessie (deep deuce set >= 14-12)
  if (marathonSetBest) {
    const m = marathonSetBest;
    highlights.push({
      id: 'marathon-set',
      icon: 'activity',
      title: 'Marathonsessie',
      winner: whoText(m.game[m.side].people),
      detail: `${m.winPts}–${m.losePts} in set ${m.setNo} tegen ${m.opp}`,
      side: m.side,
      games: [m.game.index],
      person: m.person,
    });
  }

  // 9. Pechvogel (lost with more total points, or lost >= 2 five-setters)
  if (heartbreakerPtsBest) {
    const h = heartbreakerPtsBest;
    highlights.push({
      id: 'hard-luck',
      icon: 'heart-crack',
      title: 'Pechvogel',
      winner: whoText(h.game[h.side].people),
      detail: `Verloor ${h.score} met ${h.wonPts}–${h.lostPts} ptn`,
      side: h.side,
      games: [h.game.index],
      person: h.person,
    });
  } else {
    const unlucky = allPlayers
      .filter((p) => p.decidersLost >= 2 && p.decidersLost > p.decidersWon)
      .sort((a, b) => b.decidersLost - a.decidersLost || a.decidersWon - b.decidersWon);
    if (unlucky.length) {
      const p = unlucky[0];
      highlights.push({
        id: 'hard-luck',
        icon: 'heart-crack',
        title: 'Pechvogel',
        winner: p.person.full,
        detail: `${p.decidersLost}× verloren in de belle`,
        side: p.side,
        games: p.deciderLossGames,
        person: p.person,
      });
    }
  }

  // 10. Stalen zenuwen (deuce / 2-point set specialist: unbeaten in 3+ tight sets, or 4+ won at >= 65%)
  const clutchPool = allPlayers
    .filter((p) => {
      const total = p.tightWon + p.tightLost;
      return (p.tightWon >= 3 && p.tightLost === 0) || (p.tightWon >= 4 && p.tightWon / total >= 0.65);
    })
    .sort((a, b) => b.tightWon - a.tightWon || b.tightWon / (b.tightWon + b.tightLost) - a.tightWon / (a.tightWon + a.tightLost));
  if (clutchPool.length) {
    const p = clutchPool[0];
    highlights.push({
      id: 'clutch',
      icon: 'shield',
      title: 'Stalen zenuwen',
      winner: p.person.full,
      detail: `Won ${p.tightWon} van ${p.tightWon + p.tightLost} sets met 2 ptn verschil`,
      side: p.side,
      games: p.tightGames,
      person: p.person,
    });
  }

  // 11. Korte metten (dominant straight-sets win, shown when no bagel already took the dominance slot)
  if (!bagelBest && dominantBest) {
    const d = dominantBest;
    highlights.push({
      id: 'dominant',
      icon: 'zap',
      title: 'Korte metten',
      winner: whoText(d.game[d.side].people),
      detail: `${setCount}–0 · slechts ${d.conceded} ptn tegen (${d.opp})`,
      side: d.side,
      games: [d.game.index],
      person: d.person,
    });
  }

  // 12. Opslagkanon (best serve win % across scoreboard games)
  const serverPool = allPlayers
    .filter((p) => p.served >= 25 && p.serveWon / p.served >= 0.6)
    .sort((a, b) => b.serveWon / b.served - a.serveWon / a.served || b.served - a.served);
  if (serverPool.length) {
    const p = serverPool[0];
    const pct = ((p.serveWon / p.served) * 100).toFixed(1).replace('.', ',');
    highlights.push({
      id: 'serve',
      icon: 'target',
      title: 'Opslagkanon',
      winner: p.person.full,
      detail: `${pct}% op eigen opslag (${p.serveWon}/${p.served})`,
      side: p.side,
      games: p.boardGames,
      person: p.person,
    });
  }

  // 13. Langste partij (longest clock duration — scoreboard only)
  if (boardDurationCount >= 3 && durationBest) {
    const d = durationBest;
    const loser = otherSide(d.winner);
    highlights.push({
      id: 'duration',
      icon: 'clock',
      title: 'Langste partij',
      winner: `${shortWhoText(d.game[d.winner].people)} – ${shortWhoText(d.game[loser].people)}`,
      detail: `${clock(d.ms)} (wed. ${d.game.pos} · ${d.score})`,
      side: null,
      games: [d.game.index],
    });
  }

  return {
    provisional: !view.complete,
    mvps,
    points,
    highlights,
  };
}
