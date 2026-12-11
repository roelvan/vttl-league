import { describe, expect, it } from 'vitest';
import { inWeekOf } from './format';

describe('inWeekOf', () => {
  // 2026-12-11 is a Friday: its week is Monday 7 until Sunday 13 December.
  const today = '2026-12-11';
  it('is true for each day from Monday until Sunday of the week of today', () => {
    expect(inWeekOf(today, '2026-12-07')).toBe(true);
    expect(inWeekOf(today, '2026-12-12')).toBe(true);
    expect(inWeekOf(today, '2026-12-13')).toBe(true);
  });
  it('is false for a day in another week', () => {
    expect(inWeekOf(today, '2026-12-06')).toBe(false);
    expect(inWeekOf(today, '2026-12-14')).toBe(false);
    expect(inWeekOf(today, '')).toBe(false);
  });
  it('is true for a span of days with a day in the week', () => {
    expect(inWeekOf(today, '2026-12-05', '2026-12-07')).toBe(true);
    expect(inWeekOf(today, '2026-12-01', '2026-12-06')).toBe(false);
  });
  it('starts the week of a Sunday on the Monday before it', () => {
    expect(inWeekOf('2026-12-13', '2026-12-07')).toBe(true);
    expect(inWeekOf('2026-12-13', '2026-12-14')).toBe(false);
  });
});
