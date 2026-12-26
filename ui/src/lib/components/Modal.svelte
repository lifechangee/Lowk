<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon from './Icon.svelte';
  type Props = { open: boolean; title?: string; width?: number; align?: 'top' | 'center'; closeLabel: string; onclose: () => void; children: Snippet; footer?: Snippet };
  let { open, title, width = 480, align = 'center', closeLabel, onclose, children, footer }: Props = $props();
  let node: HTMLElement | undefined;
  let back: Element | null = null;
  const FOCUSABLE = 'a[href], button, input, select, textarea, summary, [tabindex]';
  const reachable = (el: HTMLElement) => el.tabIndex >= 0 && !el.matches(':disabled') && el.getClientRects().length > 0;
  const onTop = () => [...document.querySelectorAll('[role=dialog][aria-modal=true]')].at(-1) === node;

  function giveBack(from: Element | null) {
    for (let n = from; n && n !== document.body; n = n.parentElement) {
      const to = [n, ...n.querySelectorAll(FOCUSABLE)].find((el): el is HTMLElement => el instanceof HTMLElement && el.matches(FOCUSABLE) && reachable(el));
      if (to) return to.focus();
    }
  }

  $effect.pre(() => { if (open) back = document.activeElement; });

  function hold(el: HTMLElement) {
    node = el;
    queueMicrotask(() => { if (!el.contains(document.activeElement)) el.focus(); });
    return {
      destroy() {
        const at = document.activeElement;
        if ((at === document.body || el.contains(at)) && back?.isConnected) giveBack(back);
      },
    };
  }

  function tab(e: KeyboardEvent) {
    if (!node) return;
    const els = [...node.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(reachable);
    const n = els.length;
    const i = els.indexOf(document.activeElement as HTMLElement);
    const to = i < 0 ? (e.shiftKey ? n - 1 : 0) : (i + (e.shiftKey ? n - 1 : 1)) % n;
    e.preventDefault();
    (els[to] ?? node).focus();
  }

  function key(e: KeyboardEvent) {
    if (!open || e.defaultPrevented || !onTop()) return;
    if (e.key === 'Tab') tab(e);
    else if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); onclose(); }
  }
</script>

<svelte:window onkeydown={key} />

{#if open}
  <div class="scrim" role="presentation" class:top={align === 'top'} onclick={(e) => e.target === e.currentTarget && onclose()}>
    <div class="modal" style:width="min({width}px, calc(100% - 32px))" role="dialog" aria-modal="true" aria-label={title} tabindex="-1" use:hold>
      {#if title}
        <div class="mh"><b class="lbl">{title}</b><button class="x" aria-label={closeLabel} onclick={onclose}><Icon name="close" size={14} /></button></div>
      {/if}
      <div class="mb">{@render children()}</div>
      {#if footer}<div class="mf">{@render footer()}</div>{/if}
    </div>
  </div>
{/if}

<style>
  .scrim { position: fixed; inset: 0; background: rgba(0, 0, 0, 0.45); display: flex; justify-content: center; align-items: center; z-index: 50; }
  .top { align-items: flex-start; padding-top: 96px; }
  .modal { background: var(--panel); border: 1px solid var(--line); border-radius: var(--r-xl); box-shadow: var(--sh); max-height: calc(100vh / var(--z, 1) - 48px); display: flex; flex-direction: column; overflow: hidden; }
  .modal:focus { outline: none; }
  .mh { display: flex; justify-content: space-between; align-items: center; gap: var(--s3); padding: var(--s4) var(--s6) 0; }
  .mh b { font-size: 16px; line-height: 24px; }
  .x { all: unset; cursor: pointer; width: 28px; height: 28px; display: grid; place-items: center; border-radius: var(--r); color: var(--tx2); flex: none; }
  .x:hover { background: var(--hv); color: var(--tx); }
  .x:focus-visible { outline: 2px solid var(--focus); }
  .mb { padding: var(--s4) var(--s6) var(--s6); overflow: auto; min-height: 0; }
  .mf { padding: var(--s3) var(--s6); border-top: 1px solid var(--line); display: flex; gap: var(--s2); justify-content: flex-end; }
</style>
