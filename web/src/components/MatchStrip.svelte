<script lang="ts">
  import { untrack, type Snippet } from 'svelte';
  import { opens, teamCode, type NightCard } from '../lib/night';
  import { link } from '../lib/router.svelte';
  import { urls } from '../lib/nav';
  import { isPublic } from '../lib/viewer.svelte';
  import { ownLetter } from '../lib/format';

  /** One row of tiny match cards, home team first. */
  let {
    cards,
    loading = false,
    message = '',
    lead,
    currentId,
    label,
    viaDivision = false,
    letters = false,
  }: {
    cards: NightCard[];
    /** No cards yet: empty cards of the same size keep the place. */
    loading?: boolean;
    /** In the place of the cards: why there are none. */
    message?: string;
    /** Before the cells, and it scrolls with them: the button that changes the list. */
    lead?: Snippet;
    currentId: string | null;
    /** The list of the cards, for screen readers: the club night or the division. */
    label: string;
    /** The cards are of a division: the match that a card opens goes back to that division. */
    viaDivision?: boolean;
    /** The club night: each card starts with the letter of the own team in a rounded square. */
    letters?: boolean;
  } = $props();

  const outcomeText = { won: 'gewonnen', lost: 'verloren', draw: 'gelijk' } as const;
  const items = $derived(
    cards.map((c) => {
      const r = c.row;
      const bye = c.state === 'bye';
      const done = c.state === 'final';
      const played = c.state === 'live' || done;
      const h = c.homeScore ?? 0;
      const a = c.awayScore ?? 0;
      const ownHome = !c.neutral && c.isHome;
      const ownAway = !c.neutral && !c.isHome;
      // A bye has one team only: the place of the other team says "vrij".
      const home = bye && ownAway ? 'vrij' : teamCode(r.homeTeam);
      const away = bye && ownHome ? 'vrij' : teamCode(r.awayTeam);
      const status = c.forfeit ? `forfait${c.outcome ? `, ${outcomeText[c.outcome]}` : ''}` : c.state === 'live' ? 'bezig' : c.outcome ? outcomeText[c.outcome] : done ? 'einde' : bye ? 'vrij' : c.state === 'withdrawn' ? 'algemeen forfait' : r.time;
      return {
        id: r.matchId,
        letter: letters && !c.neutral ? ownLetter({ ...r, isHome: c.isHome }) : '',
        live: c.state === 'live',
        // The status line at the bottom of the card. A match of two other clubs has no outcome.
        outcome: c.state === 'live' ? null : c.outcome,
        neutral: c.neutral,
        // A match of two other clubs opens on the pages of the home club: that club has the live data.
        href: bye || !opens(c, isPublic()) ? '' : c.neutral ? urls.matchAt(r.homeClub, r.matchId, viaDivision) : urls.match(r.matchId, viaDivision),
        home,
        away,
        ownHome,
        ownAway,
        h,
        a,
        homeLost: done && h < a,
        awayLost: done && a < h,
        soon: c.state === 'soon',
        // In the place of the score: general forfeit (AF) or team forfeit (FF). A bye has neither.
        note: c.state === 'withdrawn' ? 'AF' : c.forfeit ? 'FF' : '',
        scores: !bye && c.state !== 'withdrawn' && !c.forfeit,
        label: bye && !c.neutral
          ? `${ownHome ? r.homeTeam : r.awayTeam}: vrij`
          : `${r.homeTeam} tegen ${r.awayTeam}${played && !c.forfeit ? `, ${h}–${a}` : ''}${status ? `, ${status}` : ''}`,
      };
    }),
  );

  // A new list or a new open match: the strip goes to its start, or to the open match when that is off screen.
  let nav: HTMLElement | undefined = $state();
  $effect(() => {
    void [currentId, items];
    const el = nav?.querySelector<HTMLElement>('.current');
    if (nav) {
      // The strip starts at its first card. It only moves when the open match is not fully on screen.
      const hidden = !!el && el.offsetLeft + el.offsetWidth > nav.clientWidth;
      nav.scrollLeft = hidden ? el.offsetLeft - (nav.clientWidth - el.offsetWidth) / 2 : 0;
    }
    // Not tracked: a new fade must not move the strip back to the open match.
    untrack(measure);
  });

  // The cards fade out at a side where the strip has more cards.
  let more = $state({ left: false, right: false });
  function measure() {
    if (!nav) return;
    const left = nav.scrollLeft > 1;
    const right = nav.scrollLeft + nav.clientWidth < nav.scrollWidth - 1;
    if (left !== more.left || right !== more.right) more = { left, right };
  }
  $effect(() => {
    if (!nav) return;
    const ro = new ResizeObserver(measure);
    ro.observe(nav);
    return () => ro.disconnect();
  });
</script>

{#snippet body(m: (typeof items)[number])}
  {#if m.letter}<span class="ms-letter" aria-hidden="true">{m.letter}</span>{/if}
  <span class="ms-col"><span class:own={m.ownHome}>{m.home}</span><span class:own={m.ownAway}>{m.away}</span></span>
  {#if m.scores}
    <span class="ms-col ms-score"><span class:lo={m.homeLost}>{m.h}</span><span class:lo={m.awayLost}>{m.a}</span></span>
  {:else if m.note}
    <span class="ms-note">{m.note}</span>
  {/if}
{/snippet}

<nav class="strip" class:more-left={more.left} class:more-right={more.right} onscroll={measure} aria-busy={loading} aria-label={label} bind:this={nav}>
  {@render lead?.()}
  <div class="ms-row">
  {#each items as m (m.id)}
    {@const current = m.id === currentId}
    {#if m.href}
      <a class="ms" class:live={m.live} class:won={m.outcome === 'won'} class:lost={m.outcome === 'lost'} class:draw={m.outcome === 'draw'} class:soon={m.soon} class:neutral={m.neutral} class:current href={m.href} onclick={link} aria-current={current ? 'page' : undefined} aria-label={m.label} title={m.label}>{@render body(m)}</a>
    {:else}
      <div class="ms" class:live={m.live} class:won={m.outcome === 'won'} class:lost={m.outcome === 'lost'} class:draw={m.outcome === 'draw'} class:soon={m.soon} class:neutral={m.neutral} class:current title={m.label}>{@render body(m)}</div>
    {/if}
  {:else}
    {#if loading}{#each { length: 6 } as _, i (i)}<div class="ms sk" aria-hidden="true"></div>{/each}
    {:else if message}<p class="strip-msg">{message}</p>{/if}
  {/each}
  </div>
</nav>
