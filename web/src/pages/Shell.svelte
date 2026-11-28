<script lang="ts">
  import Loading from '../components/Loading.svelte';
  import TopBar from '../components/TopBar.svelte';
  import BottomNav from '../components/BottomNav.svelte';
  import MatchTabs from '../components/MatchTabs.svelte';
  import ClubNight from '../components/ClubNight.svelte';
  import Toast from '../components/Toast.svelte';
  import Credit from '../components/Credit.svelte';
  import MatchPage from './MatchPage.svelte';
  import LineUpPage from './LineUpPage.svelte';
  import SettingsPage from './SettingsPage.svelte';
  import ClubSearch from './ClubSearch.svelte';
  import DivisionPage from './DivisionPage.svelte';
  import Dialog from '../dialogs/Dialog.svelte';
  import PrintDialog from '../dialogs/PrintDialog.svelte';
  import UploadDialog from '../dialogs/UploadDialog.svelte';
  import PrintSheet from '../components/print/PrintSheet.svelte';
  import RefereeSlips from '../components/print/RefereeSlips.svelte';
  import { route, match, navigate } from '../lib/router.svelte';
  import { matchIdFromSlug, clubPath, urls, VIA_DIVISION, type MenuAction } from '../lib/nav';
  import { data, loadCategories, loadClubs, loadMatches, loadPublicMatches } from '../lib/data.svelte';
  import { viewer, publicClub } from '../lib/viewer.svelte';
  import { ws, connect, scheduleFlush, ensureMatch, preloadDay, setCurrent, onServerEvent } from '../lib/workspace.svelte';
  import { matchesOn } from '../lib/night';
  import { onBoardMessage, loadDevices } from '../lib/boards.svelte';
  import { session } from '../lib/session.svelte';
  import { canEdit, isHomeMember } from '../lib/access';
  import { validateSheet } from '../lib/validation';
  import { shortDate, playDayIso } from '../lib/format';
  import type { PrintJob } from '../lib/sheet/print';
  import { onDestroy, tick, untrack } from 'svelte';

  // Reference data of the own club in the background; the cached copies are used meanwhile.
  if (session.me) {
    loadCategories().catch(() => {});
    loadClubs().catch(() => {});
    loadMatches().catch(() => {});
    scheduleFlush(0);
  }
  onDestroy(onServerEvent((msg) => {
    if (msg.type === 'board') onBoardMessage(msg as never);
  }));

  // ---------------------------------------------------------------- route
  // "/c/{club}/…" = the pages of a club: one URL for everyone, no login needed. A path without
  // a club (the root, an old link) goes to the own club, or to the club search without a login.
  const m = $derived.by(() => {
    const pm = /^\/c\/([^/]+)(\/.*)?$/.exec(route.path);
    const club = pm ? decodeURIComponent(pm[1]) : null;
    const p = pm ? (pm[2] ?? '/') : route.path;
    let r: Record<string, string> | null;
    const base = { division: 0, week: null as string | null };
    if (!club) {
      if (p === '/instellingen' && session.me) return { ...base, club, section: 'other' as const, id: null, day: null, rest: p };
      // "/clubs": the club search, also with a login. Any other path is an old link.
      return { ...base, club, section: 'clubs' as const, id: null, day: null, rest: p === '/clubs' ? '/' : p, pick: p === '/clubs' };
    }
    if ((r = match('/wedstrijd/:id/opstelling', p))) return { ...base, club, section: 'lineup' as const, id: matchIdFromSlug(r.id), day: null, rest: p };
    if ((r = match('/wedstrijd/:id', p))) return { ...base, club, section: 'match' as const, id: matchIdFromSlug(r.id), day: null, rest: p };
    if ((r = match('/dag/:day', p)) && /^\d{4}-\d{2}-\d{2}$/.test(r.day)) return { ...base, club, section: 'night' as const, id: null, day: r.day, rest: p };
    if ((r = match('/afdeling/:id', p) ?? match('/afdeling/:id/week/:week', p)) && /^\d+$/.test(r.id))
      return { ...base, club, section: 'division' as const, id: null, day: null, rest: p, division: Number(r.id), week: r.week ?? null };
    return { ...base, club, section: 'night' as const, id: null, day: playDayIso(), rest: p };
  });

  $effect.pre(() => {
    viewer.club = m.club;
  });
  const ownClub = $derived(session.me?.account.club ?? null);
  $effect(() => {
    if (m.section === 'clubs' && !m.pick && ownClub) navigate(clubPath(ownClub, m.rest), true);
  });
  // The club search shows the last club first.
  $effect(() => {
    if (m.club) try { localStorage.setItem('vl.lastclub', m.club); } catch {}
  });
  const pub = $derived(publicClub());
  const inMatch = $derived(m.section === 'match' || m.section === 'lineup');

  // Public: the club's match list without login. The live connection and boards follow the club.
  $effect(() => {
    const c = pub;
    if (c) untrack(() => loadPublicMatches(c)).catch((e) => (ws.message = `Laden mislukt: ${e.message}`));
  });
  $effect(() => {
    void [pub, ownClub];
    untrack(() => {
      connect();
      loadDevices().catch(() => {});
    });
  });

  const list = $derived(pub ? data.publicMatches[pub] : data.matches);
  const rows = $derived(list?.matches ?? []);
  const row = $derived(m.id ? (rows.find((x) => x.matchId === m.id) ?? null) : null);
  const sheet = $derived(m.id ? ws.entries[m.id]?.view : undefined);
  const day = $derived(m.day ?? row?.date ?? sheet?.day ?? (ws.current ? ws.entries[ws.current]?.view.day : null) ?? playDayIso());

  /** The match opened from the division page: the sidebar shows that division, not the club night. */
  const viaDivision = $derived(inMatch && route.query.get(VIA_DIVISION.key) === VIA_DIVISION.value);
  const sideDivision = $derived(viaDivision && row?.divisionId ? { id: row.divisionId, week: row.week || null } : null);

  $effect(() => {
    const id = m.id;
    if (!id) return;
    const r = row;
    const season = list?.season;
    untrack(() => {
      setCurrent(id);
      if (r && season != null) ensureMatch(r, season).catch((e) => (ws.message = `Laden mislukt: ${e.message}`));
    });
  });

  // The played matches of the day shown come onto the device in the background.
  $effect(() => {
    if (!list) return;
    const today = matchesOn(rows, day);
    const season = list.season;
    untrack(() => preloadDay(today, season));
  });

  $effect(() => {
    m.section;
    m.id;
    window.scrollTo(0, 0);
  });

  // ---------------------------------------------------------------- menu actions
  type DialogState = { kind: 'print'; what: 'sheet' | 'slips' } | { kind: 'upload' } | { kind: 'validate'; errors: string[] } | null;
  let dialog = $state<DialogState>(null);
  let printJob = $state<PrintJob | null>(null);

  const homeMatch = $derived(!publicClub() && isHomeMember(sheet) && (row?.isHome ?? true));
  const ourMatch = $derived(homeMatch && canEdit(sheet));
  // The line-up page is a form: only members of the home club get it. All others see the
  // line-up on the match page.
  $effect(() => {
    if (m.section === 'lineup' && m.id && sheet && !session.loading && !homeMatch) navigate(urls.match(m.id, viaDivision), true);
  });
  /** The page heading for screen readers; the visible headings start at h2. */
  const pageTitle = $derived(
    m.section === 'other'
      ? 'Instellingen'
      : m.section === 'clubs'
        ? 'Kies een club'
      : m.section === 'night'
        ? 'Clubavond'
      : m.section === 'division'
        ? 'Afdeling'
        : `${m.section === 'lineup' ? 'Opstelling' : 'Wedstrijd'}${sheet ? `: ${sheet.home.name} – ${sheet.away.name}` : ''}`,
  );
  $effect(() => {
    document.title = `${pageTitle} · VTTL Competitie`;
  });

  async function onaction(a: MenuAction) {
    if (a === 'share') {
      // The address is the same for everyone: a visitor without a login follows live with it.
      const url = location.href;
      try {
        await navigator.clipboard.writeText(url);
        ws.message = 'Link gekopieerd. Iedereen met de link kan live volgen, zonder aanmelden.';
      } catch {
        prompt('Kopieer de link:', url);
      }
    } else if (!sheet) return;
    else if (a === 'print') dialog = { kind: 'print', what: 'sheet' };
    else if (a === 'slips') dialog = { kind: 'print', what: 'slips' };
    else if (a === 'upload') dialog = { kind: 'upload' };
    else if (a === 'validate') dialog = { kind: 'validate', errors: validateSheet(sheet) };
  }

  async function doPrint(job: PrintJob) {
    dialog = null;
    printJob = job;
    await tick();
    // Wait for the images (the VTTL logo), else the print can open without them.
    const imgs = document.querySelectorAll<HTMLImageElement>('#print-root img');
    await Promise.all([...imgs].map((img) => img.decode().catch(() => {})));
    const page =document.getElementById('page-size') ?? document.head.appendChild(Object.assign(document.createElement('style'), { id: 'page-size' }));
    page.textContent = `@page { size: A4 ${job.what === 'sheet' ? 'landscape' : 'portrait'}; margin: 0; }`;
    addEventListener(
      'afterprint',
      () => {
        printJob = null;
      },
      { once: true },
    );
    window.print();
  }

</script>

<TopBar
  matchId={m.id}
  {day}
  clubName={m.section === 'clubs' ? '' : pub ? (data.publicMatches[pub]?.club?.name ?? pub) : (session.me?.club?.name ?? '')}
  {onaction}
  printActions={homeMatch}
  matchActions={ourMatch}
/>

<!-- The sidebar only goes with an open match: the club night itself uses the full width.
     It is the list that the match opened from: the division, or else the club night. -->
<div class="shell" class:single={!inMatch}>
  {#if sideDivision}
    <aside class="side-night" aria-label="Afdeling">
      <DivisionPage side id={sideDivision.id} week={sideDivision.week} currentId={m.id} />
    </aside>
  {:else if viaDivision && !list}
    <aside class="side-night" aria-label="Afdeling"><div class="card empty"><Loading label="Wedstrijden laden" /></div></aside>
  {:else if inMatch}
    <aside class="side-night" aria-label="Clubavond">
      <ClubNight {day} {rows} loaded={!!list} currentId={m.id} filters={false} />
    </aside>
  {/if}

  <main class="view">
    <h1 class="sr-only">{pageTitle} · VTTL Competitie</h1>
    {#if m.section === 'clubs'}
      {#if m.pick || !ownClub}<ClubSearch rest={m.rest} />{/if}
    {:else if m.section === 'night'}
      <div class="view night-wide"><ClubNight {day} {rows} loaded={!!list} wide teams={list?.teams ?? []} /></div>
    {:else if m.section === 'division'}
      <div class="view night-wide"><DivisionPage id={m.division} week={m.week} teams={list?.teams ?? []} /></div>
    {:else if m.section === 'match' && m.id}
      {#if homeMatch}<MatchTabs section="match" matchId={m.id} {viaDivision} />{/if}
      {#key m.id}<MatchPage matchId={m.id} {row} {onaction} canPrint={homeMatch} />{/key}
    {:else if m.section === 'lineup' && m.id}
      {#if homeMatch}
        <MatchTabs section="lineup" matchId={m.id} {viaDivision} />
        {#key m.id}<LineUpPage matchId={m.id} {row} />{/key}
      {:else}
        <div class="card empty"><Loading label="Wedstrijd laden" /></div>
      {/if}
    {:else}
      <SettingsPage />
    {/if}
    <Credit />
  </main>
</div>

{#if (m.section === 'match' || m.section === 'lineup') && m.id}<BottomNav section={m.section} matchId={m.id} {day} lineup={homeMatch} divisionHref={sideDivision ? urls.division(sideDivision.id, sideDivision.week) : ''} />{/if}
<Toast />

{#if dialog?.kind === 'print' && m.id}
  <PrintDialog id={m.id} what={dialog.what} onclose={() => (dialog = null)} onprint={doPrint} />
{:else if dialog?.kind === 'upload' && m.id}
  <UploadDialog id={m.id} onclose={() => (dialog = null)} />
{:else if dialog?.kind === 'validate'}
  <Dialog title="Valideren" onclose={() => (dialog = null)}>
    {#if dialog.errors.length}
      <p>De app vond deze validatiefouten:</p>
      <ul class="errors">{#each dialog.errors as e (e)}<li>{e}</li>{/each}</ul>
    {:else}
      <p class="ok">Geen validatiefouten gevonden.</p>
    {/if}
    {#snippet footer()}<button class="btn big" type="button" onclick={() => (dialog = null)}>OK</button>{/snippet}
  </Dialog>
{/if}

<div id="print-root">
  {#if printJob && ws.entries[printJob.id]}
    {#if printJob.what === 'sheet'}<PrintSheet sheet={ws.entries[printJob.id].view} />
    {:else}<RefereeSlips sheet={ws.entries[printJob.id].view} layout={printJob.layout} />{/if}
  {/if}
</div>
