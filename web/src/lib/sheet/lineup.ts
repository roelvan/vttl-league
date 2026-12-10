// Ops for picking the lineup and captain of one side.

import type { Member } from '../types';
import type { MatchSystem } from './systems';
import type { Op } from './ops';
import type { Person, Sheet } from './types';
import { emptyPerson, emptyPlayer } from './types';
import { titleCase } from '../format';

export const memberName = (m: Pick<Member, 'firstName' | 'lastName'>) => `${m.lastName.toUpperCase()} ${titleCase(m.firstName)}`;

/**
 * Ops that write the chosen players (in slot order) and captain for one side.
 * When the home captain changes, `chiefReferee` defaults to the home captain
 * unless a different referee was explicitly chosen.
 */
export function lineupOps(
  sheet: Sheet,
  sys: MatchSystem,
  side: 'home' | 'away',
  members: Member[],
  captain: string,
  clubName: string,
): Op[] {
  const singles = sys.slots.flatMap((s) => (s.kind === 'single' ? [s.player] : []));
  const ops: Op[] = [];
  singles.forEach((player, i) => {
    const m = members[i];
    ops.push({
      p: [side, 'players', player],
      v: m
        ? {
            name: memberName(m),
            computerNumber: String(m.uniqueIndex),
            index: String(m.rankingIndex),
            ranking: m.ranking,
            position: String(m.position),
            captain: String(m.uniqueIndex) === captain,
          }
        : emptyPlayer(),
    });
  });

  const cm = members.find((m) => String(m.uniqueIndex) === captain);
  const capPerson: Person = cm
    ? { name: memberName(cm), computerNumber: captain, clubId: sheet[side].clubId, clubName }
    : emptyPerson();

  ops.push({
    p: [side === 'home' ? 'homeCaptain' : 'awayCaptain'],
    v: capPerson,
  });

  if (side === 'home') {
    const prevCap = sheet.homeCaptain.computerNumber || sheet.home.players.find((p) => p.captain)?.computerNumber || '';
    const curRef = sheet.chiefReferee.computerNumber;
    if (capPerson.computerNumber !== prevCap && (!curRef || curRef === prevCap)) {
      ops.push({ p: ['chiefReferee'], v: { ...capPerson } });
    }
  }

  return ops;
}
