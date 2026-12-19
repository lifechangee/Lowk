<script lang="ts">
  import type { OverlayStore } from './store.svelte';
  import type { OverlaySource } from './source';
  import { formatElapsed } from './store.svelte';
  import type { Scenario } from '../lib/ipc/bindings';
  const scenarios: Scenario[] = ['listen', 'assist', 'run'];
  import { ot } from './i18n';

  let { store, source }: { store: OverlayStore; source: OverlaySource } = $props();
  const lang = $derived(store.lang);
  const modeKey = $derived(
    store.mode === 'interactive'
      ? 'overlay.mode.interactive'
      : store.mode === 'moving'
        ? 'overlay.mode.moving'
        : store.mode === 'hover'
          ? 'overlay.mode.hover'
          : 'overlay.mode.passive',
  );
  const tplName = $derived(store.template ? store.template.names[lang] : '');
  const slotKey = (i: number) => (store.isMac ? '⌥' : 'Alt+') + (i + 1);
  // G6: hold-Ctrl (hover) makes the header as clickable as the typing mode, minus the keyboard.
  const interactive = $derived(store.mode === 'interactive' || store.mode === 'hover');

  // «Виден на записи» collapses to its dot when the header is tight (the mode and template chips never shrink).
  // Measured, not a breakpoint: expand, check whether the last item still fits the header's content box, collapse if not.
  let head: HTMLDivElement | undefined = $state();
  function fit() {
    const badge = head?.querySelector<HTMLElement>('.cvis');
    if (!head || !badge) return;
    badge.classList.remove('dot');
    const last = head.lastElementChild as HTMLElement;
    const limit = head.getBoundingClientRect().right - parseFloat(getComputedStyle(head).paddingRight);
    badge.classList.toggle('dot', last.getBoundingClientRect().right > limit + 0.5);
  }
  $effect(() => {
    if (!head) return;
    // not inside the observer callback: the collapse changes sizes (ResizeObserver loop)
    let raf = 0;
    const ro = new ResizeObserver(() => {
      cancelAnimationFrame(raf);
      raf = requestAnimationFrame(fit);
    });
    ro.observe(head);
    const mo = new MutationObserver(fit);
    mo.observe(head, { childList: true, subtree: true, characterData: true });
    void document.fonts?.ready.then(fit);
    fit();
    return () => {
      cancelAnimationFrame(raf);
      ro.disconnect();
      mo.disconnect();
    };
  });

  function toggle() {
    if (interactive) store.menuOpen = !store.menuOpen;
  }
  function pick(id: string) {
    store.selectTemplate(id);
    source.setTemplate(id);
  }
  function outside(e: PointerEvent) {
    if (store.scenarioMenuOpen && !(e.target as HTMLElement).closest('.scenario-wrap')) store.scenarioMenuOpen = false;
    if (store.menuOpen && !(e.target as HTMLElement).closest('.tpl-wrap')) store.menuOpen = false;
  }
</script>

<svelte:window onpointerdown={outside} />

<div class="head" data-drag bind:this={head}>
  {#if store.phase === 'recording'}
    <div class="rec" data-blk><i></i><span class="lbl">{formatElapsed(store.elapsedMs)}</span></div>
  {:else}
    {@const recLbl = ot(store.phase === 'paused' ? 'overlay.state.paused' : 'overlay.state.idle', lang)}
    <div class="rec off" data-blk title={recLbl}><i></i><span class="lbl">{recLbl}</span></div>
  {/if}
  {#if store.phase === 'recording' || store.phase === 'paused'}
    <!-- F8: one click, no confirmation. Click-through in passive mode; the record bind keeps working. -->
    <button class="stop" data-blk type="button" title={ot('overlay.action.stop', lang)} aria-label={ot('overlay.action.stop', lang)} onclick={() => source.stopRecording?.()}>
      <svg width="10" height="10" viewBox="0 0 8 8" aria-hidden="true"><rect width="8" height="8" rx="1.5" fill="currentColor" /></svg>
    </button>
  {/if}
  {#if store.phase === 'recording'}
    <button class="stop mic" class:muted={!store.micOn} data-blk type="button" data-testid="ov-mic" aria-pressed={store.micOn} title={ot(store.micAuto ? (store.micOn ? 'overlay.mic.autoOn' : 'overlay.mic.autoOff') : store.micOn ? 'overlay.mic.off' : 'overlay.mic.on', lang)} aria-label={ot(store.micAuto ? (store.micOn ? 'overlay.mic.autoOn' : 'overlay.mic.autoOff') : store.micOn ? 'overlay.mic.off' : 'overlay.mic.on', lang)} onclick={() => source.setMic?.(!store.micOn)}>
      <svg width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true"><rect x="6" y="2" width="4" height="7" rx="2" /><path d="M3.5 7.5a4.5 4.5 0 0 0 9 0M8 12v2" />{#if !store.micOn}<path d="M2.5 2.5l11 11" />{/if}{#if store.micAuto}<path d="M10.5 15l2-5 2 5M11.3 13.2h3.4" stroke-width="1.2" />{/if}</svg>
    </button>
  {/if}
  <span class="div"></span>
  <div class="tpl-wrap scenario-wrap" data-blk>
    <button class="tpl" type="button" data-testid="scenario-chip" title={ot(`overlay.scenario.${store.scenario ?? 'none'}`, lang)} aria-haspopup="menu" aria-expanded={store.scenarioMenuOpen} onclick={() => { if (interactive) store.scenarioMenuOpen = !store.scenarioMenuOpen; }}><span class="lbl">{ot(store.scenario ? `overlay.scenario.${store.scenario}` : 'overlay.scenario.short', lang)}</span></button>
    {#if store.scenarioMenuOpen}<div class="menu" role="menu">{#each scenarios as item}<button type="button" role="menuitem" onclick={() => source.setScenario(item)}><span class="lbl">{ot(`overlay.scenario.${item}`, lang)}</span></button>{/each}</div>{/if}
  </div>
  {#if store.scenario}
  <div class="tpl-wrap" data-blk>
    <button class="tpl" type="button" title={tplName} aria-haspopup="menu" aria-expanded={store.menuOpen} aria-label={ot('overlay.template', lang)} onclick={toggle}>
      <span class="lbl">{tplName}</span>
      <svg class="caret-d" width="9" height="9" viewBox="0 0 10 10" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M2 3.5 5 6.5 8 3.5" /></svg>
    </button>
    {#if store.menuOpen}
      <div class="menu" role="menu">
        {#each store.templates as tpl, i (tpl.id)}
          <button type="button" role="menuitem" class:sel={tpl.id === store.templateId} onclick={() => pick(tpl.id)}>
            <span class="ck">{tpl.id === store.templateId ? '✓' : ''}</span>
            <span class="nm lbl">{tpl.names[lang]}</span>
            {#if tpl.needs_my_answer}<span class="new">{ot('overlay.new', lang)}</span>{/if}
            <small>{slotKey(i)}</small>
          </button>
        {/each}
      </div>
    {/if}
  </div>
  {/if}
  <span class="sp"></span>
  {#if store.sttBehind > 0}
    <span class="ping" class:warn={store.sttBehind >= 15} data-blk data-testid="stt-ping" role="status" aria-label={ot('overlay.pingTitle', lang, { n: store.sttBehind })} title={ot('overlay.pingTitle', lang, { n: store.sttBehind })}>{ot('overlay.pingShort', lang, { n: store.sttBehind })}</span>
  {/if}
  {#if store.captureVisible}
    <!-- B8: the overlay is visible to screen capture (user setting): a persistent amber badge, in flow, never over controls -->
    <span class="cvis" data-blk data-testid="ov-capture-badge" role="status" aria-label={ot('overlay.captureVisible', lang)} title={`${ot('overlay.captureVisible', lang)}. ${ot('overlay.captureVisible.hint', lang)}`}><i></i><span class="lbl">{ot('overlay.captureVisible', lang)}</span></span>
  {/if}
  {#if store.shots > 0}
    <span class="chip" data-blk>
      <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"><path d="M2 5V3.5A1.5 1.5 0 0 1 3.5 2H5M11 2h1.5A1.5 1.5 0 0 1 14 3.5V5M14 11v1.5a1.5 1.5 0 0 1-1.5 1.5H11M5 14H3.5A1.5 1.5 0 0 1 2 12.5V11" /><circle cx="8" cy="8" r="2" /></svg>
      <span class="shots-wrap">{#each store.thumbs as t, i (i)}{#if t.startsWith('data:')}<img class="thumb" src={t} alt="" />{:else}<i class="thumb t{i % 3}"></i>{/if}{/each}</span>
      <span class="lbl">{ot('overlay.shots', lang, { n: store.shots })}</span>
      <button class="clr" type="button" title={ot('overlay.shots.clear', lang)} aria-label={ot('overlay.shots.clear', lang)} onclick={() => source.clearQueue?.()}>
        <svg width="8" height="8" viewBox="0 0 8 8" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M1 1l6 6M7 1 1 7" /></svg>
      </button>
    </span>
  {/if}
  <span class="mode" data-blk title={ot(modeKey, lang)} aria-label={ot(modeKey, lang)} role="img"><i></i><span class="lbl sr">{ot(modeKey, lang)}</span></span>
</div>
