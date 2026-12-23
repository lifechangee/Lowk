<script lang="ts">
  import type { OverlayStore } from './store.svelte';
  import type { OverlaySource } from './source';
  import { ot } from './i18n';

  let { store, source }: { store: OverlayStore; source: OverlaySource } = $props();
  let value = $state('');
  let el: HTMLInputElement | undefined = $state();

  $effect(() => {
    el?.focus();
    return () => (store.typing = false);
  });
  $effect(() => {
    store.typing = !!value;
  });

  function key(e: KeyboardEvent) {
    if (e.key === 'Enter' && !e.isComposing && value.trim()) {
      source.submitText(value);
      value = '';
    }
  }
</script>

<div class="inp" data-blk>
  <input data-blk bind:this={el} bind:value type="text" placeholder={ot(store.scenario === 'listen' ? 'overlay.input.lecture' : 'overlay.input.placeholder', store.lang)} autocomplete="off" spellcheck="false" onkeydown={key} />
  <kbd data-blk title={ot('overlay.hint.send', store.lang)} aria-label={ot('overlay.hint.send', store.lang)}>↵</kbd><kbd data-blk title={ot('overlay.hint.exit', store.lang)} aria-label={ot('overlay.hint.exit', store.lang)}>Esc</kbd>
</div>
