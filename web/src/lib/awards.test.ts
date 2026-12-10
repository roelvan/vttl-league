import { describe, expect, it } from 'vitest';
import { custom } from './sheet/create';
import { liveView } from './live';
import { matchAwards, rankStep } from './awards';
import type { Sheet, SetScore } from './sheet/types';

function men(): Sheet {
  const s = custom(2, 1, '2026-11-07');
  s.home.name = 'Molenhoek B';
  s.away.name = 'Westrozebeke A';
  const home = [
    ['VANDENBUSSCHE Pieter', 'C2'],
    ['DEBRUYNE Jonas', 'C4'],
    ['LEMAHIEU Wout', 'C6'],
    ['VERHAEGHE Bram', 'D2'],
  ];
  home.forEach(([n, r], i) => Object.assign(s.home.players[i], { name: n, ranking: r, computerNumber: String(100 + i) }));
  const away = [
    ['OSTYN Kevin', 'C0'],
    ['CLAEYS Lander', 'C4'],
    ['VANNESTE Thomas', 'C6'],
    ['DEPREZ Sander', 'D0'],
  ];
  away.forEach(([n, r], i) => Object.assign(s.away.players[i], { name: n, ranking: r, computerNumber: String(200 + i) }));
  return s;
}

const pad = (sets: SetScore[]): SetScore[] => [...sets, ...Array.from({ length: 5 - sets.length }, () => ({ l: '', r: '' }))];
const set = (l: number, r: number): SetScore => ({ l: String(l), r: String(r) });
const sweep = (homeWon: boolean, loserPts = 6) =>
  pad(homeWon ? [set(11, loserPts), set(11, loserPts), set(11, loserPts)] : [set(loserPts, 11), set(loserPts, 11), set(loserPts, 11)]);

/** Builds a valid point sequence for a single set ending at h-a (home wins if h > a). */
function setPoints(h: number, a: number): string {
  // Alternate points up to min(h, a) or 10-10, then finish with the winner's run.
  let hp = 0;
  let ap = 0;
  let out = '';
  const winHome = h > a;
  // Reach the loser's score first while keeping winner <= loser so we don't end prematurely.
  const targetMin = Math.min(h, a);
  while (hp < targetMin || ap < targetMin) {
    if (hp <= ap && hp < targetMin) {
      out += '0';
      hp++;
    } else if (ap < targetMin) {
      out += '1';
      ap++;
    }
  }
  while (hp < h) {
    out += '0';
    hp++;
  }
  while (ap < a) {
    out += '1';
    ap++;
  }
  // Ensure the final point goes to the winner (already true since loser reached targetMin first).
  void winHome;
  return out;
}

describe('matchAwards', () => {
  it('returns null before enough games are decided or on team forfeit', () => {
    const s = men();
    expect(matchAwards(s, liveView(s))).toBeNull();

    // Only 3 games played (not enough for provisional 16-game match)
    s.results[0] = sweep(true);
    s.results[1] = sweep(false);
    s.results[2] = sweep(true);
    expect(matchAwards(s, liveView(s))).toBeNull();

    // 4th game decided -> provisional awards appear
    s.results[3] = sweep(false);
    const partial = matchAwards(s, liveView(s));
    expect(partial).not.toBeNull();
    expect(partial!.provisional).toBe(true);

    // Team forfeit -> null
    const ff = men();
    ff.away.forfeit = true;
    expect(matchAwards(ff, liveView(ff))).toBeNull();
  });

  it('picks per-team MVPs with tiebreakers and ignores WO wins when breaking ties', () => {
    const s = men();
    // Fill all 16 games: home wins 9-7.
    // Home player A (slot 0) plays games 3, 7, 11, 15. Give A 3 real wins + 1 loss.
    // Home player B (slot 1) plays games 2, 6, 10, 14. Give B 2 real wins + 1 WO win + 1 loss.
    for (let i = 0; i < 16; i++) s.results[i] = sweep(i % 2 === 0, 7);
    // Make A (slot 0: games 3, 7, 11, 15) win 3 real games (3, 7, 11) and lose 15.
    s.results[3] = sweep(true, 5);
    s.results[7] = sweep(true, 5);
    s.results[11] = sweep(true, 5);
    s.results[15] = sweep(false, 7);
    // Make B (slot 1: games 2, 6, 10, 14) win 2, 6 normally and 10 by WO, lose 14.
    s.results[2] = sweep(true, 6);
    s.results[6] = sweep(true, 6);
    s.results[10] = pad([{ l: '', r: 'WO' }]);
    s.results[14] = sweep(false, 6);
    // Make C (slot 2: games 1, 5, 9, 13) win 1, lose 3.
    s.results[1] = sweep(true, 8);
    s.results[5] = sweep(false, 8);
    s.results[9] = sweep(false, 8);
    s.results[13] = sweep(false, 8);
    // Make D (slot 3: games 0, 4, 8, 12) win 2, lose 2.
    s.results[0] = sweep(true, 8);
    s.results[4] = sweep(true, 8);
    s.results[8] = sweep(false, 8);
    s.results[12] = sweep(false, 8);

    const data = matchAwards(s, liveView(s))!;
    expect(data.provisional).toBe(false);
    // Both A and B have 3 total wins, but A has 3 real wins vs B's 2 real + 1 WO.
    expect(data.mvps.home?.person.full).toBe('Pieter Vandenbussche');
    expect(data.mvps.home?.wins).toBe(3);
    // Away: X (slot 1: games 0, 5, 11, 14), W (slot 0: 1, 4, 10, 15), Y (slot 2: 3, 6, 8, 13), Z (slot 3: 2, 7, 9, 12)
    // Z won games 9, 12 (2); Y won 8, 13 (2); X won 5, 14 (2); W won 15 (1)
    expect(data.mvps.away).toBeDefined();
  });

  it('detects reverse-sweep comeback, upset, bagel, marathon set, thriller, and heartbreaker', () => {
    const s = men();
    for (let i = 0; i < 16; i++) s.results[i] = sweep(i < 8, 6);

    // Game 0 (D [D2] vs X [C4]): D wins 3-2 after 0-2 down! Also an upset (D2 beats C4) and thriller.
    s.results[0] = pad([set(8, 11), set(9, 11), set(11, 8), set(12, 10), set(11, 9)]);
    // Game 1 (C [C6] vs W [C0]): C loses 2-3 despite scoring MORE total points (53 vs 48), and wins a 16-14 set!
    s.results[1] = pad([set(11, 1), set(9, 11), set(16, 14), set(9, 11), set(8, 11)]);
    // Game 2 (B [C4] vs Z [D0]): B wins with an 11-0 bagel!
    s.results[2] = pad([set(11, 5), set(11, 0), set(11, 4)]);
    // Game 4 (D [D2] vs W [C0]): D beats C0 — even bigger upset (D2 vs C0 > D2 vs C4)!
    s.results[4] = pad([set(11, 8), set(11, 9), set(11, 7)]);

    const data = matchAwards(s, liveView(s))!;
    const byId = Object.fromEntries(data.highlights.map((h) => [h.id, h]));

    expect(byId.comeback).toMatchObject({
      title: 'Comeback',
      winner: 'Bram Verhaeghe',
      side: 'home',
      games: [0],
    });
    expect(byId.comeback.detail).toContain('0–2 → 3–2');

    expect(byId.upset).toMatchObject({
      title: 'Stunt van de avond',
      winner: 'Bram Verhaeghe',
      side: 'home',
      games: [4],
    });
    expect(byId.upset.detail).toContain('D2 verslaat C0');

    expect(byId.bagel).toMatchObject({
      title: 'Nul op het bord',
      winner: 'Jonas Debruyne',
      side: 'home',
      games: [2],
    });
    expect(byId.bagel.detail).toContain('11–0');

    expect(byId['marathon-set']).toMatchObject({
      title: 'Marathonsessie',
      winner: 'Wout Lemahieu',
      games: [1],
    });
    expect(byId['marathon-set'].detail).toContain('16–14');

    expect(byId['hard-luck']).toMatchObject({
      title: 'Pechvogel',
      winner: 'Wout Lemahieu',
      side: 'home',
      games: [1],
    });
    expect(byId['hard-luck'].detail).toContain('53–48');

    // Puntenmachine awards highest total scorer regardless of win/loss
    expect(byId.points).toBeDefined();
    expect(byId.points.title).toBe('Puntenmachine');
  });

  it('requires at least a 2-rank gap for Stunt van de avond (including across letters)', () => {
    expect(rankStep('C4')! - rankStep('C2')!).toBe(1);
    expect(rankStep('D0')! - rankStep('C6')!).toBe(1);
    expect(rankStep('D2')! - rankStep('C6')!).toBe(2);
    expect(rankStep('NG')! - rankStep('E4')!).toBe(2);

    // Only 1-rank upsets (C4 beats C2, D0 beats C6) -> no Stunt van de avond.
    const s = custom(2, 1, '2026-11-07');
    const home = [
      ['A One', 'C2'],
      ['B Two', 'C4'],
      ['C Three', 'C6'],
      ['D Four', 'D0'],
    ];
    home.forEach(([n, r], i) => Object.assign(s.home.players[i], { name: n, ranking: r, computerNumber: String(100 + i) }));
    const away = [
      ['W One', 'C2'],
      ['X Two', 'C4'],
      ['Y Three', 'C6'],
      ['Z Four', 'D0'],
    ];
    away.forEach(([n, r], i) => Object.assign(s.away.players[i], { name: n, ranking: r, computerNumber: String(200 + i) }));

    // Initialize every game so the higher-ranked (lower slot index) player wins (no upsets).
    const baseView = liveView(s);
    for (const g of baseView.games) {
      const hStep = rankStep(g.home.people[0].ranking)!;
      const aStep = rankStep(g.away.people[0].ranking)!;
      s.results[g.index] = sweep(hStep <= aStep, 6);
    }
    // Now add two 1-rank upsets: game 8 (D [D0] beats Y [C6]) and game 10 (B [C4] beats W [C2]).
    s.results[8] = sweep(true, 6);
    s.results[10] = sweep(true, 6);

    const noStunt = matchAwards(s, liveView(s))!;
    expect(noStunt.highlights.find((h) => h.id === 'upset')).toBeUndefined();

    // Now D (D0) beats X (C4) in game 0 -> 2 rank diff -> triggers Stunt van de avond!
    s.results[0] = sweep(true, 6);
    const withStunt = matchAwards(s, liveView(s))!;
    expect(withStunt.highlights.find((h) => h.id === 'upset')).toMatchObject({
      title: 'Stunt van de avond',
      games: [0],
    });

    // And C (C6) beats W (C0? give W C0) -> wait: C (C6) vs W (C2) is 2 steps, D (D0) vs W (C2) is 3 steps!
    s.results[4] = sweep(true, 6); // D (D0) beats W (C2): 3 rank diff > 2
    const biggerStunt = matchAwards(s, liveView(s))!;
    expect(biggerStunt.highlights.find((h) => h.id === 'upset')).toMatchObject({
      games: [4],
      detail: 'D0 verslaat C2 (3–0)',
    });
  });

  it('requires strong tight-set volume for Stalen zenuwen (ignores 2/3, awards 3/3 or 4+)', () => {
    const s = men();
    for (let i = 0; i < 16; i++) s.results[i] = sweep(i % 2 === 0, 5);

    // Home D (games 0, 4, 8, 12): wins 2 of 3 two-point sets -> not enough.
    s.results[0] = pad([set(11, 9), set(11, 9), set(9, 11), set(11, 5)]);
    const tooFew = matchAwards(s, liveView(s))!;
    expect(tooFew.highlights.find((h) => h.id === 'clutch')).toBeUndefined();

    // Still only 3 of 4 (lost 1) -> not enough.
    s.results[4] = pad([set(12, 10), set(11, 5), set(11, 6)]);
    const threeOfFour = matchAwards(s, liveView(s))!;
    expect(threeOfFour.highlights.find((h) => h.id === 'clutch')).toBeUndefined();

    // Now 4 of 5 (80%) -> triggers Stalen zenuwen!
    s.results[8] = pad([set(11, 9), set(11, 4), set(11, 5)]);
    const fourOfFive = matchAwards(s, liveView(s))!;
    expect(fourOfFive.highlights.find((h) => h.id === 'clutch')).toMatchObject({
      title: 'Stalen zenuwen',
      winner: 'Bram Verhaeghe',
      detail: 'Won 4 van 5 sets met 2 ptn verschil',
    });

    // Clean 3 of 3 (unbeaten in 3 tight sets) also qualifies.
    const s2 = men();
    for (let i = 0; i < 16; i++) s2.results[i] = sweep(i % 2 === 0, 5);
    s2.results[0] = pad([set(11, 9), set(12, 10), set(11, 9)]);
    const perfectThree = matchAwards(s2, liveView(s2))!;
    expect(perfectThree.highlights.find((h) => h.id === 'clutch')).toMatchObject({
      title: 'Stalen zenuwen',
      detail: 'Won 3 van 3 sets met 2 ptn verschil',
    });
  });

  it('flags when the losing team scored more total points', () => {
    const s = men();
    // Home wins 9 games narrowly (3-2, losing 2 sets 0-11!), Away wins 7 games cleanly 3-0 (11-2)
    for (let i = 0; i < 9; i++) {
      s.results[i] = pad([set(0, 11), set(0, 11), set(11, 9), set(11, 9), set(11, 9)]);
    }
    for (let i = 9; i < 16; i++) {
      s.results[i] = sweep(false, 2);
    }
    const v = liveView(s);
    expect(v.homeWins).toBe(9);
    expect(v.awayWins).toBe(7);
    const data = matchAwards(s, v)!;
    expect(data.points.away).toBeGreaterThan(data.points.home);
    expect(data.points.loserScoredMore).toBe(true);
  });

  it('computes scoreboard-powered awards (saved match points, streak, serve %, duration)', () => {
    const s = men();
    for (let i = 0; i < 16; i++) s.results[i] = sweep(i < 8, 5);

    // Game 0: Home goes down 0-2, then wins 3-2 saving 2 match points in set 5 (down 8-10 -> 12-10).
    s.results[0] = pad([set(6, 11), set(7, 11), set(11, 7), set(11, 8), set(12, 10)]);
    const g0Pts =
      setPoints(6, 11) +
      setPoints(7, 11) +
      setPoints(11, 7) +
      setPoints(11, 8) +
      // Set 5: reach 8-10 (away has 2 match points at 8-10 and 9-10), then home wins 4 straight -> 12-10
      '010101010101010111' +
      '0000';

    // Game 2: Home dominates with an 11-point streak (11-0 set) and high serve win %
    s.results[2] = pad([set(11, 0), set(11, 3), set(11, 4)]);
    const g2Pts = '0'.repeat(11) + setPoints(11, 3) + setPoints(11, 4);

    // Game 6 (same home player B): another strong serve game
    s.results[6] = pad([set(11, 2), set(11, 3), set(11, 2)]);
    const g6Pts = setPoints(11, 2) + setPoints(11, 3) + setPoints(11, 2);

    s.boardPlay = Array.from({ length: 16 }, () => null);
    s.boardPlay[0] = { points: g0Pts, firstServer: 1, durationMs: 28 * 60 * 1000 + 15000, timeoutsUsed: [true, true] };
    s.boardPlay[2] = { points: g2Pts, firstServer: 1, durationMs: 11 * 60 * 1000, timeoutsUsed: [false, false] };
    s.boardPlay[6] = { points: g6Pts, firstServer: 2, durationMs: 12 * 60 * 1000, timeoutsUsed: [false, false] };

    const data = matchAwards(s, liveView(s))!;
    const byId = Object.fromEntries(data.highlights.map((h) => [h.id, h]));

    expect(byId['saved-mp']).toMatchObject({
      title: 'Negen levens',
      winner: 'Bram Verhaeghe',
      games: [0],
    });
    expect(byId['saved-mp'].detail).toContain('2 matchpunten gered');

    expect(byId.streak).toMatchObject({
      title: 'Op dreef',
      winner: 'Jonas Debruyne',
      games: [2],
    });
    expect(byId.streak.detail).toContain('12 punten op rij');

    expect(byId.serve).toMatchObject({
      title: 'Opslagkanon',
      winner: 'Jonas Debruyne',
    });

    expect(byId.duration).toMatchObject({
      title: 'Langste partij',
      games: [0],
    });
    expect(byId.duration.detail).toContain('28:15');
  });
});
