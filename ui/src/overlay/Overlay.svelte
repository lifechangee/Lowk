<script lang="ts">
  import { onMount } from 'svelte';
  import { installCtrlWheel } from './wheel';
  onMount(installCtrlWheel);
  import './overlay.css';
  import type { OverlayStore } from './store.svelte';
  import type { OverlaySource } from './source';
  import type { OverlayLayout } from '../lib/ipc/bindings';
  import { GRID_ROWS, SCRIM_TRANSITION, blockTone, cellsToStyle, registerCellProps, scrimRowStyle, textGradient, varsToStyle } from './tone';
  import { tick, untrack } from 'svelte';
  import { panelHeight } from './fit';
  import Header from './Header.svelte';
  import Subtitle from './Subtitle.svelte';
  import Answer from './Answer.svelte';
  import InputRow from './InputRow.svelte';
  import Hints from './Hints.svelte';
  import Pill from './Pill.svelte';
  import { ot } from './i18n';

  let { store, source }: { store: OverlayStore; source: OverlaySource } = $props();
  const style = $derived(varsToStyle(store.tone, store.transparency, store.fontPx));
  registerCellProps();
  const scrimStyle = $derived(`${cellsToStyle(store.cells)};transition:${SCRIM_TRANSITION}`);
  const rowStyles = Array.from({ length: GRID_ROWS }, (_, r) => scrimRowStyle(r));
  let root: HTMLDivElement | undefined = $state();

  let first = true;
  function measure() {
    if (!root) return;
    const r = root.getBoundingClientRect();
    if (!r.width || !r.height) return;
    const snap = first && !!store.grid;
    if (snap) root.classList.add('nofade');
    for (const el of root.querySelectorAll<HTMLElement>('[data-blk]')) {
      if (!store.grid) {
        el.style.removeProperty('--fg');
        el.style.removeProperty('--inv');
        el.style.removeProperty('--brgb');
        el.style.removeProperty('--int');
        el.style.removeProperty('--mv');
        el.removeAttribute('data-mixed');
        continue;
      }
      const b = el.getBoundingClientRect();
      const t = blockTone(store.grid, { x0: (b.left - r.left) / r.width, y0: (b.top - r.top) / r.height, x1: (b.right - r.left) / r.width, y1: (b.bottom - r.top) / r.height });
      el.style.setProperty('--fg', t.fg);
      el.style.setProperty('--inv', t.inv);
      el.style.setProperty('--brgb', t.rgb);
      el.style.setProperty('--int', t.int);
      el.style.setProperty('--mv', t.mv);
      el.toggleAttribute('data-mixed', t.mixed);
    }
    if (snap) {
      first = false;
      void root.offsetWidth;
      requestAnimationFrame(() => root?.classList.remove('nofade'));
    }
  }
  function measureText() {
    if (!root) return;
    const r = root.getBoundingClientRect();
    const mixed = '[data-gt][data-mixed], [data-blk][data-mixed] .lbl, [data-blk][data-mixed]:not(:has(*), .chip, .cite)';
    for (const el of root.querySelectorAll<HTMLElement>(`[data-grad], ${mixed}`)) {
      if (!store.grid || !r.width || !r.height || !el.matches(mixed)) {
        el.removeAttribute('data-grad');
        el.style.removeProperty('background-image');
        el.style.removeProperty('background-size');
        el.style.removeProperty('background-position');
        continue;
      }
      const b = el.getBoundingClientRect();
      const g = textGradient(store.grid, { w: r.width, h: r.height }, { x: b.left - r.left, y: b.top - r.top }, { w: b.width, h: b.height });
      el.style.backgroundImage = g.image;
      el.style.backgroundSize = g.size;
      el.style.backgroundPosition = g.position;
      el.setAttribute('data-grad', '');
    }
  }

  const MENU_GAP = 8;
  let acted = false;
  let menuWas = false;
  let grown = false;
  let resized = -1;
  let turn = 0;
  let shrinking = false;
  let pending = 0;
  let easing = $state(false);
  let resizing = $state(false);
  let resizeFrom = 0;
  const height = $derived(store.layout && (store.panel || store.layout.height));
  $effect(() => {
    const l = store.layout;
    if (resizing && l && l.revision > resizeFrom) store.panel = l.height ?? store.panel;
  });

  function contentHeights(el: HTMLElement): { rest: number; text: number } {
    const answer = el.querySelector<HTMLElement>('.ans');
    if (!answer) return { rest: el.offsetHeight, text: 0 };
    const pad = getComputedStyle(answer);
    let rest = 2 + parseFloat(pad.paddingTop) + parseFloat(pad.paddingBottom) + (answer.querySelector<HTMLElement>('.fo')?.offsetHeight ?? 0);
    for (const c of el.children) if (c instanceof HTMLElement && !c.matches('.scrim, .ans, .rz, .sentinel')) rest += c.offsetHeight;
    return { rest, text: answer.querySelector<HTMLElement>('.bt')?.offsetHeight ?? 0 };
  }
  function menuBox(menu: HTMLElement) {
    const button = menu.parentElement!;
    const top = button.getBoundingClientRect().top - root!.getBoundingClientRect().top;
    const full = menu.scrollHeight + menu.offsetHeight - menu.clientHeight;
    return { top, full, below: top + button.offsetHeight + MENU_GAP };
  }
  let asked: HTMLElement | null = null;
  async function chooseSide(layout: OverlayLayout) {
    const menu = root!.querySelector<HTMLElement>('.menu');
    if (!menu || menu === asked) return;
    asked = menu;
    turn++;
    shrinking = false;
    pending = 0;
    const { top, full, below } = menuBox(menu);
    const need = Math.max(0, Math.ceil(full + 2 * MENU_GAP - top));
    try {
      await Promise.race([source.fit?.(layout.height ?? store.panel, need), new Promise((r) => setTimeout(r, 500))]);
    } catch {
    }
    if (!menu.isConnected) return;
    const above = store.layout?.above ?? 0;
    const under = (store.layout?.limit ?? 664) - below - 12;
    store.menuAbove = above > need - 1 || (full > under && top + above - 2 * MENU_GAP > under);
  }
  function settle() {
    const layout = store.layout;
    if (!root || !layout || resizing) return;
    if (store.menuOpen && store.menuAbove === null) return void chooseSide(layout);
    const limit = layout.limit ?? 664;
    const held = (store.mode === 'hover' || store.mode === 'moving' || store.typing) && !acted && store.menuOpen === menuWas;
    acted = false;
    menuWas = store.menuOpen;
    let height = pending || store.panel;
    if (!held || !height) {
      const { rest, text } = contentHeights(root);
      const next = panelHeight({ rest, text, hasText: store.hasAnswered, writing: store.streaming && store.fresh, grown, now: store.panel, font: store.fontPx, short: store.short, limit, own: layout.own, held: resized === store.askSeq });
      grown = next.grown;
      height = next.height;
    }
    let above = 0;
    const menu = root.querySelector<HTMLElement>('.menu');
    if (menu) {
      const { top, full, below } = menuBox(menu);
      if (store.menuAbove) above = Math.max(0, Math.ceil(full + 2 * MENU_GAP - top));
      else height = Math.max(height, below + full + 12);
      const room = store.menuAbove ? top + (layout.above ?? 0) - 2 * MENU_GAP : Math.min(height, limit) - below - 12;
      menu.style.maxHeight = `${Math.max(0, Math.floor(room))}px`;
    }
    void apply(Math.round(Math.min(height, limit)), above);
  }
  const frame = () => new Promise(requestAnimationFrame);
  async function painted() {
    await tick();
    const easing = root?.getAnimations().find((a) => 'transitionProperty' in a && a.transitionProperty === 'height');
    await easing?.finished.catch(() => {});
    await frame();
    await frame();
  }
  async function apply(height: number, above: number) {
    const have = store.layout;
    if (!have || !source.fit) return;
    if (height === store.panel && above === (have.above ?? 0) && (height === have.height || shrinking)) return;
    const me = ++turn;
    shrinking = false;
    pending = height;
    const tall = have.height ?? height;
    if (height > tall || above !== (have.above ?? 0)) await source.fit(Math.max(height, tall), above);
    if (me !== turn) return;
    pending = 0;
    const got = store.layout!;
    const target = Math.min(height, got.height ?? height);
    easing = target < store.panel;
    store.panel = target;
    if (target >= (got.height ?? target)) return;
    shrinking = true;
    await painted();
    if (me !== turn) return;
    shrinking = false;
    void source.fit(target, above);
  }
  let raf = 0;
  const later = () => {
    if (raf) return;
    raf = requestAnimationFrame(() => {
      raf = 0;
      settle();
      if (store.grid) measure();
      measureText();
    });
  };
  const layoutKey = $derived(JSON.stringify([store.layout?.height, store.layout?.above, store.layout?.limit, store.layout?.own, store.layout?.bottom]));
  $effect(() => {
    void layoutKey;
    void store.typing;
    void store.mode;
    void store.full;
    void store.menuOpen;
    void store.hasAnswered;
    void store.streaming;
    void store.short;
    void store.menuAbove;
    void tick().then(settle);
  });
  $effect(() => {
    store.menuAbove = store.menuOpen && untrack(() => store.layout?.bottom) ? null : false;
  });
  $effect(() => {
    store.grid;
    store.mode;
    store.fontPx;
    store.phase;
    store.lang;
    store.scenario;
    if (!root) return;
    void tick().then(() => {
      measure();
      measureText();
    });
    const ro = new ResizeObserver(() => {
      measure();
      later();
    });
    ro.observe(root);
    const mo = new MutationObserver(later);
    mo.observe(root, { childList: true, subtree: true, characterData: true });
    root.addEventListener('scroll', later, true);
    const el = root;
    return () => {
      ro.disconnect();
      mo.disconnect();
      el.removeEventListener('scroll', later, true);
    };
  });

  let drag = false;
  function down(e: PointerEvent) {
    const t = e.target as HTMLElement;
    if ((store.mode !== 'interactive' && store.mode !== 'hover') || e.button !== 0 || !t.closest('[data-drag]') || t.closest('button, .menu')) return;
    drag = true;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    source.dragStart?.();
  }
  function move(e: PointerEvent) {
    if (!(e.buttons & 1)) return dragStop();
    if (drag) source.dragTo?.();
  }
  function dragStop() {
    if (drag) source.dragEnd?.();
    drag = false;
  }
  let pressBtn: HTMLElement | null = null;
  let nativeClick = false;
  function press(e: PointerEvent) {
    pressBtn = store.mode === 'hover' && e.ctrlKey ? (e.target as HTMLElement).closest('button') : null;
    nativeClick = false;
  }
  function act() {
    acted = true;
    setTimeout(() => (acted = false));
  }
  function seen() {
    act();
    store.still = false;
    nativeClick = true;
  }
  function up(e: PointerEvent) {
    if (drag && e.type === 'pointerup') source.dragTo?.();
    dragStop();
    const b = pressBtn;
    pressBtn = null;
    if (b?.contains(document.elementFromPoint(e.clientX, e.clientY))) setTimeout(() => nativeClick || b.click(), 40);
  }
  let rz: { x: number; y: number; w: boolean } | null = null;
  function rzDown(e: PointerEvent, withWidth: boolean) {
    if (e.button !== 0) return;
    rz = { x: e.screenX, y: e.screenY, w: withWidth };
    try {
      (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    } catch {
    }
    e.preventDefault();
    e.stopPropagation();
    turn++;
    shrinking = false;
    pending = 0;
    resizeFrom = store.layout?.revision ?? 0;
    resizing = true;
    source.resizeStart?.(root?.offsetHeight ?? 0);
  }
  function rzMove(e: PointerEvent) {
    if (!(e.buttons & 1)) return rzUp();
    if (rz) source.resizeTo?.(rz.w ? e.screenX - rz.x : 0, e.screenY - rz.y);
  }
  function rzUp() {
    if (!rz) return;
    rz = null;
    resized = store.askSeq;
    store.panel = root?.offsetHeight ?? store.panel;
    act();
    resizing = false;
    source.resizeEnd?.();
  }
  const canResize = $derived((store.mode === 'interactive' || store.mode === 'hover') && !!source.resizeStart);
  function key(e: KeyboardEvent) {
    if (e.key !== 'Escape') return;
    if (store.menuOpen) store.menuOpen = false;
    else if (store.mode === 'interactive') source.escape?.();
  }
</script>

<svelte:window onkeydown={key} onblur={() => { rzUp(); dragStop(); }} onpointerup={rzUp} />

{#if store.showPill}
  <div class="ovp" {style} style:width="100%" style:height="100%"><Pill {store} {source} /></div>
{:else}
  <div role="presentation" bind:this={root} onpointerdown={(e) => { press(e); down(e); }} onclickcapture={seen} oncontextmenu={(e) => e.preventDefault()} onpointermove={move} onpointerup={up} onpointercancel={up} onlostpointercapture={dragStop} class="ov" class:interactive={store.mode === 'interactive'} class:moving={store.mode === 'moving'} class:hover={store.mode === 'hover'} class:still={store.still} class:easing class:sizing={resizing} class:bottom={store.layout?.bottom} class:idle={store.phase === 'idle'} {style} style:--inset={`${store.layout?.inset ?? 0}px`} style:height={height ? `${height}px` : '100%'} data-mode={store.mode} data-scenario={store.scenario ?? 'none'}>
    <div class="scrim" style={scrimStyle} aria-hidden="true">{#each rowStyles as rs}<i style={rs}></i>{/each}</div>
    <Header {store} {source} />
    <Subtitle {store} />
    <Answer {store} {source} />
    {#if store.mode === 'interactive'}<InputRow {store} {source} />{/if}
    <Hints {store} {source} />
    {#if canResize}
      <div class="rz" data-testid="ov-resize" role="separator" aria-orientation="horizontal" aria-label={ot('overlay.resize', store.lang)} title={ot('overlay.resize', store.lang)} ondblclick={() => source.resizeReset?.()} onpointerdown={(e) => rzDown(e, false)} onpointermove={rzMove} onpointerup={rzUp} onpointercancel={rzUp} onlostpointercapture={rzUp}></div>
      <div class="rz corner" data-testid="ov-resize-corner" role="separator" aria-label={ot('overlay.resize', store.lang)} title={ot('overlay.resize', store.lang)} onpointerdown={(e) => rzDown(e, true)} onpointermove={rzMove} onpointerup={rzUp} onpointercancel={rzUp} onlostpointercapture={rzUp}></div>
    {/if}
    {#if store.sentinel}<div class="sentinel"></div>{/if}
  </div>
{/if}
