<script lang="ts">
  import { untrack } from 'svelte';
  import Loading from '../components/Loading.svelte';
  import RosterPick from '../components/lineup/RosterPick.svelte';
  import Icon from '../components/Icon.svelte';
  import { ws, change } from '../lib/workspace.svelte';
  import { members as cachedMembers, loadMembers, clubName } from '../lib/data.svelte';
  import { boards, loadDevices } from '../lib/boards.svelte';
  import { canEdit } from '../lib/access';
  import { liveView } from '../lib/live';
  import { getSystem } from '../lib/sheet/systems';
  import { navigate, link } from '../lib/router.svelte';
  import { urls } from '../lib/nav';
  import { titleCase } from '../lib/format';
  import type { MatchRow, Member } from '../lib/types';
  import type { Person, TableSetup } from '../lib/sheet/types';
  import { emptyPerson, emptyPlayer } from '../lib/sheet/types';
  import type { Op } from '../lib/sheet/ops';

  let { matchId, row }: { matchId: string; row: MatchRow | null } = $props();

  const sheet = $derived(ws.entries[matchId]?.view);
  const sys = $derived(sheet ? getSystem(sheet.matchSystemId) : null);
  const view = $derived(sheet ? liveView(sheet) : null);
  const editable = $derived(canEdit(sheet) && (row?.isHome ?? true));
  const anyResult = $derived(!!view && view.games.some((g) => g.state === 'final' || g.state === 'error' || g.home.cells.some(Boolean)));

  if (!boards.loaded) loadDevices().catch(() => {});

  // ---------------------------------------------------------------- tables
  // Always two tables. Only the scoreboard per table is chosen.
  const tables = $derived<TableSetup[]>([0, 1].map((i) => ({ device: sheet?.tables?.[i]?.device ?? null })));
  /** Scoreboards used by the other matches of the club on this day. */
  const busyDevices = $derived.by(() => {
    if (!sheet) return new Map<string, string>();
    const m = new Map<string, string>();
    for (const e of Object.values(ws.entries)) {
      const o = e.view;
      if (o.id === sheet.id || o.day !== sheet.day) continue;
      for (const t of o.tables ?? []) if (t.device) m.set(t.device, o.home.name);
    }
    return m;
  });

  function setDevice(i: number, device: string | null) {
    change(matchId, [{ p: ['tables'], v: tables.map((t, j) => (j === i ? { device } : t)) }]);
  }

  // ---------------------------------------------------------------- doubles
  const doubleSlots = $derived(sys ? sys.slots.flatMap((s) => (s.kind === 'double' ? [s] : [])) : []);

  // ---------------------------------------------------------------- officials
  let homeList = $state<Member[] | undefined>(undefined);
  $effect(() => {
    if (!sheet) return;
    const club = sheet.home.clubId;
    const cat = sheet.playerCategory;
    untrack(() => {
      homeList = cachedMembers(club, cat);
      loadMembers(club, cat).then((m) => (homeList = m), () => {});
    });
  });
  const people = $derived([...(homeList ?? [])].sort((a, b) => a.lastName.localeCompare(b.lastName) || a.firstName.localeCompare(b.firstName)));
  function setPerson(field: 'chiefReferee' | 'roomCommissioner', cn: string) {
    const m = people.find((x) => String(x.uniqueIndex) === cn);
    const v: Person = m
      ? { name: `${m.lastName.toUpperCase()} ${titleCase(m.firstName)}`, computerNumber: cn, clubId: sheet!.home.clubId, clubName: clubName(sheet!.home.clubId) }
      : { name: '', computerNumber: '', clubId: '', clubName: '' };
    change(matchId, [{ p: [field], v }]);
  }
  const setField = (f: 'startHour' | 'endHour' | 'address' | 'comments', v: string) => change(matchId, [{ p: [f], v }]);

  // ---------------------------------------------------------------- start
  const playersReady = $derived(
    !!sheet && !!sys && (['home', 'away'] as const).every((s) => sheet[s].forfeit || sheet[s].players.slice(0, sys.playerCount).every((p, i) => p.computerNumber || (sys.slots.find((x) => x.kind === 'single' && x.player === i) as { optional?: boolean })?.optional)),
  );

  function start() {
    if (!sheet?.started) change(matchId, [{ p: ['started'], v: true }]);
    navigate(urls.match(matchId));
  }
  /** Something to reset: the evening has started or a player, captain or double is chosen. */
  const canReset = $derived(
    !!sheet &&
      (!!sheet.started ||
        !!sheet.homeCaptain.computerNumber ||
        !!sheet.awayCaptain.computerNumber ||
        (['home', 'away'] as const).some((s) => sheet[s].players.some((p) => p.computerNumber) || sheet[s].doubles.some(Boolean) || sheet[s].substitutes.some((x) => x !== null))),
  );

  /** Clears the players, captains and doubles of both teams, and puts the evening back before the start. */
  function reset() {
    if (!sheet || anyResult) return;
    if (!confirm('Opstelling resetten? De spelers, kapiteins en dubbels van beide ploegen worden gewist en de ontmoeting is niet meer gestart.')) return;
    const ops: Op[] = [];
    for (const side of ['home', 'away'] as const) {
      const t = sheet[side];
      ops.push({ p: [side, 'players'], v: t.players.map(() => emptyPlayer()) });
      ops.push({ p: [side, 'doubles'], v: t.doubles.map(() => '') });
      ops.push({ p: [side, 'substitutes'], v: t.substitutes.map(() => null) });
    }
    // The referee follows the home captain by default: clear it with the captain.
    const cap = sheet.homeCaptain.computerNumber;
    if (cap && sheet.chiefReferee.computerNumber === cap) ops.push({ p: ['chiefReferee'], v: emptyPerson() });
    ops.push({ p: ['homeCaptain'], v: emptyPerson() }, { p: ['awayCaptain'], v: emptyPerson() });
    ops.push({ p: ['started'], v: false });
    change(matchId, ops);
  }
  /** Hidden for now: room commissioner, start and end hour, and address. Set to true to show them again. */
  const SHOW_EXTRA_FIELDS = false;
  /** Enough rows for all lines of the text, at least 2. */
  const rowsFor = (s: string) => Math.max(2, (s ?? '').split('\n').length);
</script>

{#if !sheet || !sys || !view}
  <div class="card empty"><Loading label="Wedstrijd laden" /></div>
{:else}
  {#if !editable}
    <div class="banner"><Icon name="info" />Alleen lezen. Alleen leden van de thuisclub kunnen de opstelling wijzigen.</div>
  {:else if anyResult}
    <div class="banner warn"><Icon name="warn" />De ontmoeting is begonnen. Een wijziging verandert de spelers van de wedstrijden die al gespeeld zijn niet mee: hun uitslag blijft op dezelfde plaats.</div>
  {/if}

  <section class="card board">
    <div class="board-meta">
      <span>{view.started ? 'Ontmoeting bezig' : 'Voor wedstrijd 1'}</span><span class="dot"></span><span>{sheet.home.name} – {sheet.away.name}</span>
    </div>
    <div class="card-h"><h2>Opstelling en scoreborden</h2></div>
    <p class="hint">
      De spelers staan in de volgorde waarin je ze aanklikt. De {view.games.length} wedstrijden volgen daaruit.
    </p>
  </section>

  <div class="steps">
    <section class="card">
      <div class="card-h"><span class="step-n">1</span><h2>Scoreborden</h2></div>
      <div class="card-b">
        <div class="tables-pick">
          {#each tables as t, i (i)}
            {@const usedBy = t.device ? busyDevices.get(t.device) : undefined}
            <div class="tpick">
              <div class="row">
                <label for="tdev{i}" class="tt">Tafel {i + 1}</label>
                <select id="tdev{i}" value={t.device ?? ''} disabled={!editable} onchange={(e) => setDevice(i, e.currentTarget.value || null)}>
                  <option value="">Geen (manueel)</option>
                  {#each boards.devices as d (d.id)}
                    {@const other = tables.findIndex((x, j) => j !== i && x.device === d.id)}
                    <option value={d.id} disabled={other >= 0}>{d.alias || d.id}{other >= 0 ? ` (al op tafel ${other + 1})` : ''}{busyDevices.has(d.id) ? ` (ook bij ${busyDevices.get(d.id)})` : ''}</option>
                  {/each}
                </select>
              </div>
              {#if usedBy}<span class="chip warn">Ook in gebruik door {usedBy}</span>{/if}
            </div>
          {/each}
        </div>
        <p class="hint">
          Oneven wedstrijden spelen op tafel 1, even wedstrijden op tafel 2. Zonder scorebord vul je de scores manueel in.
          {#if !boards.devices.length}Scoreborden voeg je toe via <a href={urls.settings()} onclick={link}>Instellingen</a>.{/if}
        </p>
      </div>
    </section>

    <div class="lineup-cols">
      <RosterPick id={matchId} {sheet} {sys} side="home" step={2} {editable} />
      <RosterPick id={matchId} {sheet} {sys} side="away" step={3} {editable} />
    </div>

    {#if doubleSlots.length}
      <section class="card">
        <div class="card-h"><span class="step-n">4</span><h2>Dubbel</h2></div>
        <div class="card-b form-grid">
          {#each doubleSlots as d (d.double)}
            {#each ['home', 'away'] as const as side (side)}
              <label class="field">{sheet[side].name}
                <select value={sheet[side].doubles[d.double] ?? ''} disabled={!editable} onchange={(e) => change(matchId, [{ p: [side, 'doubles', d.double], v: e.currentTarget.value }])}>
                  <option value="">Nog niet gekozen</option>
                  {#each d.options as o (o)}
                    {@const [a, b] = o.split('/').map((x) => Number(x) - 1)}
                    <option value={o}>{o}: {sheet[side].players[a]?.name || '?'} + {sheet[side].players[b]?.name || '?'}</option>
                  {/each}
                </select>
              </label>
            {/each}
          {/each}
          <p class="hint wide">De dubbel mag je ook later kiezen, voor de dubbelwedstrijd begint.</p>
        </div>
      </section>
    {/if}

    <section class="card">
      <div class="card-h"><span class="step-n">{doubleSlots.length ? 5 : 4}</span><h2>Officials en gegevens</h2></div>
      <div class="card-b form-grid">
        <label class="field">Hoofdscheidsrechter
          <select value={sheet.chiefReferee.computerNumber} disabled={!editable} onchange={(e) => setPerson('chiefReferee', e.currentTarget.value)}>
            <option value="">Geen</option>
            {#if sheet.chiefReferee.computerNumber && !people.some((p) => String(p.uniqueIndex) === sheet.chiefReferee.computerNumber)}
              <option value={sheet.chiefReferee.computerNumber}>{sheet.chiefReferee.name}</option>
            {/if}
            {#each people as p (p.uniqueIndex)}<option value={String(p.uniqueIndex)}>{p.lastName.toUpperCase()} {titleCase(p.firstName)}</option>{/each}
          </select>
        </label>
        {#if SHOW_EXTRA_FIELDS}
        <label class="field">Zaalcommissaris
          <select value={sheet.roomCommissioner.computerNumber} disabled={!editable} onchange={(e) => setPerson('roomCommissioner', e.currentTarget.value)}>
            <option value="">Geen</option>
            {#if sheet.roomCommissioner.computerNumber && !people.some((p) => String(p.uniqueIndex) === sheet.roomCommissioner.computerNumber)}
              <option value={sheet.roomCommissioner.computerNumber}>{sheet.roomCommissioner.name}</option>
            {/if}
            {#each people as p (p.uniqueIndex)}<option value={String(p.uniqueIndex)}>{p.lastName.toUpperCase()} {titleCase(p.firstName)}</option>{/each}
          </select>
        </label>
        <label class="field">Aanvang
          <input type="time" value={sheet.startHour} disabled={!editable} onchange={(e) => setField('startHour', e.currentTarget.value)} />
        </label>
        <label class="field">Einde
          <input type="time" value={sheet.endHour} disabled={!editable} onchange={(e) => setField('endHour', e.currentTarget.value)} />
        </label>
        <label class="field wide">Zaal
          <textarea rows={rowsFor(sheet.address)} value={sheet.address} disabled={!editable} onchange={(e) => setField('address', e.currentTarget.value)}></textarea>
        </label>
        {/if}
        <label class="field wide">Opmerkingen (komen op het wedstrijdblad)
          <textarea class="comments" rows={rowsFor(sheet.comments)} value={sheet.comments} disabled={!editable} onchange={(e) => setField('comments', e.currentTarget.value)}></textarea>
        </label>
      </div>
    </section>

    <section class="card">
      <div class="card-b stack">
        {#if editable}
          {#if !playersReady}
            <p class="hint">Nog niet alle spelers zijn gekozen. Je kunt toch al starten.</p>
          {/if}
          <button class="btn big" type="button" onclick={start}>{#if view.started}Terug naar wedstrijd{:else}<Icon name="play" />Start de ontmoeting{/if}</button>
          {#if canReset && !anyResult}
            <button class="link-btn reset" type="button" onclick={reset}><Icon name="warn" size={16} />Reset opstelling</button>
          {/if}
        {:else}
          <a class="btn big ghost" href={urls.match(matchId)} onclick={link}>Terug naar wedstrijd</a>
        {/if}
      </div>
    </section>
  </div>
{/if}

<style>
  .reset { justify-self: center; display: inline-flex; align-items: center; gap: 6px; color: var(--danger); font-weight: 500; font-size: 0.9rem; }
  /* `field-sizing: content` ignores `rows`: keep room for 4 lines. */
  .comments { min-height: calc(4lh + 23px); }
</style>
