<script lang="ts">
  // Above the top bar of an open match: one row of tiny match cards. A switch picks the list:
  // the teams of the club night, or all matches of the division of the open match in its week.
  import MatchStrip from './MatchStrip.svelte';
  import Icon from './Icon.svelte';
  import { ws, loadDay } from '../lib/workspace.svelte';
  import { nightCard, matchesOn, shortDivision, divisionCode } from '../lib/night';
  import { followDivision } from '../lib/division';
  import { viewClub } from '../lib/viewer.svelte';
  import { longDate } from '../lib/format';
  import type { DivisionView, MatchRow } from '../lib/types';

  let {
    day,
    rows,
    loaded,
    row,
    currentId,
    viaDivision = false,
  }: {
    day: string;
    /** The matches of the club on screen. */
    rows: MatchRow[];
    /** False while the match list still loads: the strip then shows empty cards. */
    loaded: boolean;
    /** The open match: its division and week give the second list. */
    row: MatchRow | null;
    currentId: string | null;
    /** The match opened from the division page: the strip starts on the division. */
    viaDivision?: boolean;
  } = $props();

  type Mode = 'club' | 'division';
  const KEY = 'vl.strip';
  function last(): Mode {
    try {
      return localStorage.getItem(KEY) === 'division' ? 'division' : 'club';
    } catch {
      return 'club';
    }
  }
  let picked = $state<Mode>(last());
  $effect(() => {
    if (viaDivision) picked = 'division';
  });
  function pick(m: Mode) {
    picked = m;
    try {
      localStorage.setItem(KEY, m);
    } catch {}
  }

  const club = $derived(viewClub());
  const divisionId = $derived(row?.divisionId || null);
  const week = $derived(row?.week || null);
  /** A match without a division (or not known yet) only has the club night. */
  const mode = $derived<Mode>(divisionId ? picked : 'club');

  // A draft is only a local copy of VTTL data: the card then shows the VTTL row itself.
  const stored = (id: string) => {
    const e = ws.entries[id];
    return e && !e.draft ? e.view : undefined;
  };

  // The live records of the club for the day.
  $effect(() => {
    loadDay(day).catch(() => {});
  });
  const night = $derived(matchesOn(rows, day).map((r) => nightCard(r, stored(r.matchId))));

  // The division only loads when it is on screen.
  let view = $state<DivisionView | null>(null);
  let failed = $state(false);
  $effect(() => {
    const c = club;
    const div = divisionId;
    const w = week;
    if (!c || !div || mode !== 'division') return;
    return followDivision(c, div, w, (v, e) => {
      view = v;
      failed = !!e;
    });
  });
  const division = $derived(
    [...(view?.rows ?? [])]
      .sort((a, b) => a.date.localeCompare(b.date) || a.time.localeCompare(b.time) || a.matchId.localeCompare(b.matchId))
      // A match of the club: the stored record is the live truth.
      .map((r) => nightCard(r, r.neutral ? undefined : stored(r.matchId))),
  );
  /** On the button of the list: "Afd. 5C". A name without a number shows as it is: "Super". */
  const divisionShort = $derived.by(() => {
    const code = divisionCode(view?.division.name ?? row?.divisionName ?? '');
    return /^\d/.test(code) ? `Afd. ${code}` : code || 'Afdeling';
  });

  // The page is scrolled: content is below the strip, and the strip then gets its shadow.
  let scrollY = $state(0);

  const divisionName = $derived(shortDivision(view?.division.name ?? row?.divisionName ?? '') || 'Afdeling');
</script>

<!-- Always there with an open match, with empty cards while a list loads: the page below never moves. -->
<!-- The name of the list on screen. One tap changes to the other list. It scrolls with the cells. -->
{#snippet lead()}
  {#if divisionId}
    {@const other = mode === 'club' ? `alle wedstrijden van ${divisionName}` : 'de ploegen van de clubavond'}
    <button type="button" class="strip-swap" onclick={() => pick(mode === 'club' ? 'division' : 'club')} aria-label="{mode === 'club' ? 'Club' : divisionName}. Toon {other}" title="Toon {other}">
      <span>{mode === 'club' ? 'Club' : divisionShort}</span><Icon name="swap" size={14} />
    </button>
  {/if}
{/snippet}

<svelte:window bind:scrollY />

<div class="strips" class:scrolled={scrollY > 0}>
  {#if mode === 'division'}
    <MatchStrip {lead} viaDivision cards={division} loading={!view && !failed} message={failed ? 'De afdeling laden is mislukt.' : ''} {currentId} label="{divisionName}{week ? `, week ${week}` : ''}" />
  {:else}
    <MatchStrip {lead} letters cards={night} loading={!loaded} {currentId} label="Clubavond van {longDate(day)}" />
  {/if}
</div>
