<script lang="ts">
  import type { OverlayStore } from './store.svelte';
  import { ot } from './i18n';
  import { shortKey } from './keys';
  import { follow } from './follow';
  import { sttRefusal } from './problem';

  let { store }: { store: OverlayStore } = $props();
  const lang = $derived(store.lang);
  const listen = $derived(store.scenario === 'listen');
  const named = $derived(!listen || store.micOn || store.lines.slice(-3).some((l) => l.stream === 'me'));
</script>

<div class="sub" class:named data-blk data-testid="sub">
  {#if store.phase === 'idle'}
    <span class="wait" data-blk data-gt>{ot('overlay.start', lang, { key: shortKey(store.keys.record) })}</span>
  {:else if store.lines.length}
    <div class="hist" use:follow={{ idleMs: 4000, onBack: (ms) => store.onSubtitlesBack(ms) }} data-testid="sub-hist">
      {#each store.lines as l (l.stream + ':' + l.utt)}
        <div class="txt ln" data-utt={l.utt}>
          {#if named}<span class="spk {l.stream === 'me' ? 'me' : 'sys'}">{ot(l.stream === 'me' ? 'overlay.me' : 'overlay.system', lang)}</span>{/if}<span data-blk data-gt>{l.text}{#if l.partial}<span class="caret"></span>{/if}</span>
        </div>
      {/each}
    </div>
  {:else if sttRefusal(store)}
    <span class="wait" data-blk data-gt data-testid="stt-not-started">{ot('overlay.sttNotStarted', lang)}</span>
  {:else if store.sttLoading}
    <span class="wait" role="status" data-testid="stt-loading" data-blk data-gt>{ot('overlay.sttLoading', lang)}</span>
  {:else if !store.sttError}
    <span class="wait" data-blk data-gt>{ot('overlay.waiting', lang)}</span>
  {/if}
</div>
