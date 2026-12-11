<script lang="ts">
  import Icon from './Icon.svelte';
  import { link, navigate, route } from '../lib/router.svelte';
  import { urls, clubPath, loginUrl, type MenuAction } from '../lib/nav';
  import { settings, toggleTheme } from '../lib/settings.svelte';
  import { session, logout } from '../lib/session.svelte';
  import { ws, pendingCount } from '../lib/workspace.svelte';
  import { publicClub, viewClub } from '../lib/viewer.svelte';
  import VttlLogo from './VttlLogo.svelte';
  import { vttlStatus, STATUS_TEXT } from '../lib/sheet/vttl';
  import { getSystem } from '../lib/sheet/systems';

  let {
    matchId,
    day,
    clubName = '',
    onaction,
    printActions = false,
    matchActions = false,
  }: {
    matchId: string | null;
    /** The club night the brand link opens. */
    day: string;
    /** The club on screen: the chip opens the club search. */
    clubName?: string;
    onaction: (a: MenuAction) => void;
    /** Show print (a home match of our club is open, also when validated). */
    printActions?: boolean;
    /** Show validate / upload (a home match of our club that can still change). */
    matchActions?: boolean;
  } = $props();

  let open = $state(false);
  let wrap: HTMLElement | undefined = $state();

  /** Home match on screen whose last upload to VTTL failed. */
  const uploadFailed = $derived.by(() => {
    const s = matchActions && matchId ? ws.entries[matchId]?.view : null;
    return !!s && s.isOfficial && vttlStatus(s, getSystem(s.matchSystemId)) === 'error';
  });
  const sync = $derived(
    !session.online ? 'offline' : pendingCount() || ws.syncing ? 'busy' : uploadFailed ? 'error' : ws.live ? 'ok' : 'idle',
  );
  const syncText = $derived(
    {
      offline: 'Geen verbinding: wijzigingen blijven op dit toestel',
      busy: 'Wijzigingen opslaan…',
      error: STATUS_TEXT.error,
      ok: 'Alle wijzigingen opgeslagen',
      idle: 'Niet live verbonden',
    }[sync],
  );

  const loginHref = $derived(loginUrl(route.path + (route.query.size ? `?${route.query}` : '')));
  const ownClub = $derived(session.me?.account.club ?? null);

  function pick(a: MenuAction) {
    open = false;
    onaction(a);
  }

  function onwindowclick(e: MouseEvent) {
    if (open && wrap && !wrap.contains(e.target as Node)) open = false;
  }
</script>

<svelte:window onclick={onwindowclick} onkeydown={(e) => e.key === 'Escape' && (open = false)} />

<header class="topbar">
  <div class="topbar-in">
    <a class="brand" href={urls.day(day)} onclick={link}><VttlLogo alt="VTTL: naar de clubavond" width={64} height={28} /></a>
    <span class="spacer"></span>
    {#if clubName}<a class="chip-btn club-chip" href="/clubs" onclick={link} title="Andere club kiezen"><Icon name="club" size={16} />{clubName}</a>{/if}
    {#if session.me && !publicClub()}<span class="sync-state {sync}" title={syncText} role="img" aria-label={syncText}>
        {#if sync === 'busy'}<span class="spinner"></span>{:else if sync === 'ok'}<Icon name="check" size={16} />{:else if sync !== 'idle'}<Icon name="warn" size={16} />{/if}
      </span>{/if}
    {#if !session.me && !session.loading}<a class="btn ghost icon-btn" href={loginHref} onclick={link} aria-label="Aanmelden" title="Aanmelden"><Icon name="user" /></a>{/if}
    <button class="btn ghost icon-btn" type="button" onclick={toggleTheme} aria-label="Wissel licht of donker">
      <Icon name={settings.theme === 'dark' ? 'sun' : 'moon'} />
    </button>
    <div class="menu-wrap" bind:this={wrap}>
      <button class="btn ghost icon-btn" type="button" aria-label="Menu" aria-controls="top-menu" aria-expanded={open} onclick={() => (open = !open)}>
        <Icon name="more" />
      </button>
      {#if open}
        <div class="menu" id="top-menu">
          {#if session.me?.account.memberName}<div class="who">{session.me.account.memberName} · {session.me.account.club}{session.me.account.canUpload ? ' · kan uploaden' : ''}</div><hr />{/if}
          {#if printActions}
            <button type="button" onclick={() => pick('print')}><Icon name="print" />Wedstrijdblad</button>
            <button type="button" onclick={() => pick('slips')}><Icon name="print" />Scheidsrechterblaadjes</button>
            {#if matchActions}
              <button type="button" onclick={() => pick('validate')}><Icon name="check" />Valideren</button>
              <button type="button" onclick={() => pick('upload')}><Icon name="upload" />Upload naar VTTL</button>
            {/if}
            <hr />
          {/if}
          {#if viewClub()}<button type="button" onclick={() => pick('share')}><Icon name="share" />Link kopiëren</button>{/if}
          <button type="button" onclick={() => ((open = false), navigate('/clubs'))}><Icon name="search" />Andere club</button>
          {#if ownClub && publicClub()}
            <button type="button" onclick={() => ((open = false), navigate(clubPath(ownClub)))}><Icon name="club" />Mijn club</button>
          {/if}
          {#if ownClub}
            <button type="button" onclick={() => ((open = false), navigate(urls.settings()))}><Icon name="settings" />Scoreborden</button>
          {/if}
          {#if session.me}
            <button type="button" onclick={() => ((open = false), navigate('/ik'))}><Icon name="user" />Wie ben ik?</button>
          {/if}
          {#if session.me}
            <hr />
            <button type="button" onclick={() => ((open = false), logout())}><Icon name="logout" />Afmelden</button>
          {:else}
            <hr />
            <button type="button" onclick={() => ((open = false), navigate(loginHref))}><Icon name="user" />Aanmelden</button>
          {/if}
        </div>
      {/if}
    </div>
  </div>
</header>
