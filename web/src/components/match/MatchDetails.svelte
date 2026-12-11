<script lang="ts">
  import VttlIcon from '../VttlIcon.svelte';
  import type { Sheet } from '../../lib/sheet/types';
  import type { LiveView } from '../../lib/live';
  import { vttlStatus, STATUS_TEXT } from '../../lib/sheet/vttl';
  import Icon from '../Icon.svelte';
  import type { MenuAction } from '../../lib/nav';
  import { deviceAlias } from '../../lib/boards.svelte';
  import { publicClub } from '../../lib/viewer.svelte';
  import { onDestroy } from 'svelte';
  import { api, type UploadLogEntry } from '../../lib/api';
  import { onServerEvent } from '../../lib/workspace.svelte';
  import { logResult } from '../../lib/uploadLog';
  import UploadLogDialog from '../../dialogs/UploadLogDialog.svelte';

  let {
    sheet,
    view,
    onaction,
    canUpload = false,
    division = '',
  }: {
    sheet: Sheet;
    view: LiveView;
    /** Set for home-club members: shows the print buttons. */
    onaction?: (a: MenuAction) => void;
    canUpload?: boolean;
    /** The VTTL name of the division, e.g. "BEKER WVL Heren - Prov. West-Vl. - Heren". */
    division?: string;
  } = $props();

  const status = $derived(sheet.isOfficial ? vttlStatus(sheet, view.sys) : null);
  const upload = $derived(sheet.upload);
  const when = (t: number) => new Date(t).toLocaleTimeString('nl-BE', { hour: '2-digit', minute: '2-digit' });
  // The VTTL log: loaded with the match for the count on the button, again after each upload.
  const logId = $derived(sheet.isOfficial && !publicClub() ? sheet.id : null);
  let log = $state<UploadLogEntry[] | null>(null);
  let logError = $state('');
  let showLog = $state(false);
  async function loadLog(id: string) {
    try {
      const l = await api.uploadLog(id);
      if (id === logId) [log, logError] = [l, ''];
    } catch (e) {
      logError = e instanceof Error ? e.message : 'Laden mislukt';
    }
  }
  $effect(() => {
    log = null;
    if (logId) loadLog(logId);
  });
  onDestroy(onServerEvent((m) => {
    if (logId && m.type === 'upload' && m.id === logId) loadLog(logId);
  }));
  const lastFailed = $derived(!!log?.length && logResult(log[0]).status === 'error');

  // The print menu: closes on a choice, on a click outside it, and on Escape.
  let printOpen = $state(false);
  let printWrap: HTMLElement | undefined = $state();
  /** The menu opens above the button when there is no room below it in the window. */
  let printUp = $state(false);
  const MENU_ROOM = 130;
  function togglePrint() {
    if (!printOpen && printWrap) printUp = window.innerHeight - printWrap.getBoundingClientRect().bottom < MENU_ROOM;
    printOpen = !printOpen;
  }
  function pick(a: MenuAction) {
    printOpen = false;
    onaction?.(a);
  }
  function onwindowclick(e: MouseEvent) {
    if (printOpen && printWrap && !printWrap.contains(e.target as Node)) printOpen = false;
  }

  const check = $derived(
    !upload || upload.dryRun ? '' : upload.confirmed === true ? ' · bevestigd door VTTL' : upload.confirmed === false ? ' · VTTL toont andere gegevens' : upload.ok ? ' · niet gecontroleerd' : '',
  );
</script>

<svelte:window onclick={onwindowclick} onkeydown={(e) => e.key === 'Escape' && (printOpen = false)} />

<section class="card" aria-label="Wedstrijdgegevens">
  <div class="card-h"><h2>Wedstrijdgegevens</h2></div>
  <div class="card-b">
    <dl class="info">
      {#if division}<dt>Competitie</dt><dd>{division}</dd>{/if}
      <dt>Zaal</dt><dd>{sheet.address.split('\n').join(', ') || '–'}</dd>
      <dt>Aanvang</dt><dd>{sheet.startHour || '–'}{sheet.endHour ? ` · einde ${sheet.endHour}` : ''}</dd>
      <dt>Tafels</dt><dd>{view.tables.map((t) => `${t.no}: ${t.device ? deviceAlias(t.device) : 'manueel'}`).join(' · ')}</dd>
      <dt>Formaat</dt><dd>{view.sys.name} · best of {view.sys.boxes}</dd>
      <dt>Hoofdscheidsrechter</dt><dd>{sheet.chiefReferee.name || '–'}</dd>
      {#if status}
        <dt>VTTL</dt>
        <dd class="with-icon">
          <VttlIcon {status} />
          <span class="muted">{STATUS_TEXT[status]}</span>
        </dd>
      {/if}
      {#if upload}
        <dt>Laatste upload</dt>
        <dd class:error={!upload.ok || upload.confirmed === false}>
          {when(upload.at)} · {upload.partial ? 'tussenstand' : 'volledig'}{upload.dryRun ? ' (proef)' : ''}{upload.ok ? '' : ' · mislukt'}{check}
        </dd>
      {/if}
    </dl>
    {#if sheet.comments}<p class="hint">{sheet.comments}</p>{/if}
    {#if onaction || logId}
      <div class="detail-actions">
        {#if onaction}
          <div class="menu-wrap" bind:this={printWrap}>
            <button class="btn ghost" type="button" aria-controls="print-menu" aria-expanded={printOpen} onclick={togglePrint}>
              <Icon name="print" size={16} />Afdrukken<Icon name="down" size={16} />
            </button>
            {#if printOpen}
              <div class="menu" class:up={printUp} id="print-menu">
                <button type="button" onclick={() => pick('slips')}><Icon name="slips" />Scheidsrechterblaadjes</button>
                <button type="button" onclick={() => pick('print')}><Icon name="sheet" />Wedstrijdblad</button>
              </div>
            {/if}
          </div>
          {#if canUpload}<button class="btn ghost" type="button" onclick={() => onaction('upload')}><Icon name="upload" size={16} />Uploaden</button>{/if}
        {/if}
        {#if logId}
          <button class="btn ghost" class:danger={lastFailed} type="button" onclick={() => (showLog = true)}>
            <Icon name={lastFailed ? 'warn' : 'info'} size={16} />VTTL-logboek{log ? ` (${log.length})` : ''}
          </button>
        {/if}
      </div>
    {/if}
  </div>
</section>

{#if showLog && logId}
  <UploadLogDialog matchId={sheet.matchId} entries={log} error={logError} onclose={() => (showLog = false)} />
{/if}
