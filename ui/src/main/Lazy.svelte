<script lang="ts">
  import type { Component } from 'svelte';
  import { tm } from './i18n';
  import { LOADING_DELAY_MS, loadView, peekView, type Loader } from './lazy';

  let { load, silent = false, ...rest }: { load: Loader; silent?: boolean; [k: string]: unknown } = $props();

  let version = $state(0);
  let slow = $state(false);
  let failed = $state(false);
  const view = $derived(version >= 0 ? peekView(load) : undefined);

  $effect(() => {
    const l = load;
    slow = false;
    failed = false;
    if (peekView(l)) return;
    let live = true;
    const timer = setTimeout(() => { if (live) slow = true; }, LOADING_DELAY_MS);
    loadView(l).then(() => { if (live) version++; }, () => { if (live) failed = true; }).finally(() => clearTimeout(timer));
    return () => { live = false; clearTimeout(timer); };
  });
</script>

{#if view}
  {@const View = view as Component<Record<string, unknown>>}
  <View {...rest} />
{:else if failed}
  <div class="lz" role="alert" data-testid="lazy-error">
    <span>{tm('main.lazy.failed')}</span>
    <button class="rl" onclick={() => location.reload()}>{tm('main.lazy.reload')}</button>
  </div>
{:else if slow && !silent}
  <div class="lz" role="status" aria-label={tm('main.lazy.loading')} data-testid="lazy-loading"><i class="spin"></i></div>
{/if}

<style>
  .lz { display: flex; align-items: center; justify-content: center; gap: var(--s3); height: 100%; min-height: 96px; color: var(--tx2); font-size: 13px; }
  .spin { width: 16px; height: 16px; border-radius: 50%; border: 2px solid currentColor; border-top-color: transparent; animation: lzspin 0.9s linear infinite; }
  .rl { all: unset; cursor: pointer; color: var(--ac); font-weight: 600; }
  .rl:hover, .rl:focus-visible { text-decoration: underline; }
  @keyframes lzspin { to { transform: rotate(360deg); } }
  @media (prefers-reduced-motion: reduce) { .spin { animation: none; } }
</style>
