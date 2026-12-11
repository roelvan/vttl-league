<script lang="ts">
  import Icon from './Icon.svelte';
  import { link } from '../lib/router.svelte';
  import { urls } from '../lib/nav';

  /**
   * Above an open match on wide screens: the way back to the overview at the left, and the two
   * views of the match at the right. On phones the bottom bar has the same links.
   */
  let {
    section,
    matchId,
    back,
    tabs = true,
    viaDivision = false,
  }: {
    section: 'match' | 'lineup';
    matchId: string;
    /** The overview that the match opened from: the club night, or the division page. */
    back: string;
    /** False for one view only (a visitor): no tabs. */
    tabs?: boolean;
    /** Keeps the way back to the division. */
    viaDivision?: boolean;
  } = $props();
</script>

<div class="match-nav hide-mobile">
  <a class="match-back" href={back} onclick={link}><Icon name="left" size={18} />Overzicht</a>
  {#if tabs}
    <nav class="match-tabs" aria-label="Wedstrijd">
      <a href={urls.match(matchId, viaDivision)} onclick={link} aria-current={section === 'match' ? 'page' : undefined}>Wedstrijd</a>
      <a href={urls.lineup(matchId, viaDivision)} onclick={link} aria-current={section === 'lineup' ? 'page' : undefined}>Opstelling</a>
    </nav>
  {/if}
</div>
