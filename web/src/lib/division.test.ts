import { describe, expect, it, vi } from 'vitest';

vi.mock('./workspace.svelte', () => ({ onServerEvent: () => () => {}, watchDivision: () => {} }));

import { shouldPollDivision } from './division';
import type { DivisionView, MatchRow } from './types';

function row(over: Partial<MatchRow>): MatchRow {
  return {
    matchId: 'PWVLH06/011',
    uniqueId: 1,
    week: '06',
    date: '2026-10-31',
    time: '19:00',
    venue: null,
    homeClub: 'WVL154',
    homeTeam: 'Zonnebeke A',
    awayClub: 'WVL129',
    awayTeam: 'Opponent A',
    score: '10-6',
    divisionId: 9533,
    divisionCategory: 37,
    isHomeForfeited: false,
    isAwayForfeited: false,
    isValidated: true,
    isLocked: true,
    isBye: false,
    isHome: true,
    teamLetter: 'A',
    divisionName: 'Afdeling 1',
    matchType: 2,
    matchSystem: 2,
    divisionLevel: 7,
    ...over,
  };
}

function view(rows: MatchRow[]): DivisionView {
  return {
    season: 27,
    division: { id: 9533, name: 'Afdeling 1', category: 37, level: 7, matchType: 2 },
    week: '06',
    weeks: [],
    ranking: [],
    rows,
    matches: [],
  };
}

describe('shouldPollDivision', () => {
  it('stops polling for a past validated week', () => {
    expect(shouldPollDivision(view([row({ date: '2020-10-31', isValidated: true, isLocked: true })]))).toBe(false);
  });

  it('keeps polling if a match in a past week is not yet validated or locked', () => {
    expect(
      shouldPollDivision(
        view([
          row({ matchId: 'M/1', date: '2020-10-31', isValidated: true, isLocked: true }),
          row({ matchId: 'M/2', date: '2020-10-31', isValidated: false, isLocked: false }),
        ]),
      ),
    ).toBe(true);
  });

  it('stops polling for a strictly future week', () => {
    expect(shouldPollDivision(view([row({ date: '2099-01-10', score: '', isValidated: false, isLocked: false })]))).toBe(false);
  });

  it('keeps polling for today when unvalidated', () => {
    const d = new Date();
    const today = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
    expect(shouldPollDivision(view([row({ date: today, score: '4-2', isValidated: false, isLocked: false })]))).toBe(true);
  });
});
