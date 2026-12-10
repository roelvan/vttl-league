<script lang="ts">
  import Icon from '../Icon.svelte';

  // The team took its timeout: a "T" in a rounded square.
  let { size = 18 }: { size?: number } = $props();
</script>

<span class="tmo-used" role="img" aria-label="Time-out genomen" title="Time-out genomen"><Icon name="timeout-used" {size} /></span>
