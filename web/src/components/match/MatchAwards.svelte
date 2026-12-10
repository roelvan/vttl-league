<script lang="ts">
  // Match awards card ("Hoogtepunten"): per-team MVPs, team point totals, and earned highlights.
  // Hovering or clicking an MVP or award highlights/filters its game(s) in MatchOrder.
  import type { Sheet } from '../../lib/sheet/types';
  import { shortName, type LiveView, type Person, type Side } from '../../lib/live';
  import { matchAwards, type Award, type Mvp } from '../../lib/awards';
  import { tone } from '../../lib/viewer.svelte';
  import Icon from '../Icon.svelte';

  export interface AwardSelection {
    id: string;
    games: number[];
    side: Side | null;
  }

  let {
    sheet,
    view,
    flip = false,
    pinnedId = null,
    onpick,
    onhover,
    oninfo,
  }: {
    sheet: Sheet;
    view: LiveView;
    /** The own club plays away: its side comes first and has the home colour. */
    flip?: boolean;
    /** ID of the currently pinned award/MVP, if any. */
    pinnedId?: string | null;
    /** Click on an MVP or award: toggle filtering its games in MatchOrder. */
    onpick?: (sel: AwardSelection | null) => void;
    /** Pointer/focus preview of an MVP or award's games. */
    onhover?: (sel: AwardSelection | null) => void;
    /** Opens the player widget next to `at`. */
    oninfo?: (at: HTMLElement, p: Person, side: Side) => void;
  } = $props();

  const INITIAL_SHOWN = 6;
  let expanded = $state(false);
  $effect(() => {
    void sheet.id;
    expanded = false;
  });

  const data = $derived(matchAwards(sheet, view));
  const sides = $derived<Side[]>(flip ? ['away', 'home'] : ['home', 'away']);

  const clsOf = (side: Side | null) => (side ? tone(side === 'home' ? 'h' : 'a', flip) : '');

  const visibleHighlights = $derived(
    data ? (expanded ? data.highlights : data.highlights.slice(0, INITIAL_SHOWN)) : [],
  );
  const hiddenCount = $derived(data ? Math.max(0, data.highlights.length - INITIAL_SHOWN) : 0);

  const mvpSel = (m: Mvp): AwardSelection => ({ id: `mvp:${m.side}`, games: m.games, side: m.side });
  const awardSel = (a: Award): AwardSelection => ({ id: `aw:${a.id}`, games: a.games, side: a.side });

  function toggle(sel: AwardSelection) {
    onpick?.(pinnedId === sel.id ? null : sel);
  }
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && pinnedId && onpick?.(null)} />

{#if data}
  {@const leftSide = sides[0]}
  {@const rightSide = sides[1]}
  {@const leftPts = data.points[leftSide]}
  {@const rightPts = data.points[rightSide]}
  {@const totalPts = leftPts + rightPts}
  {@const leftPct = totalPts > 0 ? (leftPts / totalPts) * 100 : 50}

  <section class="card" aria-label="Hoogtepunten">
    <div class="card-h">
      <h2>Hoogtepunten</h2>
      <span class="spacer"></span>
      {#if data.provisional}
        <span class="chip">Tussenstand</span>
      {/if}
    </div>

    <div class="card-b aw-box">
      {#if data.mvps.home || data.mvps.away}
        <div class="aw-mvps">
          {#each sides as side (side)}
            {@const m = data.mvps[side]}
            {#if m}
              {@const cls = clsOf(side)}
              {@const sel = mvpSel(m)}
              <div
                class="aw-mvp {cls}"
                class:pinned={pinnedId === sel.id}
                role="presentation"
                onpointerenter={(e) => e.pointerType === 'mouse' && onhover?.(sel)}
                onpointerleave={(e) => e.pointerType === 'mouse' && onhover?.(null)}
              >
                <button
                  class="aw-pick"
                  type="button"
                  aria-pressed={pinnedId === sel.id}
                  aria-label="MVP {sheet[side].name}: {m.person.full}, {m.meta}"
                  onclick={() => toggle(sel)}
                  onfocus={(e) => e.currentTarget.matches(':focus-visible') && onhover?.(sel)}
                  onblur={() => onhover?.(null)}
                ></button>
                <div class="aw-mvp-top">
                  <span class="aw-crown {cls}"><Icon name="crown" size={13} />MVP</span>
                  <span class="aw-team">{sheet[side].name}</span>
                </div>
                <div class="aw-mvp-who">
                  {#if oninfo && m.person.id}
                    <button
                      class="rank-tag {cls}"
                      type="button"
                      aria-label="Spelerinfo {m.person.full}, {m.person.ranking || 'geen klassement'}"
                      aria-haspopup="dialog"
                      onclick={(e) => oninfo(e.currentTarget, m.person, side)}
                    >{m.person.ranking || '–'}</button>
                  {:else if m.person.ranking}
                    <span class="rank-tag {cls}">{m.person.ranking}</span>
                  {/if}
                  <span class="n" title={m.person.full}>{shortName(m.person)}</span>
                </div>
                <div class="aw-mvp-meta num">{m.meta}</div>
              </div>
            {/if}
          {/each}
        </div>
      {/if}

      {#if totalPts > 0}
        <div class="aw-pts">
          <div class="aw-pts-row">
            <span class="aw-pts-v {clsOf(leftSide)} num">{leftPts}</span>
            <span class="aw-pts-l">Punten totaal</span>
            <span class="aw-pts-v {clsOf(rightSide)} num">{rightPts}</span>
          </div>
          <div class="aw-pts-bar" aria-hidden="true">
            <i class={clsOf(leftSide)} style:width="{leftPct}%"></i>
            <i class={clsOf(rightSide)} style:width="{100 - leftPct}%"></i>
          </div>
          {#if data.points.loserScoredMore}
            <p class="aw-pts-note">De verliezer scoorde meer punten in totaal.</p>
          {/if}
        </div>
      {/if}

      {#if visibleHighlights.length}
        <ul class="aw-list">
          {#each visibleHighlights as a (a.id)}
            {@const cls = clsOf(a.side)}
            {@const sel = awardSel(a)}
            <li
              class="aw-item"
              class:pinned={pinnedId === sel.id}
              onpointerenter={(e) => e.pointerType === 'mouse' && onhover?.(sel)}
              onpointerleave={(e) => e.pointerType === 'mouse' && onhover?.(null)}
            >
              <button
                class="aw-pick"
                type="button"
                aria-pressed={pinnedId === sel.id}
                aria-label="{a.title}: {a.winner} — {a.detail}"
                onclick={() => toggle(sel)}
                onfocus={(e) => e.currentTarget.matches(':focus-visible') && onhover?.(sel)}
                onblur={() => onhover?.(null)}
              ></button>
              <span class="aw-ico {cls}" aria-hidden="true"><Icon name={a.icon} size={15} /></span>
              <span class="aw-body">
                <span class="aw-k">{a.title}</span>
                <span class="aw-w">{a.winner}</span>
                <span class="aw-d num">{a.detail}</span>
              </span>
            </li>
          {/each}
        </ul>

        {#if hiddenCount > 0}
          <button class="aw-more" type="button" onclick={() => (expanded = !expanded)}>
            {expanded ? 'Minder tonen' : `Nog ${hiddenCount} ${hiddenCount === 1 ? 'hoogtepunt' : 'hoogtepunten'} tonen`}
          </button>
        {/if}
      {/if}
    </div>
  </section>
{/if}
