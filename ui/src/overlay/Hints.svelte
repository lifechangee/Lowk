<script lang="ts">
  import type { OverlayStore } from './store.svelte';
  import type { OverlaySource } from './source';
  import { ot, type OKey } from './i18n';
  import { problems, type SettingsPage } from './problem';

  let { store, source }: { store: OverlayStore; source: OverlaySource } = $props();
  const lang = $derived(store.lang);
  const list = $derived(problems(store));
  const short = (key: string) => key.replace('Shift', '⇧').replace('Enter', '↵');
  const keys = $derived.by(() => {
    const k = store.keys;
    const typing = store.mode === 'interactive';
    const idle = store.phase === 'idle';
    const all: [string, OKey, boolean][] = [
      [k.click, 'overlay.hint.click', !typing],
      [k.move, 'overlay.hint.move', true],
      [k.ask, 'overlay.hint.ask', !idle],
      [k.mark, 'overlay.hint.mark', !idle && store.scenario === 'listen'],
      [k.complement, 'overlay.hint.complement', !idle && store.scenario !== 'listen'],
      [k.shot, 'overlay.hint.shot', !idle],
      [k.interactive, 'overlay.hint.type', !idle && !typing],
    ];
    return all.filter(([key, , on]) => key && on);
  });

  let row: HTMLDivElement | undefined = $state();
  function squeeze() {
    if (!row) return;
    row.classList.remove('tight', 'two');
    for (const c of ['tight', 'two']) if (row.scrollHeight > row.clientHeight + 2) row.classList.add(c);
  }
  $effect(() => {
    if (!row) return;
    void keys;
    void store.fontPx;
    const ro = new ResizeObserver(squeeze);
    ro.observe(row.parentElement!);
    squeeze();
    return () => ro.disconnect();
  });
</script>

{#snippet settings(page: SettingsPage)}
  <button class="tb" type="button" data-testid="open-settings" onclick={() => source.openSettings?.(page)}>{ot('overlay.answer.openSettings', lang)}</button>
{/snippet}

<div class="foot" data-blk data-testid="foot">
  {#if store.note}
    <div class="hints" data-testid="note">
      <span class="toast" class:amber={store.note.amber} role="status">{store.note.text}</span>
      {#if store.note.action === 'show'}<button class="tb" type="button" onclick={() => source.showToOthers?.(true)}>{ot('overlay.captureVisible.again', lang)}</button>
      {:else if store.note.action}{@render settings(store.note.action)}{/if}
    </div>
  {/if}
  {#each list as p (p.id)}
    <div class="hints" data-testid={p.id}>
      <span class="toast amber" role="alert">{p.text}</span>
      {#if p.settings}{@render settings(p.settings)}
      {:else if p.retry}<button class="tb" type="button" data-testid="ans-retry" onclick={() => source.ask()}>{ot('overlay.answer.retry', lang)} <kbd>{short(store.keys.ask)}</kbd></button>{/if}
    </div>
  {/each}
  {#if !store.note && !list.length}
    {#if store.mode === 'moving'}
      <div class="hints"><span class="toast amber" role="status">{ot('overlay.move.badge', lang, { key: store.keys.move })}</span></div>
    {:else}
      <div class="hints keys" bind:this={row}>
        {#each keys as [key, label] (label)}<span><kbd>{short(key)}</kbd><span class="lbl">{ot(label, lang)}</span></span>{/each}
      </div>
    {/if}
  {/if}
</div>
