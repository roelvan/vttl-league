import { describe, expect, it } from 'vitest';
import { getSystem } from './systems';
import { fromVttl } from './create';
import { applyOps } from './ops';
import { lineupOps } from './lineup';
import type { MatchRow, Member, PlayerCategory } from '../types';

const sys = getSystem(2);
const cats: PlayerCategory[] = [
  { id: 37, name: 'Seniors Heren', shortName: 'SEN', rankingCategory: 1, sex: '*', minAge: 0, maxAge: 999, isGroup: false, groupMembers: [] },
];
const row: MatchRow = {
  matchId: 'PWVLH08/122', uniqueId: 0, week: '08', date: '2026-11-14', time: '14:00',
  venue: null, homeClub: 'WVL154', homeTeam: 'Zonnebeke I', awayClub: 'WVL023', awayTeam: 'Tielt D', score: '',
  divisionId: 9541, divisionCategory: 37, isHomeForfeited: false, isAwayForfeited: false, isValidated: false, isLocked: false,
  isBye: false, isHome: true, teamLetter: 'I', divisionName: 'Afdeling 5C - Prov. West-Vl. - Heren', matchType: 2, matchSystem: null, divisionLevel: 9,
};

const member = (uniqueIndex: number, firstName: string, lastName: string, club = 'WVL154'): Member => ({
  position: uniqueIndex, uniqueIndex, rankingIndex: uniqueIndex, firstName, lastName, ranking: 'C0', status: 'A', club, gender: 'M', category: 'SEN',
});

const homeMembers = [member(101, 'jan', 'peeters'), member(102, 'piet', 'janssens'), member(103, 'joris', 'claes')];
const awayMembers = [member(201, 'korneel', 'de vos', 'WVL023')];

describe('lineupOps', () => {
  it('defaults chiefReferee to the home captain and leaves roomCommissioner empty', () => {
    let s = fromVttl(row, 27, cats);
    s = applyOps(s, lineupOps(s, sys, 'home', homeMembers, '101', 'Zonnebeke'));

    expect(s.homeCaptain).toEqual({ name: 'PEETERS Jan', computerNumber: '101', clubId: 'WVL154', clubName: 'Zonnebeke' });
    expect(s.chiefReferee).toEqual({ name: 'PEETERS Jan', computerNumber: '101', clubId: 'WVL154', clubName: 'Zonnebeke' });
    expect(s.roomCommissioner).toEqual({ name: '', computerNumber: '', clubId: '', clubName: '' });
  });

  it('updates chiefReferee immediately when the home captain changes', () => {
    let s = fromVttl(row, 27, cats);
    s = applyOps(s, lineupOps(s, sys, 'home', homeMembers, '101', 'Zonnebeke'));
    s = applyOps(s, lineupOps(s, sys, 'home', homeMembers, '102', 'Zonnebeke'));

    expect(s.homeCaptain.computerNumber).toBe('102');
    expect(s.chiefReferee).toEqual({ name: 'JANSSENS Piet', computerNumber: '102', clubId: 'WVL154', clubName: 'Zonnebeke' });
  });

  it('clears chiefReferee when the home captain is deselected or removed', () => {
    let s = fromVttl(row, 27, cats);
    s = applyOps(s, lineupOps(s, sys, 'home', homeMembers, '101', 'Zonnebeke'));
    s = applyOps(s, lineupOps(s, sys, 'home', homeMembers.slice(1), '', 'Zonnebeke'));

    expect(s.homeCaptain.computerNumber).toBe('');
    expect(s.chiefReferee.computerNumber).toBe('');
  });

  it('keeps a manually chosen non-captain chiefReferee when the home captain changes', () => {
    let s = fromVttl(row, 27, cats);
    s = applyOps(s, lineupOps(s, sys, 'home', homeMembers, '101', 'Zonnebeke'));
    s = applyOps(s, [{ p: ['chiefReferee'], v: { name: 'SMET Luc', computerNumber: '999', clubId: 'WVL154', clubName: 'Zonnebeke' } }]);
    s = applyOps(s, lineupOps(s, sys, 'home', homeMembers, '102', 'Zonnebeke'));

    expect(s.homeCaptain.computerNumber).toBe('102');
    expect(s.chiefReferee.computerNumber).toBe('999');
  });

  it('does not overwrite an explicitly cleared chiefReferee when captain did not change, but sets it on new captain selection', () => {
    let s = fromVttl(row, 27, cats);
    s = applyOps(s, lineupOps(s, sys, 'home', homeMembers.slice(0, 2), '101', 'Zonnebeke'));
    s = applyOps(s, [{ p: ['chiefReferee'], v: { name: '', computerNumber: '', clubId: '', clubName: '' } }]);

    // Adding a third player without changing the captain leaves chiefReferee cleared.
    s = applyOps(s, lineupOps(s, sys, 'home', homeMembers, '101', 'Zonnebeke'));
    expect(s.chiefReferee.computerNumber).toBe('');

    // Selecting a different home captain sets chiefReferee to the new captain.
    s = applyOps(s, lineupOps(s, sys, 'home', homeMembers, '102', 'Zonnebeke'));
    expect(s.chiefReferee.computerNumber).toBe('102');
  });

  it('never changes chiefReferee when picking the away captain', () => {
    let s = fromVttl(row, 27, cats);
    s = applyOps(s, lineupOps(s, sys, 'away', awayMembers, '201', 'Tielt'));

    expect(s.awayCaptain.computerNumber).toBe('201');
    expect(s.chiefReferee.computerNumber).toBe('');
    expect(s.roomCommissioner.computerNumber).toBe('');
  });
});
