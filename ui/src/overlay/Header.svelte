<script lang="ts">
  import type { OverlayStore } from './store.svelte';
  import type { OverlaySource } from './source';
  import { formatElapsed } from './store.svelte';
  import { ot } from './i18n';

  let { store, source }: { store: OverlayStore; source: OverlaySource } = $props();
  const lang = $derived(store.lang);
  const modeKey = $derived(`overlay.mode.${store.mode}` as const);
  const tplName = $derived(store.template ? store.template.names[lang] : '');
  const clickable = $derived(store.mode === 'interactive' || store.mode === 'hover');
  const call = $derived(store.phase === 'recording' || store.phase === 'paused');
  const micMissing = $derived(store.micOn && store.micIssue !== null);
  const micTitle = $derived(ot(micMissing ? (store.micIssue === 'no_permission' ? 'overlay.mic.denied' : 'overlay.mic.missing') : store.micAuto ? (store.micOn ? 'overlay.mic.autoOn' : 'overlay.mic.autoOff') : store.micOn ? 'overlay.mic.off' : 'overlay.mic.on', lang));

  const EDGE = 95;
  let head: HTMLDivElement | undefined = $state();
  function fit() {
    if (!head) return;
    const left = head.getBoundingClientRect().left;
    const end = (el: Element) => el.getBoundingClientRect().right - left;
    const dot = head.querySelector<HTMLElement>('.mode');
    const events = head.querySelector<HTMLElement>('.ev');
    if (!dot || !events) return;
    head.removeAttribute('data-squeeze');
    head.toggleAttribute('data-nothumbs', false);
    const room = head.clientWidth - EDGE - dot.offsetWidth;
    if (end(events) > room) head.setAttribute('data-squeeze', '1');
    if (end(events) > room) head.setAttribute('data-squeeze', '2');
    if (end(dot) > head.clientWidth - 15) head.toggleAttribute('data-nothumbs', true);
  }
  $effect(() => {
    if (!head) return;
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

  function pick(id: string) {
    store.selectTemplate(id);
    source.setTemplate(id);
  }
  function mic() {
    if (micMissing) store.micWarning();
    else source.setMic?.(!store.micOn);
  }
  function choose(node: HTMLElement) {
    node.querySelector<HTMLElement>('.sel')?.focus();
  }
  function arrows(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.stopPropagation();
      (e.currentTarget as HTMLElement).parentElement?.querySelector<HTMLElement>('.tpl')?.focus();
      store.menuOpen = false;
      return;
    }
    const items = [...(e.currentTarget as HTMLElement).querySelectorAll('button')];
    const at = items.indexOf(document.activeElement as HTMLButtonElement);
    const to = { Home: 0, End: items.length - 1, ArrowDown: at + 1, ArrowUp: at - 1 }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    items[(to + items.length) % items.length]?.focus();
  }
  function outside(e: PointerEvent) {
    if (store.menuOpen && !(e.target as HTMLElement).closest('.tpl-wrap')) store.menuOpen = false;
  }
</script>

<svelte:window onpointerdown={outside} />

<div class="head" data-drag bind:this={head}>
  <div class="rec" class:off={store.phase !== 'recording'} data-blk><i></i><span class="lbl">{store.phase === 'recording' ? formatElapsed(store.elapsedMs) : ot(store.phase === 'paused' ? 'overlay.state.paused' : 'overlay.state.idle', lang)}</span></div>
  {#if call}
    <button class="stop" data-blk type="button" title={ot('overlay.action.stop', lang)} aria-label={ot('overlay.action.stop', lang)} onclick={() => source.stopRecording?.()}>
      <svg width="10" height="10" viewBox="0 0 8 8" aria-hidden="true"><rect width="8" height="8" rx="1.5" fill="currentColor" /></svg>
    </button>
    <button class="stop mic" class:au={store.micAuto && !micMissing} class:muted={!store.micOn} class:nomic={micMissing} disabled={store.phase === 'paused'} data-blk type="button" data-testid="ov-mic" aria-pressed={store.micOn} title={micTitle} aria-label={micTitle} onclick={mic}>
      <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true">{#if micMissing}<rect x="4" y="2" width="4" height="7" rx="2" /><path d="M1.5 7.5a4.5 4.5 0 0 0 9 0M6 12v2M14 3v5.5M14 11.9v.1" />{:else}<rect x="6" y="2" width="4" height="7" rx="2" /><path d="M3.5 7.5a4.5 4.5 0 0 0 9 0M8 12v2" />{#if !store.micOn}<path d="M2.5 2.5l11 11" />{/if}{/if}</svg>
      {#if store.micAuto && !micMissing}<span class="cv">{ot('overlay.mic.auto', lang)}</span>{/if}
    </button>
  {/if}
  <div class="tpl-wrap" data-blk>
    <button class="tpl" type="button" title={tplName} aria-haspopup="menu" aria-expanded={store.menuOpen} aria-label={`${ot('overlay.template', lang)}: ${tplName}`} onclick={() => { if (clickable) store.menuOpen = !store.menuOpen; }}>
      <span class="lbl">{tplName}</span>
      <svg class="caret-d" width="9" height="9" viewBox="0 0 10 10" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" aria-hidden="true"><path d="M2 3.5 5 6.5 8 3.5" /></svg>
    </button>
    {#if store.menuOpen}
      <div class="menu" class:above={store.menuAbove} role="menu" tabindex="-1" use:choose onkeydown={arrows}>
        {#each store.templates as tpl (tpl.id)}
          <button type="button" role="menuitemradio" aria-checked={tpl.id === store.templateId} class:sel={tpl.id === store.templateId} onclick={() => pick(tpl.id)}>
            <span class="ck">{tpl.id === store.templateId ? '✓' : ''}</span>
            <span class="nm">{tpl.names[lang]}</span>
          </button>
        {/each}
      </div>
    {/if}
  </div>
  <span class="ev">
    {#if store.captureVisible}
      <button class="cvis eye" data-blk type="button" data-testid="ov-capture-badge" title={ot('overlay.captureVisible.hide', lang)} aria-label={`${ot('overlay.captureVisible', lang)}. ${ot('overlay.captureVisible.hide', lang)}`} onclick={() => source.showToOthers?.(false)}>
        <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M1.5 8S4 3.5 8 3.5 14.5 8 14.5 8 12 12.5 8 12.5 1.5 8 1.5 8z" /><circle cx="8" cy="8" r="2" /></svg><span class="cv">{ot('overlay.captureVisible', lang)}</span>
      </button>
    {/if}
    {#if store.sttBehind > 0}
      <span class="evt" data-blk data-testid="stt-ping" role="status" aria-label={ot('overlay.pingTitle', lang, { n: store.sttBehind })} title={ot('overlay.pingTitle', lang, { n: store.sttBehind })}><svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><circle cx="8" cy="8" r="6" /><path d="M8 4.5V8l2.5 1.5" /></svg><span class="w">{ot('overlay.pingLate', lang)}</span>{ot('overlay.pingShort', lang, { n: store.sttBehind })}</span>
    {/if}
  </span>
  <span class="sp"></span>
  {#if store.shots > 0}
    <span class="chip shots" data-blk>
      <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M2 5V3.5A1.5 1.5 0 0 1 3.5 2H5M11 2h1.5A1.5 1.5 0 0 1 14 3.5V5M14 11v1.5a1.5 1.5 0 0 1-1.5 1.5H11M5 14H3.5A1.5 1.5 0 0 1 2 12.5V11" /><circle cx="8" cy="8" r="2" /></svg>
      <span class="shots-wrap">{#each store.thumbs as t, i (i)}{#if t.startsWith('data:')}<img class="thumb" src={t} alt="" />{:else}<i class="thumb t{i % 3}"></i>{/if}{/each}</span>
      <span class="lbl">{ot('overlay.shots', lang, { n: store.shots })}</span>
      <button class="clr" type="button" title={ot('overlay.shots.clear', lang)} aria-label={ot('overlay.shots.clear', lang)} onclick={() => source.clearQueue?.()}>
        <svg width="8" height="8" viewBox="0 0 8 8" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" aria-hidden="true"><path d="M1 1l6 6M7 1 1 7" /></svg>
      </button>
    </span>
  {/if}
  <span class="mode" data-blk title={ot(modeKey, lang)} aria-label={ot(modeKey, lang)} role="img"><i></i></span>
</div>
