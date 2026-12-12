<script lang="ts">
  import { onMount } from 'svelte';
  import { installCtrlWheel } from './wheel';
  onMount(installCtrlWheel);
  import './overlay.css';
  import type { OverlayStore } from './store.svelte';
  import type { OverlaySource } from './source';
  import { GRID_ROWS, SCRIM_TRANSITION, blockTone, cellsToStyle, registerCellProps, scrimRowStyle, textGradient, varsToStyle } from './tone';
  import { tick } from 'svelte';
    import Header from './Header.svelte';
  import Subtitle from './Subtitle.svelte';
  import Answer from './Answer.svelte';
  import MyAnswer from './MyAnswer.svelte';
  import InputRow from './InputRow.svelte';
  import Hints from './Hints.svelte';
  import Pill from './Pill.svelte';
  import { ot } from './i18n';
  import type { Scenario } from '../lib/ipc/bindings';
  const scenarios: Scenario[] = ['listen', 'assist', 'run'];
  const MIN_ANSWER_LINES = 4;

  let { store, source }: { store: OverlayStore; source: OverlaySource } = $props();
  const style = $derived(varsToStyle(store.tone, store.k, store.fontPx));
  registerCellProps();
  const scrimStyle = $derived(`${cellsToStyle(store.cells)};transition:${SCRIM_TRANSITION}`);
  const rowStyles = Array.from({ length: GRID_ROWS }, (_, r) => scrimRowStyle(r));
  let root: HTMLDivElement | undefined = $state();

  // F5: every text block (header, subtitle, answer, «Мой ответ», input, hints) picks its text colour
  // from the grid cells under it. Without a grid the global tone applies untouched.
  let first = true;
  function measure() {
    if (!root) return;
    // The very first grid paint must not fade in from the global tone (no start-up flash of the wrong colours).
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
  // Long text (`[data-gt]`: subtitle lines, answer, «Мой ответ») takes the colour of the cell behind EACH glyph:
  // a hard-stop gradient of the cell text colours, clipped to the text (see overlay.css `[data-grad]`).
  function measureText() {
    if (!root) return;
    const r = root.getBoundingClientRect();
    for (const el of root.querySelectorAll<HTMLElement>('[data-gt], [data-blk][data-mixed] .lbl, [data-blk][data-mixed]:not(:has(*))')) {
      if (!store.grid || !r.width || !r.height) {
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
  // Layout budget: the answer keeps at least MIN_ANSWER_LINES lines. Level 1 squeezes «Мой ответ» to one line, level 2
  // also hides the hint row (data-tight on .ov, see overlay.css). Idempotent: it always re-measures from the full layout,
  // synchronously, so no intermediate state is ever painted.
  function budget(): boolean {
    if (!root) return false;
    const was = root.getAttribute('data-tight');
    const body = root.querySelector<HTMLElement>('.ans .body');
    root.removeAttribute('data-tight');
    if (body) {
      const lh = parseFloat(getComputedStyle(body).lineHeight) || store.fontPx + 7;
      const short = () => body.clientHeight < MIN_ANSWER_LINES * lh - 1;
      if (short()) {
        root.setAttribute('data-tight', '1');
        if (short()) root.setAttribute('data-tight', '2');
      }
    }
    return was !== root.getAttribute('data-tight');
  }
  let raf = 0;
  let wantBudget = false;
  const later = (withBudget: boolean) => {
    wantBudget ||= withBudget;
    if (raf) return;
    raf = requestAnimationFrame(() => {
      raf = 0;
      const b = wantBudget;
      wantBudget = false;
      if (b && budget()) measure();
      measureText();
    });
  };
  const soon = () => later(true); // content or size changed
  const scrolled = () => later(false); // text moved only
  $effect(() => {
    store.grid;
    store.mode;
    store.fontPx;
    store.phase;
    store.lang;
    store.scenario;
    if (!root) return;
    void tick().then(() => {
      budget();
      measure();
      measureText();
    });
    // The budget changes the answer's size, so it must not run inside a ResizeObserver callback (the answer is
    // observed too: «loop completed with undelivered notifications»). A window resize runs it synchronously before
    // paint; an element-only resize goes through the next frame.
    const onResize = () => {
      if (budget()) measure();
      measureText();
    };
    window.addEventListener('resize', onResize);
    const ro = new ResizeObserver(() => {
      measure();
      measureText();
      soon();
    });
    ro.observe(root);
    // streamed text, new subtitle lines and scrolling move the text relative to the overlay
    const mo = new MutationObserver(soon);
    mo.observe(root, { childList: true, subtree: true, characterData: true });
    root.addEventListener('scroll', scrolled, true);
    const el = root;
    return () => {
      window.removeEventListener('resize', onResize);
      ro.disconnect();
      mo.disconnect();
      el.removeEventListener('scroll', scrolled, true);
    };
  });

  // Interactive header drag: pointer deltas in screen points; the backend moves the window.
  let drag: { x: number; y: number } | null = null;
  function down(e: PointerEvent) {
    const t = e.target as HTMLElement;
    if ((store.mode !== 'interactive' && store.mode !== 'hover') || e.button !== 0 || !t.closest('[data-drag]') || t.closest('button, .menu')) return;
    drag = { x: e.screenX, y: e.screenY };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    source.dragStart?.();
  }
  function move(e: PointerEvent) {
    if (drag) source.dragTo?.(e.screenX - drag.x, e.screenY - drag.y);
  }
  // macOS WebKit turns Ctrl+click into a context menu and dispatches no `click`. While the Ctrl hold (hover mode)
  // is the thing making the overlay clickable, a primary press on a button must still act: if the native click does
  // not arrive right after the release, fire it ourselves; never show the context menu.
  let pressBtn: HTMLElement | null = null;
  let nativeClick = false;
  function press(e: PointerEvent) {
    pressBtn = store.mode === 'hover' && e.ctrlKey ? (e.target as HTMLElement).closest('button') : null;
    nativeClick = false;
  }
  function seen() {
    nativeClick = true;
  }
  function up() {
    if (drag) source.dragEnd?.();
    drag = null;
    const b = pressBtn;
    pressBtn = null;
    if (b) setTimeout(() => nativeClick || b.click(), 40);
  }
  // Bottom edge (height) and bottom-right corner (width and height): same pointer-delta protocol as the header drag;
  // the backend resizes the native window (clamped, remembered). Only while the overlay is clickable.
  let rz: { x: number; y: number; w: boolean } | null = null;
  function rzDown(e: PointerEvent, withWidth: boolean) {
    if (e.button !== 0) return;
    rz = { x: e.screenX, y: e.screenY, w: withWidth };
    try {
      (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    } catch {
      /* synthetic pointers (QA) have no capturable id */
    }
    e.preventDefault();
    e.stopPropagation();
    source.resizeStart?.();
  }
  function rzMove(e: PointerEvent) {
    if (rz) source.resizeTo?.(rz.w ? e.screenX - rz.x : 0, e.screenY - rz.y);
  }
  function rzUp() {
    if (rz) source.resizeEnd?.();
    rz = null;
  }
  const canResize = $derived((store.mode === 'interactive' || store.mode === 'hover') && !!source.resizeStart);
  function key(e: KeyboardEvent) {
    if (e.key === 'Escape' && store.mode === 'interactive') {
      if ((e.target as HTMLElement).closest?.('.my') && store.myAnswerState === 'listening') {
        e.preventDefault();
        source.doneMyAnswer?.();
      } else source.escape?.();
    }
  }
</script>

<svelte:window onkeydown={key} />

{#if store.showPill}
  <div class="ovp" {style} style:width="100%" style:height="100%"><Pill {store} {source} /></div>
{:else}
  <div role="presentation" bind:this={root} onpointerdown={(e) => { press(e); down(e); }} onclickcapture={seen} oncontextmenu={(e) => e.preventDefault()} onpointermove={move} onpointerup={up} onpointercancel={up} class="ov" class:interactive={store.mode === 'interactive'} class:moving={store.mode === 'moving'} class:hover={store.mode === 'hover'} {style} data-mode={store.mode} data-scenario={store.scenario ?? 'none'}>
    <div class="scrim" style={scrimStyle} aria-hidden="true">{#each rowStyles as rs}<i style={rs}></i>{/each}</div>
    <Header {store} {source} />
    <Subtitle {store} />
    {#if store.scenario === null && store.phase === 'recording'}
      <div class="scenario-prompt" data-blk data-testid="scenario-prompt"><span>{ot('overlay.scenario.prompt', store.lang)}</span>{#each scenarios as item}<button type="button" onclick={() => source.setScenario(item)}>{ot(`overlay.scenario.${item}`, store.lang)}</button>{/each}</div>
    {/if}
    <Answer {store} {source} />
    {#if store.scenario === 'assist'}<MyAnswer {store} {source} />{/if}
    {#if store.mode === 'interactive'}<InputRow {store} {source} />{/if}
    <Hints {store} />
    {#if canResize}
      <div class="rz" data-testid="ov-resize" role="separator" aria-orientation="horizontal" aria-label={ot('overlay.resize', store.lang)} title={ot('overlay.resize', store.lang)} onpointerdown={(e) => rzDown(e, false)} onpointermove={rzMove} onpointerup={rzUp} onpointercancel={rzUp}></div>
      <div class="rz corner" data-testid="ov-resize-corner" role="separator" aria-label={ot('overlay.resize', store.lang)} title={ot('overlay.resize', store.lang)} onpointerdown={(e) => rzDown(e, true)} onpointermove={rzMove} onpointerup={rzUp} onpointercancel={rzUp}></div>
    {/if}
    {#if store.sentinel}<div class="sentinel"></div>{/if}
  </div>
{/if}
