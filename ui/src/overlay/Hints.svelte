<script lang="ts">
  import type { OverlayStore } from './store.svelte';
  import { ot, et } from './i18n';

  let { store }: { store: OverlayStore } = $props();
  const lang = $derived(store.lang);
  const k = $derived(store.keys);
</script>

<div class="foot" data-blk data-testid="foot">
  {#if store.mode !== 'interactive'}
    <div class="hints">
      {#if k.click}<span data-blk><kbd>{k.click}</kbd><span class="lbl">{ot('overlay.hint.click', lang)}</span></span>{/if}
      {#if k.ask}<span data-blk><kbd>{k.ask}</kbd><span class="lbl">{ot('overlay.hint.ask', lang)}</span></span>{/if}
      {#if k.complement}<span data-blk><kbd>{k.complement}</kbd><span class="lbl">{ot('overlay.hint.complement', lang)}</span></span>{/if}
      {#if store.scenario === 'listen' && k.mark}<span data-blk><kbd>{k.mark}</kbd><span class="lbl">{lang === 'ru' ? 'Отметить момент' : 'Mark moment'}</span></span>{/if}
      {#if store.scenario === 'run' && k.pin}<span data-blk><kbd>{k.pin}</kbd><span class="lbl">{lang === 'ru' ? 'Зафиксировать' : 'Pin'}</span></span>{/if}
      {#if store.scenario === 'listen' && k.recap}<span data-blk><kbd>{k.recap}</kbd><span class="lbl">{lang === 'ru' ? 'Что я пропустил?' : 'What did I miss?'}</span></span>{/if}
      {#if k.shot}<span data-blk><kbd>{k.shot}</kbd><span class="lbl">{ot('overlay.hint.shot', lang)}</span></span>{/if}
    </div>
  {/if}
  {#if store.audioLost}
    <div class="lost" role="alert" data-testid="audio-lost" data-blk>
      {ot('overlay.audioLost', lang)}
      {#if store.stopAfterLostMin > 0 && !store.aiIssue}{ot('overlay.audioLostAutoStop', lang, { n: store.stopAfterLostMin })}{/if}
    </div>
  {/if}
  {#if store.aiIssue}
    <div class="hints r2"><span class="toast amber warn" role="alert" data-testid="ai-down" data-blk>{et(`ai.down.${store.aiIssue}`, lang)}</span></div>
  {/if}
  <div class="hints r2">
    {#if store.toast}
      <span class="toast" role="status" data-blk>{store.toast}</span>
    {:else if store.sttDropped}
      <span class="toast amber" role="alert" data-testid="stt-dropped" data-blk>{ot('overlay.sttDropped', lang)}</span>
    {:else if store.notice}
      <span class="toast amber" role="alert" data-testid="app-notice" data-blk>{et(`error.${store.notice}` as Parameters<typeof et>[0], lang)}</span>
    {:else if store.mode === 'moving'}
      <span class="badge" role="status" data-blk>{ot('overlay.move.badge', lang, { key: k.move })}</span>
    {:else if store.holdDegraded}
      <span class="lbl warn" role="status" data-testid="hold-degraded" data-blk>{ot('overlay.hint.degraded', lang, { key: k.move })}</span>
    {:else}
      <span class="lbl plain" data-blk>{ot('overlay.hint.move', lang, { key: k.move, type: k.interactive })}</span>
    {/if}
  </div>
</div>
