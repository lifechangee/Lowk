<script lang="ts">
  import '../lib/tokens.css';
  import { onMount } from 'svelte';
  import Icon from '../lib/components/Icon.svelte';
  import { locale } from '../lib/i18n/locale.svelte';
  import { api, folderKey } from './api';
  import { tm } from './i18n';
  import { recoveryNotice, stuckNotice } from './recovery';
  import { hrefs, router } from './router.svelte';
  import EngineNeededDialog from './EngineNeededDialog.svelte';
  import LocalOnlyDialog from './LocalOnlyDialog.svelte';
  import MoveMenu from './MoveMenu.svelte';
  import { followNav } from './nav';
  import { dnd } from './dnd.svelte';
  import NewFolderDialog from './shell/NewFolderDialog.svelte';
  import DeleteFolderDialog from './shell/DeleteFolderDialog.svelte';
  import RenameDialog from './shell/RenameDialog.svelte';
  import Sidebar from './shell/Sidebar.svelte';
  import { attachEvents, callLangs, index, library, prefs, session, ui } from './state.svelte';
  import UpdateNotice from './UpdateNotice.svelte';
  import { tour } from './tour/tour.svelte';
  import { updates } from './updates.svelte';
  import Home from './home/Home.svelte';
  import Lazy from './Lazy.svelte';
  import { views } from './lazy';
  import CallMissing from './workspace/CallMissing.svelte';

  let ready = $state(false);
  const route = $derived(router.route);
  let paletteSeen = $state(false);
  $effect(() => { if (ui.paletteOpen) paletteSeen = true; });

  function tellStuck() {
    void api.stuckOutcomeTake().then((o) => {
      if (!o) return;
      const n = stuckNotice(o);
      const action = 'href' in n ? { label: tm('m.recovered.open'), run: () => router.go(n.href) } : { label: tm('m.stuckShowFile'), run: () => void api.revealPath(n.file) };
      ui.notify(n.text, n.lasting ? { ...action, dismissLabel: tm('common.close') } : action, n.lasting ? 0 : 20000);
    }).catch(() => undefined);
  }

  onMount(() => {
    attachEvents();
    const listening = api.onNav(() => void followNav());
    void (async () => {
      locale.init(await api.localeGet().catch(() => 'en'));
      await Promise.all([prefs.load(), library.reload()]);
      void session.hydrate();
      void api.recoveredTake().then((list) => {
        const n = recoveryNotice(list);
        if (n) ui.notify(n.text, { label: tm('m.recovered.open'), run: () => router.go(n.href) }, 20000);
      }).catch(() => undefined);
      tellStuck();
      void callLangs.load();
      void index.refresh();
      if (!prefs.value.onboarding?.done && router.route.name !== 'onboarding') router.go(hrefs.onboarding(prefs.value.onboarding?.step ?? 0));
      ready = true;
      void listening.then(followNav);
    })();
    const stopStuck = api.onStuckOutcome(tellStuck);
    const stopUpdates = updates.start();
    const stopIndex = api.onIndexStatus((s) => { index.status = s; });
    return () => { stopStuck(); stopUpdates(); stopIndex(); };
  });

  const zoom = $derived(Math.min(1.6, Math.max(0.8, (prefs.value.ui?.font_px ?? 14) / 14)));
  $effect(() => {
    const el = document.getElementById('app');
    if (el) el.style.zoom = String(zoom);
    document.documentElement.style.setProperty('--z', String(zoom));
  });

  function onmouseup(e: MouseEvent) { if (e.button === 3 || e.button === 4) e.preventDefault(); }
  function onkeydown(e: KeyboardEvent) {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') { e.preventDefault(); ui.paletteOpen = !ui.paletteOpen; }
  }

  let docFolder = $state<string>('');
  let docTitle = $state<string>('');
  $effect(() => {
    if (route.name !== 'doc') return;
    const id = route.id;
    void api.docGet(id).then((d) => { if (route.name === 'doc' && route.id === id) { docFolder = d ? folderKey(d.folder) : ''; docTitle = d?.title ?? ''; } });
  });

  const call = $derived(route.name === 'call' ? library.call(route.id) : undefined);
  const folder = $derived(route.name === 'folder' ? route.id : call ? (call.deleted ? 'sys:trash' : folderKey(call.folder)) : route.name === 'doc' ? docFolder : '');

  function folderLabel(key: string): string {
    return key === 'sys:unsorted' ? tm('main.unsorted') : key === 'sys:trash' ? tm('main.trash') : (library.folder(key)?.title ?? '');
  }
  const isSys = (key: string) => key === 'sys:unsorted' || key === 'sys:trash';
  const crumbs = $derived.by<{ label: string; href?: string }[]>(() => {
    if (route.name === 'folder') {
      if (isSys(route.id)) return [{ label: folderLabel(route.id) }];
      return [{ label: tm('main.folders') }, { label: folderLabel(route.id), href: hrefs.folder(route.id) }, { label: tm(`main.tab.${route.tab}` as 'main.tab.calls') }];
    }
    if (route.name === 'call') {
      if (!call) return [];
      const key = call.deleted ? 'sys:trash' : folderKey(call.folder);
      return [...(isSys(key) ? [] : [{ label: tm('main.folders') }]), { label: folderLabel(key), href: hrefs.folder(key) }, { label: call.title }];
    }
    if (route.name === 'doc') return [...(docFolder && !isSys(docFolder) ? [{ label: tm('main.folders') }] : []), { label: folderLabel(docFolder), href: hrefs.folder(docFolder, 'documents') }, { label: docTitle }];
    if (route.name === 'search') return [{ label: tm('common.search') }];
    if (route.name === 'settings') return [{ label: tm('settings.title') }, { label: tm(`m.nav.${route.page}` as 'm.nav.general') }];
    return [{ label: tm('main.nav.home') }];
  });
</script>

<svelte:window {onmouseup} {onkeydown} />

{#snippet resetBar(canOpen: boolean)}
  {#if prefs.reset}
    <div class="lostbar" role="alert" data-testid="settings-reset"><span>{tm('m.settingsReset')}</span>{#if canOpen}<button type="button" onclick={() => router.go(hrefs.settings('general'))}>{tm('m.openSettings')}</button>{/if}<button type="button" onclick={() => prefs.dismissReset()}>{tm('common.close')}</button></div>
  {/if}
{/snippet}

{#if ready}
  {#if route.name === 'onboarding'}
    <div class="ob">
      {@render resetBar(false)}
      <Lazy load={views.onboarding} step={route.step} />
    </div>
  {:else}
    <div class="app">
      <Sidebar {folder} />
      <div class="mainc">
        <header class="tb">
          <nav class="crumb" aria-label="breadcrumb">
            {#each crumbs as c, i (i)}
              {#if i > 0}<span class="s"><Icon name="chevron-right" size={12} /></span>{/if}
              {#if c.href && i < crumbs.length - 1}<a class="lbl" href={c.href}>{c.label}</a>{:else}<b class="lbl">{c.label}</b>{/if}
            {/each}
          </nav>
        </header>
        {#if prefs.unsaved}
          <div class="lostbar" role="alert" data-testid="settings-unsaved">{tm('m.settingsUnsaved')}</div>
        {/if}
        {@render resetBar(true)}
        {#if session.phase === 'recording' && session.sttLoading}
          <div class="loadbar lbl" role="status" data-testid="stt-loading"><i class="spin"></i>{tm('main.sttLoading')}</div>
        {/if}
        {#if session.phase === 'recording' && session.audioLost}
          {@const n = prefs.value.audio?.stop_after_lost_min ?? 60}
          <div class="lostbar" role="alert" data-testid="audio-lost">{tm('m.audioLost')}{#if n > 0}{' '}{tm('m.audioLostAutoStop', { n })}{/if}</div>
        {:else if session.phase === 'idle' && session.autoStop}
          <div class="lostbar" role="status" data-testid="auto-stopped"><span>{tm(session.autoStop === 'saved' ? 'm.autoStopped' : 'm.autoStopFailed')}</span><button type="button" onclick={() => (session.autoStop = null)}>{tm('common.close')}</button></div>
        {/if}
        {#if session.phase === 'recording' && session.systemIssue}
          <div class="lostbar" role="alert" data-testid="system-issue"><span>{tm(`m.systemIssue.${session.systemIssue}`)}</span>{#if session.systemIssue !== 'failed'}<button type="button" onclick={() => router.go(hrefs.settings('permissions'))}>{tm('m.openPermissions')}</button>{/if}</div>
        {/if}
        {#if session.phase !== 'idle' && session.cloudCut}
          <div class="lostbar" role="alert" data-testid="cloud-cut">{tm('m.cloudCut')}</div>
        {/if}
        {#if session.phase === 'recording' && session.aiIssue}
          <div class="lostbar" role="alert" data-testid="ai-down">{tm(`ai.down.${session.aiIssue}`)}</div>
        {/if}
        <div class="content">
          {#if route.name === 'home'}<Home />
          {:else if route.name === 'settings'}<Lazy load={views.settings} page={route.page} />
          {:else if route.name === 'search'}<Lazy load={views.search} params={route} />
          {:else}
            <main class="ctr">
              {#if route.name === 'call'}
                {#if call && call.ended === null}<Lazy load={views.live} />{:else if call || !library.loaded}{#key route.id}<Lazy load={views.call} id={route.id} at={route.at} match={route.match ?? null} />{/key}{:else}<CallMissing />{/if}
              {:else if route.name === 'doc'}{#key route.id}<Lazy load={views.doc} id={route.id} page={route.page} />{/key}
              {:else if route.name === 'folder'}<Lazy load={views.folder} folder={route.id} tab={route.tab} />{/if}
            </main>
          {/if}
        </div>
      </div>
    </div>
  {/if}
  {#if paletteSeen}<Lazy load={views.palette} silent />{/if}
  <EngineNeededDialog />
  <LocalOnlyDialog />
  <MoveMenu />
  <NewFolderDialog />
  <DeleteFolderDialog />
  <RenameDialog />
  {#if tour.offer || tour.open}<Lazy load={views.tour} silent />{/if}
  {#if route.name !== 'onboarding'}<UpdateNotice />{/if}
  {#if dnd.call}
    <div class="ghost pop" style:left="{(dnd.x + 12) / zoom}px" style:top="{(dnd.y + 12) / zoom}px"><Icon name="doc" size={14} /><span class="lbl">{dnd.call.title}</span></div>
  {/if}
  {#if ui.toast}<div class="toast" role="status"><span class="lbl">{ui.toast}</span>{#if ui.toastAction}{@const act = ui.toastAction}<button class="ta" onclick={() => { act.run(); ui.closeToast(); }}>{act.label}</button>{#if act.dismissLabel}<button class="ta" onclick={() => { ui.closeToast(); }}>{act.dismissLabel}</button>{/if}{/if}</div>{/if}
{/if}

<style>
  @media (min-width: 861px) {
    .ob { display: flex; flex-direction: column; height: calc(100vh / var(--z, 1)); }
    .ob :global(.win) { flex: 1; height: auto; min-height: 0; }
  }
  .lostbar { display: flex; flex-wrap: wrap; align-items: center; gap: var(--s2) var(--s4); padding: var(--s2) var(--s4); background: rgba(245, 165, 36, 0.2); border-bottom: 1px solid rgba(245, 165, 36, 0.75); color: var(--tx); font-size: 13px; line-height: 20px; }
  .lostbar button { all: unset; cursor: pointer; color: var(--ac); font-weight: 600; }
  .lostbar button:focus-visible { text-decoration: underline; }
  .loadbar { display: flex; align-items: center; gap: var(--s2); padding: var(--s2) var(--s4); background: var(--acbg); color: var(--ac); font-size: 12px; line-height: 20px; }
  .loadbar .spin { width: 10px; height: 10px; border-radius: 50%; border: 2px solid currentColor; border-top-color: transparent; animation: ldspin 0.9s linear infinite; flex: none; }
  @keyframes ldspin { to { transform: rotate(360deg); } }
  @media (prefers-reduced-motion: reduce) { .loadbar .spin { animation: none; } }
  :global(body) { overflow: hidden; }
  :global(html.dnd-on), :global(html.dnd-on *) { user-select: none; -webkit-user-select: none; cursor: grabbing !important; }
  :global(html.dnd-on [data-drop]) { outline: 1px dashed var(--tx3); outline-offset: -1px; }
  :global([data-drop].dropping) { outline: 2px solid var(--ac) !important; outline-offset: -2px; background: var(--acbg) !important; }
  .ghost { position: fixed; z-index: 80; pointer-events: none; display: flex; align-items: center; gap: var(--s2); max-width: 280px; height: 32px; padding: 0 var(--s3); border-radius: var(--r); background: var(--panel); border: 1px solid var(--ac); box-shadow: var(--sh); font-size: 13px; color: var(--tx); }
  .app { display: grid; grid-template-columns: 248px minmax(0, 1fr); height: calc(100vh / var(--z, 1)); background: var(--bg); }
  .mainc { display: flex; flex-direction: column; min-width: 0; min-height: 0; }
  .tb { flex: 0 0 48px; display: flex; align-items: center; gap: var(--s4); padding: 0 var(--s6); border-bottom: 1px solid var(--line); min-width: 0; }
  .crumb { display: flex; gap: var(--s1); align-items: center; color: var(--tx2); font-size: 13px; min-width: 0; overflow: hidden; }
  .crumb a { color: var(--tx2); text-decoration: none; flex: none; max-width: 200px; }
  .crumb a:hover { color: var(--tx); }
  .crumb b { color: var(--tx); font-weight: 550; }
  .s { color: var(--tx3); flex: none; display: grid; }
  .content { flex: 1; min-height: 0; min-width: 0; overflow: hidden; display: grid; grid-template: minmax(0, 1fr) / minmax(0, 1fr); }
  .ctr { display: flex; flex-direction: column; overflow: hidden; background: var(--bg); min-width: 0; min-height: 0; height: 100%; }
  .toast { display: flex; align-items: center; gap: var(--s3); position: fixed; bottom: var(--s6); left: 50%; transform: translateX(-50%); background: var(--panel); border: 1px solid var(--line-strong); border-radius: var(--r); padding: var(--s2) var(--s4); font-size: 13px; box-shadow: var(--sh); z-index: 60; max-width: calc(100% - 32px); }
  .ta { all: unset; cursor: pointer; color: var(--ac); font-weight: 600; flex: none; }
  .ta:hover, .ta:focus-visible { text-decoration: underline; }
</style>
