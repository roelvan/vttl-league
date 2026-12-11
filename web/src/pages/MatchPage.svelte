<script lang="ts">
  import Loading from '../components/Loading.svelte';
  import ScoreHeader from '../components/match/ScoreHeader.svelte';
  import TableCard from '../components/match/TableCard.svelte';
  import MatchOrder from '../components/match/MatchOrder.svelte';
  import PlayersTally from '../components/match/PlayersTally.svelte';
  import MatchAwards, { type AwardSelection } from '../components/match/MatchAwards.svelte';
  import PlayerPopover, { whoOf } from '../components/match/PlayerPopover.svelte';
  import MatchDetails from '../components/match/MatchDetails.svelte';
  import ScoreEntry from '../components/match/ScoreEntry.svelte';
  import StatsDialog from '../components/match/StatsDialog.svelte';
  import Icon from '../components/Icon.svelte';
  import { ws, change } from '../lib/workspace.svelte';
  import { liveView, tally, type GameView, type Person, type Side } from '../lib/live';
  import { isWithdrawn, shortDivision } from '../lib/night';
  import { canEdit } from '../lib/access';
  import { ownIsAway } from '../lib/viewer.svelte';
  import { warmPlayers } from '../lib/players.svelte';
  import { boardFor, liveGamesFor, playFor, sendToBoard, timeoutsUsedFor, unlinkBoard } from '../lib/boards.svelte';
  import { link } from '../lib/router.svelte';
  import { urls, type MenuAction } from '../lib/nav';
  import type { MatchRow } from '../lib/types';

  let {
    matchId,
    row,
    onaction,
    canPrint,
  }: { matchId: string; row: MatchRow | null; onaction: (a: MenuAction) => void; canPrint: boolean } = $props();

  const sheet = $derived(ws.entries[matchId]?.view);
  const view = $derived.by(() => {
    if (!sheet) return null;
    try {
      return liveView(sheet);
    } catch {
      return null;
    }
  });
  /** The own club plays away: its side comes first and has the home colour. */
  const flip = $derived(!!sheet && ownIsAway(sheet.home.clubId, sheet.away.clubId));
  const editable = $derived(canEdit(sheet) && (row?.isHome ?? true));

  /** The VTTL numbers of the line-up, as text: the server gets these players ready for the player widget. */
  const lineup = $derived(
    sheet
      ? [...sheet.home.players, ...sheet.away.players]
          .map((p) => Number(p?.computerNumber))
          .filter((n) => Number.isInteger(n) && n > 0)
          .join(',')
      : '',
  );
  $effect(() => {
    if (lineup) warmPlayers(lineup.split(',').map(Number));
  });

  /** The team score that VTTL has, from the match list: known before the results come in. */
  const vttlScore = $derived.by((): [number, number] | null => {
    const s = /^\s*(\d+)\s*-\s*(\d+)/.exec(row?.score ?? '');
    return s && (s[1] !== '0' || s[2] !== '0') ? [Number(s[1]), Number(s[2])] : null;
  });
  /** Algemeen forfait (AF): one of the teams withdrew from the division. */
  const withdrawn = $derived(
    row && isWithdrawn(row)
      ? { home: !!row.isHomeWithdrawn || (!!row.isHomeForfeited && !row.isAwayForfeited), away: !!row.isAwayWithdrawn || (!!row.isAwayForfeited && !row.isHomeForfeited) }
      : null,
  );
  const forfeit = $derived(!withdrawn && !!sheet && (sheet.home.forfeit || sheet.away.forfeit));
  /**
   * VTTL has results, but they are not in the match yet (first visit on this device): show the
   * known score and a skeleton, not an empty match that changes a moment later.
   */
  const pending = $derived(!withdrawn && !!ws.loading[matchId] && !!view && !view.started && !!vttlScore);

  let entry = $state<number | null>(null);
  const entryGame = $derived(entry !== null && view ? view.games[entry] : null);
  const tableOf = (g: GameView) => (g.table !== null && view ? view.tables[g.table] : null);
  const boards = $derived(view ? view.tables.map((t) => (t.device ? boardFor(matchId, t.device, view.sys.boxes) : null)) : []);
  const liveGames = $derived(view ? liveGamesFor(matchId, view) : {});
  const timeoutsUsed = $derived(sheet && view ? timeoutsUsedFor(matchId, sheet, view) : {});

  /** Key of the row that a click keeps on in the Spelers card: only its games are shown. */
  let pinned = $state<string | null>(null);
  /** Key of the row under the pointer: its games stand out, the others are dimmed. */
  let hovered = $state<string | null>(null);
  /** Award or MVP clicked / hovered in the Hoogtepunten card. */
  let awardPinned = $state<AwardSelection | null>(null);
  let awardHovered = $state<AwardSelection | null>(null);
  function gamesOf(keys: string[]): Set<number> | null {
    if (!keys.length || !sheet || !view) return null;
    const rows = [...tally(sheet, view, 'home'), ...tally(sheet, view, 'away')].filter((r) => keys.includes(r.key));
    return new Set(rows.flatMap((r) => r.games));
  }
  const only = $derived(pinned ? gamesOf([pinned]) : awardPinned ? new Set(awardPinned.games) : null);
  const focus = $derived(hovered ? gamesOf([hovered]) : awardHovered ? new Set(awardHovered.games) : null);
  /** The decided games of the row or award under the pointer: won or lost by its side. */
  const marks = $derived.by(() => {
    if (!focus || !view) return null;
    const side = hovered ? (hovered.startsWith('home') ? 'h' : 'a') : awardHovered?.side ? (awardHovered.side === 'home' ? 'h' : 'a') : null;
    if (!side) return null;
    const m: Record<number, 'w' | 'l'> = {};
    for (const g of view.games) if (focus.has(g.index) && g.winner) m[g.index] = g.winner === side ? 'w' : 'l';
    return m;
  });
  function pickAward(sel: AwardSelection | null) {
    awardPinned = sel;
    if (sel) pinned = null;
  }
  $effect(() => {
    if (pinned) awardPinned = null;
  });
  $effect(() => {
    void matchId;
    pinned = null;
    hovered = null;
    awardPinned = null;
    awardHovered = null;
  });

  /** The player widget: one for the page, opened from the Spelers card and from the game tiles. */
  let info: ReturnType<typeof PlayerPopover> | undefined = $state();
  function showInfo(at: HTMLElement, p: Person, side: Side) {
    if (!sheet || !p.id) return;
    info?.show(at, whoOf(p, side, sheet[side].name, flip));
  }

  /** The game whose scoreboard statistics are open. */
  let stats = $state<number | null>(null);
  const statsGame = $derived(stats !== null && view ? view.games[stats] : null);
  const statsPlay = $derived(stats !== null && sheet && view ? playFor(matchId, sheet, view, stats) : null);
  const hasPlay = (g: GameView) => !!(sheet && view && playFor(matchId, sheet, view, g.index));

  function boardBusy(g: GameView) {
    const t = tableOf(g);
    const b = t ? boards[t.index] : null;
    return !!b && b.linkedGame === g.index && g.state !== 'final';
  }
</script>

<PlayerPopover bind:this={info} />

{#if !sheet || !view}
  <div class="card empty">
    {#if !sheet}<Loading label="Wedstrijd laden" />{:else}<p>Dit matchsysteem kent de app niet ({sheet.matchSystemId}).</p>{/if}
  </div>
{:else}
  {#if sheet.vttlLocked}
    <div class="banner fit"><Icon name="lock" />VTTL heeft deze uitslag gevalideerd. Aanpassingen niet meer mogelijk.</div>
  {/if}

  <ScoreHeader {sheet} {view} {flip} {withdrawn} score={pending ? vttlScore : null} week={row?.week ?? ''} division={row?.divisionName ? shortDivision(row.divisionName) : sheet.series}
    divisionHref={row?.divisionId ? urls.division(row.divisionId, row.week) : ''} />

  {#if withdrawn}
    <div class="card empty">
      <p>Algemeen forfait — deze wedstrijd telt niet mee in de uitslag.</p>
    </div>
  {:else if forfeit}
    <div class="match-grid">
      <div class="match-main">
        <div class="card empty">
          <p>Forfait — geen individuele wedstrijden gespeeld.</p>
        </div>
      </div>
      <div class="match-aside">
        <MatchDetails {sheet} {view} onaction={canPrint ? onaction : undefined} canUpload={editable} division={row?.divisionName ?? ''} />
        {#if editable}
          <a class="card prep" href={urls.lineup(matchId)} onclick={link}>
            <span><span class="t">Opstelling en scoreborden</span><p>Forfait wijzigen of ongedaan maken.</p></span>
            <span class="spacer"></span>
            <Icon name="chevron" />
          </a>
        {/if}
      </div>
    </div>
  {:else}
  <div class="match-grid">
    <div class="match-main">
      {#if pending}
        <!-- The results are on their way: no tables or line-up card that go away again. -->
      {:else if editable && !view.started}
        <a class="card prep" href={urls.lineup(matchId)} onclick={link}>
          <span class="t">Opstelling en scoreborden</span>
          <span class="spacer"></span>
          <Icon name="chevron" />
        </a>
      {:else if !view.complete}
        <section class="tables" aria-label="Tafels in gebruik">
          {#each view.tables as t (t.index)}
            <TableCard
              table={t}
              boxes={view.sys.boxes}
              sys={view.sys}
              {editable}
              {flip}
              board={boards[t.index]}
              onenter={(g) => (entry = g.index)}
              onsend={(g) => sendToBoard(matchId, sheet, t, g)}
              onunlink={t.device ? () => unlinkBoard(t.device!) : undefined}
              onstats={(g) => (stats = g.index)}
              oninfo={showInfo}
              onsets={(g, sets) => change(matchId, [{ p: ['results', g.index], v: sets }])}
            />
          {/each}
        </section>
      {/if}

      <MatchOrder {view} {flip} loading={pending} live={liveGames} {timeoutsUsed} {only} {focus} {marks} onclearfocus={() => ((pinned = null), (awardPinned = null))} onopen={(g) => (entry = g.index)} oninfo={showInfo} />
    </div>

    <div class="match-aside">
      <PlayersTally {sheet} {view} {flip} loading={pending} bind:pinned onhover={(r) => (hovered = r?.key ?? null)} oninfo={showInfo} />
      <MatchAwards {sheet} {view} {flip} pinnedId={awardPinned?.id ?? null} onpick={pickAward} onhover={(a) => (awardHovered = a)} oninfo={showInfo} />
      <MatchDetails {sheet} {view} onaction={canPrint ? onaction : undefined} canUpload={editable} division={row?.divisionName ?? ''} />
      {#if editable}
        <a class="card prep" href={urls.lineup(matchId)} onclick={link}>
          <span><span class="t">Opstelling en scoreborden</span><p>{view.started ? 'Wijzigen kan nog, met een waarschuwing.' : 'Vul in voor wedstrijd 1.'}</p></span>
          <span class="spacer"></span>
          <Icon name="chevron" />
        </a>
      {/if}
    </div>
  </div>
  {/if}

  {#if entryGame}
    <ScoreEntry
      id={matchId}
      {sheet}
      game={entryGame}
      {editable}
      {flip}
      tableNo={tableOf(entryGame)?.no ?? null}
      boardBusy={boardBusy(entryGame)}
      onunlink={editable && boardBusy(entryGame) && tableOf(entryGame)?.device ? () => unlinkBoard(tableOf(entryGame)!.device!) : undefined}
      onclose={() => (entry = null)}
      onstats={hasPlay(entryGame) ? () => ((stats = entryGame.index), (entry = null)) : undefined}
    />
  {/if}

  {#if statsGame && statsPlay}
    <StatsDialog game={statsGame} play={statsPlay} bestOf={view.sys.boxes} tableNo={tableOf(statsGame)?.no ?? null} onclose={() => (stats = null)} />
  {/if}
{/if}
