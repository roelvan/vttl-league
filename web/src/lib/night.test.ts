import { describe, expect, it } from 'vitest';
import { divisionCode, gameCountForSystem, lineupRowCount, nightCard, placeClass, standingOf, teamCode } from './night';
import type { MatchRow, RankingEntry } from './types';

const entry = (position: number, team: string, teamClub: string): RankingEntry => ({
  position, team, teamClub, played: 0, won: 0, lost: 0, draw: 0, gamesWon: 0, gamesLost: 0, setsWon: 0, setsLost: 0, points: 0,
});

const row = (over: Partial<MatchRow> = {}): MatchRow => ({
  matchId: 'PWVLH10/021',
  uniqueId: 1,
  week: '10',
  date: '2026-12-05',
  time: '19:00',
  venue: null,
  homeClub: 'WVL067',
  homeTeam: 'Mandelhoek B',
  awayClub: 'WVL109',
  awayTeam: 'Zandvoorde F',
  score: '',
  divisionId: 1,
  divisionCategory: 37,
  isHomeForfeited: false,
  isAwayForfeited: false,
  isValidated: false,
  isLocked: false,
  isBye: false,
  isHome: true,
  teamLetter: 'B',
  divisionName: 'Afdeling 2A - Prov. West-Vl. - Heren',
  matchType: 2,
  matchSystem: 2,
  divisionLevel: 9,
  games: null,
  ...over,
});

describe('standingOf', () => {
  const ranking = [entry(1, 'T.T.C. Torhout A', 'WVL115'), entry(3, 'T.T.C. Zonnebeke A', 'WVL154'), entry(12, 'T.T.C. Zonnebeke B', 'WVL154')];

  it('finds a team by club and letter, not by name', () => {
    expect(standingOf(ranking, 'WVL154', 'Zonnebeke B')?.position).toBe(12);
    expect(standingOf(ranking, 'WVL154', 'Zonnebeke A ')?.position).toBe(3);
  });
  it('knows a club id with and without a dash', () => {
    expect(standingOf([entry(2, 'Diest A', 'Vl-B293')], 'VLB293', 'P.W. Diest A')?.position).toBe(2);
  });
  it('takes the only team of a club when the letter differs', () => {
    expect(standingOf(ranking, 'WVL115', 'Torhout')?.position).toBe(1);
  });
  it('gives nothing for an unknown team or no standings', () => {
    expect(standingOf(ranking, 'WVL154', 'Zonnebeke C')).toBeUndefined();
    expect(standingOf(ranking, 'WVL999', 'Elders A')).toBeUndefined();
    expect(standingOf(undefined, 'WVL154', 'Zonnebeke A')).toBeUndefined();
  });
});

describe('placeClass', () => {
  it('colours the first three places only', () => {
    expect([1, 2, 3, 4, 0].map(placeClass)).toEqual(['p1', 'p2', 'p3', '', '']);
  });
});

describe('nightCard forfeits', () => {
  it('scores an away forfeit ("16-0 ff") without individual segments or lineup', () => {
    const c = nightCard(row({ score: '16-0 ff', isAwayForfeited: true, isLocked: true, games: '----------------' }), undefined);
    expect(c.homeScore).toBe(16);
    expect(c.awayScore).toBe(0);
    expect(c.played).toBe(0);
    expect(c.total).toBe(0);
    expect(c.state).toBe('final');
    expect(c.forfeit).toBe(true);
    expect(c.outcome).toBe('won');
    expect(c.segments).toEqual([]);
    expect(c.lineup).toBeNull();
  });

  it('treats "0-0 (af)" / withdrawn team as algemeen forfait (like a bye)', () => {
    const c = nightCard(row({ score: '0-0 (af)', isAwayForfeited: true, isAwayWithdrawn: true, isValidated: true, games: '----------------' }), undefined);
    expect(c.state).toBe('withdrawn');
    expect(c.forfeit).toBe(false);
    expect(c.homeScore).toBeNull();
    expect(c.awayScore).toBeNull();
    expect(c.outcome).toBeNull();
    expect(c.segments).toEqual([]);
    expect(c.total).toBe(0);
    // Also works from score text alone (cached rows without isAwayWithdrawn).
    expect(nightCard(row({ score: '0-0 (af)', isAwayForfeited: true }), undefined).state).toBe('withdrawn');
  });

  it('scores a home forfeit as 0-total without segments', () => {
    const c = nightCard(row({ score: '0-16 ff', isHomeForfeited: true, isValidated: true, games: '----------------' }), undefined);
    expect(c.homeScore).toBe(0);
    expect(c.awayScore).toBe(16);
    expect(c.played).toBe(0);
    expect(c.total).toBe(0);
    expect(c.state).toBe('final');
    expect(c.forfeit).toBe(true);
    expect(c.outcome).toBe('lost');
    expect(c.segments).toEqual([]);
  });

  it('ignores all-dash games for a normal scored match', () => {
    const c = nightCard(row({ score: '10-6', isValidated: true, games: '----------------' }), undefined);
    expect(c.forfeit).toBe(false);
    expect(c.segments).toEqual([...Array(10).fill('h'), ...Array(6).fill('a')]);
  });
});

describe('teamCode', () => {
  it('gives three letters of the club name and the team letter', () => {
    expect(teamCode('Zonnebeke A')).toBe('ZON A');
    expect(teamCode('Zandvoorde AB')).toBe('ZAN AB');
  });
  it('skips the club type and punctuation', () => {
    expect(teamCode('T.T.C. Zonnebeke B')).toBe('ZON B');
    expect(teamCode('Sint-Niklase TTK C')).toBe('SIN C');
    expect(teamCode('KTTC A')).toBe('KTT A');
  });
  it('works without a team letter', () => {
    expect(teamCode('Ieper')).toBe('IEP');
    expect(teamCode('')).toBe('');
  });
});

describe('divisionCode', () => {
  it('keeps the number and the letter of the division only', () => {
    expect(divisionCode('Afdeling 5C - Prov. West-Vl. - Heren')).toBe('5C');
    expect(divisionCode('Afdeling 1 - Prov. West-Vl. - Heren')).toBe('1');
  });
  it('keeps the first part of a name without "Afdeling"', () => {
    expect(divisionCode('Super - Nationaal - Heren')).toBe('Super');
    expect(divisionCode('')).toBe('');
  });
});

describe('lineupRowCount and lineupRows', () => {
  it('counts the active single and double slots per match system', () => {
    expect(lineupRowCount(2)).toBe(4); // Interclub Heren (4 singles)
    expect(lineupRowCount(4)).toBe(4); // Interclub Dames (3 singles + 1 double)
    expect(lineupRowCount(6)).toBe(3); // Jeugd (2 singles + 1 double)
    expect(lineupRowCount(8)).toBe(3); // Super (3 base singles; optional sub excluded)
    expect(lineupRowCount(9)).toBe(3); // Beker van Vlaanderen (3 singles)
    expect(lineupRowCount(-2)).toBe(3); // Beker van de AFTT (2 singles + 1 double)
    expect(lineupRowCount(999)).toBe(0);
    expect(lineupRowCount(null)).toBe(0);
  });

  it('returns game count for known match systems', () => {
    expect(gameCountForSystem(2)).toBe(16);
    expect(gameCountForSystem(4)).toBe(10);
    expect(gameCountForSystem(6)).toBe(5);
    expect(gameCountForSystem(null)).toBe(0);
  });

  it('sets lineupRows only for played or live non-forfeit matches', () => {
    expect(nightCard(row({ score: '10-6', isValidated: true }), undefined).lineupRows).toBe(4);
    expect(nightCard(row({ score: '3-2', matchType: 6, matchSystem: 6 }), undefined).lineupRows).toBe(3);
    expect(nightCard(row({ score: '' }), undefined).lineupRows).toBe(0);
    expect(nightCard(row({ score: '16-0 ff', isAwayForfeited: true }), undefined).lineupRows).toBe(0);
    expect(nightCard(row({ isBye: true }), undefined).lineupRows).toBe(0);
    expect(nightCard(row({ score: '0-0 (af)', isAwayWithdrawn: true }), undefined).lineupRows).toBe(0);
  });
});
