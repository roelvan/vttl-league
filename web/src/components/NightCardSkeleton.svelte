<script lang="ts">
  // Skeleton of a club night / division match card: exact height of NightCardView so switching
  // weeks causes zero layout shift while the week's matches and line-ups load.
  import LineupDuels from './LineupDuels.svelte';

  let {
    segments = 0,
    lineupRows = 0,
    variant = 0,
  }: {
    /** Number of game segments in the mini bar (0 hides the bar). */
    segments?: number;
    /** Expected rows per side in LineupDuels (0 hides the line-up, e.g. future weeks). */
    lineupRows?: number;
    /** Varies placeholder bar widths across cards in the same list. */
    variant?: number;
  } = $props();

  const TOP_W = [64, 72, 68, 76, 66, 70];
  const HOME_W = [58, 66, 52, 64, 60, 55];
  const AWAY_W = [50, 56, 62, 48, 54, 60];
</script>

<div class="tm skel" aria-hidden="true">
  <div class="tm-top">
    <span class="sk sk-text" style="width: {TOP_W[variant % TOP_W.length]}px"></span>
    <span class="spacer"></span>
    <span class="chip sk-chip"></span>
  </div>
  <div class="tm-mid">
    <span class="tn"><span class="sk sk-tn" style="width: {HOME_W[variant % HOME_W.length]}%"></span></span>
    <span class="ts"><span class="sk sk-ts"></span></span>
    <span class="tn"><span class="sk sk-tn" style="width: {AWAY_W[variant % AWAY_W.length]}%"></span></span>
    <span class="ts"><span class="sk sk-ts"></span></span>
  </div>
  {#if segments > 0}
    <div class="mini" style="grid-template-columns: repeat({segments}, 1fr)">
      {#each { length: segments } as _, i (i)}<i class="sk-seg"></i>{/each}
    </div>
  {/if}
  {#if lineupRows > 0}
    <LineupDuels loading rows={lineupRows} />
  {/if}
  <div class="tm-top">
    <span class="sk sk-text" style="width: 108px"></span>
  </div>
</div>
