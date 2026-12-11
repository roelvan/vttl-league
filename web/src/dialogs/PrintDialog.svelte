<script lang="ts">
  // Print the VTTL match sheet or the referee slips, with a preview.
  import Dialog from './Dialog.svelte';
  import PrintSheet from '../components/print/PrintSheet.svelte';
  import VttlSheet from '../components/print/VttlSheet.svelte';
  import RefereeSlips from '../components/print/RefereeSlips.svelte';
  import { ws, ensureSheetMembers } from '../lib/workspace.svelte';
  import { SHEET_LAYOUTS, SLIP_LAYOUTS, type PrintJob, type SheetLayout, type SlipLayout } from '../lib/sheet/print';
  import { validateSheetIssues } from '../lib/validation';

  let { id, what, divisionName = null, onclose, onprint }: { id: string; what: 'sheet' | 'slips'; divisionName?: string | null; onclose: () => void; onprint: (job: PrintJob) => void } = $props();

  const sheet = $derived(ws.entries[id]?.view);
  $effect(() => {
    if (what === 'sheet' && id) ensureSheetMembers(id).catch(() => {});
  });
  const issues = $derived(sheet && what === 'sheet' ? validateSheetIssues(sheet) : []);
  // Only an incomplete sheet (a game not played, no chief referee) asks for a confirmation.
  const errors = $derived(issues.filter((i) => i.blocking).map((i) => i.text));
  const notes = $derived(issues.filter((i) => !i.blocking).map((i) => i.text));
  let confirmErrors = $state(false);
  // Always start with one page per table.
  let layout = $state<SlipLayout>('table');

  let sheetLayout = $state<SheetLayout>('vttl');

  function go() {
    // An incomplete sheet needs a second click.
    if (errors.length && !confirmErrors) {
      confirmErrors = true;
      return;
    }
    onprint({ id, what, layout, sheetLayout });
  }
</script>

<Dialog title={what === 'sheet' ? 'Wedstrijdblad afdrukken' : 'Scheidsrechterblaadjes'} chip={sheet?.matchId} {onclose} wide>
  {#if what === 'slips'}
    <label class="field">Schikking
      <select bind:value={layout}>
        {#each SLIP_LAYOUTS as [v, l] (v)}<option value={v}>{l}</option>{/each}
      </select>
    </label>
  {/if}
  {#if what === 'sheet'}
    <label class="field">Layout
      <select bind:value={sheetLayout}>
        {#each SHEET_LAYOUTS as [v, l] (v)}<option value={v}>{l}</option>{/each}
      </select>
    </label>
  {/if}
  {#if errors.length}
    <details class="banner warn" open={confirmErrors}>
      <summary>{errors.length} validatiefout(en){confirmErrors ? ': klik opnieuw op Afdrukken om toch af te drukken' : ''}</summary>
      <ul class="errors">{#each errors as e (e)}<li>{e}</li>{/each}</ul>
    </details>
  {/if}
  {#if notes.length}
    <details class="banner">
      <summary>{notes.length} opmerking(en)</summary>
      <ul class="errors">{#each notes as e (e)}<li>{e}</li>{/each}</ul>
    </details>
  {/if}
  <div class="preview" class:portrait={what === 'slips' || sheetLayout === 'vttl'}>
    {#if sheet}
      {#if what === 'slips'}<RefereeSlips {sheet} {layout} />{:else if sheetLayout === 'vttl'}<VttlSheet {sheet} {divisionName} />{:else}<PrintSheet {sheet} />{/if}
    {/if}
  </div>
  {#snippet footer()}
    <button class="btn ghost" type="button" onclick={onclose}>Annuleren</button>
    <button class="btn" type="button" onclick={go}>{confirmErrors ? 'Toch afdrukken' : 'Afdrukken'}</button>
  {/snippet}
</Dialog>

<style>
  /* The dialog is wide: a full-width select puts its chevron far from the text. */
  .field select { width: 100%; max-width: 20rem; }
</style>
