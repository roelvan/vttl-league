<script lang="ts">
  import Icon from './Icon.svelte';
  import { link } from '../lib/router.svelte';
  import { urls } from '../lib/nav';

  /**
   * Above an open match: the way back to the overview at the left, and the two views of the
   * match at the right. On phones the back button is the chevron only.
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

<div class="match-nav">
  <a class="match-back" href={back} onclick={link} aria-label="Overzicht"><Icon name="left" size={18} /><span class="hide-mobile">Overzicht</span></a>
  {#if tabs}
    <nav class="match-tabs" aria-label="Wedstrijd">
      <a href={urls.match(matchId, viaDivision)} onclick={link} aria-current={section === 'match' ? 'page' : undefined}><Icon name="match" size={18} />Wedstrijd</a>
      <a href={urls.lineup(matchId, viaDivision)} onclick={link} aria-current={section === 'lineup' ? 'page' : undefined}><Icon name="lineup" size={18} />Opstelling</a>
    </nav>
  {/if}
</div>
