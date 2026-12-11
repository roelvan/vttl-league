<script lang="ts">
  // The "wedstrijdblad" of competitie.vttl.be (TabT), A4 portrait. All positions and sizes are in
  // points and come from the PDF that the site makes: boxes of 555 pt wide from x = 20 pt.
  import type { Sheet } from '../../lib/sheet/types';
  import { getSystem } from '../../lib/sheet/systems';
  import { computeScore } from '../../lib/sheet/score';
  import { pointTotals, vttlDate, vttlName, vttlPlayers, vttlSet } from '../../lib/sheet/print';
  import logo from '../../assets/vttl-sheet-logo.jpg';
  import sponsors from '../../assets/vttl-sheet-sponsors.jpg';

  let { sheet, divisionName = null }: { sheet: Sheet; divisionName?: string | null } = $props();

  const sys = $derived(getSystem(sheet.matchSystemId));
  const score = $derived(computeScore(sheet, sys));
  const points = $derived(pointTotals(sheet));
  const sets = $derived(
    score.games.reduce((t, g) => ({ home: t.home + g.result.homeSets, away: t.away + g.result.awaySets }), { home: 0, away: 0 }),
  );
  const pad = (n: number) => String(n).padStart(2, '0');
  const shown = (won: string) => won !== 'empty' && won !== 'error';
  const person = (p: { computerNumber: string; name: string }) => `${p.computerNumber} ${vttlName(p.name)}`.trim();

  const teams = $derived(
    (['home', 'away'] as const).map((side) => ({
      side,
      wins: side === 'home' ? score.homeIndividual : score.awayIndividual,
      // The column widths of the two tables differ a little in the PDF.
      cols: side === 'home' ? [22.92, 31.34, 42.75, 134.17, 16.38, 19.94] : [22.77, 31.13, 42.46, 135.07, 16.27, 19.8],
      rows: sys.slots.flatMap((slot, si) => (slot.kind === 'single' ? [{ si, nr: slot.player + 1, p: sheet[side].players[slot.player] }] : [])),
    })),
  );
  /** "*" = captain, "^" = chief referee, as on the VTTL sheet. */
  const marks = (p: { captain: boolean; computerNumber: string } | undefined) =>
    (p?.captain ? ' *' : '') + (p?.computerNumber && p.computerNumber === sheet.chiefReferee.computerNumber ? ' ^' : '');
  const today = new Date().toLocaleDateString('nl-BE', { day: '2-digit', month: '2-digit', year: 'numeric' });
</script>

<div class="page portrait vs">
  <img class="vs-logo" src={logo} alt="VTTL" />
  <div class="vs-title">{sheet.home.name} - {sheet.away.name}</div>
  <div class="vs-sub">{divisionName ?? (sheet.series ? `Afdeling ${sheet.series}` : '')}</div>

  <div class="vs-body">
    <table class="vs-grid vs-info">
      <colgroup>{#each [137.72, 83.33, 62.5, 53.82, 64.82, 64.82, 87.98] as w, i (i)}<col style="width:{w}pt" />{/each}</colgroup>
      <thead><tr><th>Wedstrijd</th><th>Datum</th><th>Beginuur</th><th>Einduur</th><th>Score</th><th>Sets</th><th>Points</th></tr></thead>
      <tbody>
        <tr>
          <td>{sheet.matchId}</td><td>{vttlDate(sheet.date)}</td><td>{sheet.startHour}</td><td>{sheet.endHour}</td>
          <td class="vs-score">{pad(score.homeWins)} - {pad(score.awayWins)}</td><td>{sets.home} - {sets.away}</td><td>{points.home} - {points.away}</td>
        </tr>
      </tbody>
    </table>

    <div class="vs-venue">Lokaal: {sheet.address.split('\n').filter(Boolean).join(' - ')}</div>

    <div class="vs-teams">
      {#each teams as t (t.side)}
        <table class="vs-grid vs-team">
          <colgroup>{#each t.cols as w, i (i)}<col style="width:{w}pt" />{/each}</colgroup>
          <thead><tr><th>N°</th><th>Index</th><th>Lidnr</th><th>Naam</th><th>Kl.</th><th>Ov.</th></tr></thead>
          <tbody>
            {#each t.rows as r (r.si)}
              <tr><td>{r.nr}</td><td>{r.p?.index ?? ''}</td><td>{r.p?.computerNumber ?? ''}</td><td>{vttlName(r.p?.name ?? '')}{marks(r.p)}</td><td>{r.p?.ranking ?? ''}</td><td>{t.wins[r.si]}</td></tr>
            {/each}
          </tbody>
        </table>
      {/each}
    </div>

    <table class="vs-grid vs-games">
      <colgroup>
        <col style="width:17.39pt" /><col style="width:143.94pt" /><col style="width:150.57pt" />
        {#each Array(sys.boxes) as _, b (b)}<col style="width:{159.08 / sys.boxes}pt" />{/each}
        <col style="width:27.27pt" /><col style="width:56.75pt" />
      </colgroup>
      <thead>
        <tr><th>Nb</th><th>Thuis</th><th>Bezoekers</th>{#each Array(sys.boxes) as _, b (b)}<th>Set {b + 1}</th>{/each}<th>Sets</th><th>Wedstrijd</th></tr>
      </thead>
      <tbody>
        {#each sys.games as g, gi (g.pos)}
          {@const row = score.games[gi]}
          <tr>
            <td>{g.pos}</td><td>{vttlPlayers(sheet, sys, gi, 'home')}</td><td>{vttlPlayers(sheet, sys, gi, 'away')}</td>
            {#each Array(sys.boxes) as _, b (b)}<td>{vttlSet(sheet.results[gi]?.[b])}</td>{/each}
            <td>{shown(row.result.won) ? `${row.result.homeSets}/${row.result.awaySets}` : ''}</td>
            <td>{row.homeTotal === null ? '' : `${row.homeTotal}-${row.awayTotal}`}</td>
          </tr>
        {/each}
      </tbody>
    </table>

    <div class="vs-section">
      <div class="vs-bar">Handtekeningen en lidnummers:</div>
      <table class="vs-grid vs-sign">
        <thead><tr><th>Kapitein thuisploeg</th><th>Kapitein bezoekers</th><th>Hoofdscheidsrechter</th></tr></thead>
        <tbody><tr><td>{person(sheet.homeCaptain)}</td><td>{person(sheet.awayCaptain)}</td><td>{person(sheet.chiefReferee)}</td></tr></tbody>
      </table>
    </div>

    <div class="vs-section vs-comment">
      <div class="vs-bar">Commentaar op de wedstrijd</div>
      <div class="vs-text">{sheet.comments}</div>
    </div>
  </div>

  <img class="vs-sponsors" src={sponsors} alt="" />
  <div class="vs-foot">Afgedrukt op {today} - Pagina 1 op 1</div>
</div>

<style>
  .vs { font-family: Helvetica, Arial, sans-serif; color: #000; background: #fff; line-height: 1; -webkit-print-color-adjust: exact; print-color-adjust: exact; }
  .vs :global(*) { box-sizing: border-box; }
  .vs-logo { position: absolute; left: 20pt; top: 30pt; width: 87.82pt; height: 42pt; }
  .vs-title { position: absolute; left: 117.82pt; top: 30pt; width: 457.18pt; height: 21pt; border: 0.57pt solid #000; background: #d2d2d2; font-size: 16pt; font-weight: 700; line-height: 20pt; text-align: center; white-space: nowrap; overflow: hidden; }
  .vs-sub { position: absolute; left: 117.82pt; top: 55.5pt; width: 457.18pt; font-size: 12pt; font-weight: 700; line-height: 14pt; text-align: center; white-space: nowrap; }
  /* From the first table to the bottom of the comment box, which takes the room that stays. */
  .vs-body { position: absolute; left: 20pt; top: 77pt; width: 555pt; height: 667.31pt; display: flex; flex-direction: column; }

  table.vs-grid { border-collapse: collapse; table-layout: fixed; flex: none; }
  table.vs-grid th, table.vs-grid td { border: 0.57pt solid #000; padding: 0; text-align: center; vertical-align: middle; white-space: nowrap; overflow: hidden; font-weight: 400; }
  table.vs-grid th { background: #b4b4b4; height: 15pt; font-size: 9pt; }
  table.vs-grid tbody tr:nth-child(even) td { background: #e6e6e6; }

  .vs-info { width: 555pt; }
  .vs-info td { height: 20pt; font-size: 12pt; }
  .vs-info td.vs-score { font-size: 16pt; }
  .vs-venue { height: 27.2pt; padding: 5pt 0 0 2.84pt; font-size: 10pt; line-height: 10pt; white-space: nowrap; overflow: hidden; flex: none; }
  .vs-teams { display: flex; justify-content: space-between; flex: none; }
  .vs-team td { height: 14pt; font-size: 9pt; }
  .vs-games { width: 555pt; margin-top: 15pt; }
  .vs-games td { height: 17pt; font-size: 10pt; }

  .vs-section { margin-top: 10.5pt; flex: none; }
  .vs-bar { height: 14pt; padding-left: 2.27pt; border: 0.57pt solid #000; border-bottom: 0; background: #c8c8c8; font-size: 9pt; font-weight: 700; line-height: 13.4pt; }
  .vs-sign { width: 555pt; }
  table.vs-sign td { height: 56pt; padding-top: 2.3pt; font-size: 8pt; vertical-align: top; background: #fff; }
  .vs-comment { flex: 1; min-height: 40pt; display: flex; flex-direction: column; }
  .vs-text { flex: 1; border: 0.57pt solid #000; border-top: 0; padding: 3pt 2.84pt; font-size: 9pt; line-height: 11pt; white-space: pre-wrap; word-break: break-word; overflow: hidden; }

  .vs-sponsors { position: absolute; left: 20pt; top: 751.81pt; width: 555pt; height: 67.69pt; }
  .vs-foot { position: absolute; left: 0; top: 827pt; width: 100%; font-size: 5pt; text-align: center; }
</style>
