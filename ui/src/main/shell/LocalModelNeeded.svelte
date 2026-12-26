<script module lang="ts">
  export const localModel = $state({ missing: false });
</script>

<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../api';
  import { tm } from '../i18n';
  import { hrefs } from '../router.svelte';

  let { id, onnavigate }: { id: string; onnavigate?: () => void } = $props();

  const read = () => api.engineStatus()
    .then((l) => { localModel.missing = !l.some((e) => e.descriptor.kind === 'local' && e.installed && !e.runtime_missing); })
    .catch(() => { localModel.missing = false; });

  onMount(() => {
    void read();
    return api.onEngineProgress((p) => { if (p.phase === 'ready') void read(); });
  });
</script>

{#if localModel.missing}<span class="need" data-testid="local-model-needed"><span {id}>{tm('m.localModelNeeded')}.</span> <a href={hrefs.settings('providers')} onclick={onnavigate}>{tm('m.localModelGet')}</a></span>{/if}

<style>
  .need { color: var(--tx2); font-size: 12px; line-height: 16px; min-width: 0; }
  a { color: var(--ac); }
</style>
