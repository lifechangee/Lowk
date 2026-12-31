<script module lang="ts">
  export const localModel = $state<{ missing: boolean; why: 'absent' | 'downloading' | 'runtime' }>({ missing: false, why: 'absent' });
</script>

<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../api';
  import { tm } from '../i18n';
  import { hrefs } from '../router.svelte';

  let { id, onnavigate }: { id: string; onnavigate?: () => void } = $props();

  const read = () => api.engineStatus()
    .then((l) => {
      const local = l.filter((e) => e.descriptor.kind === 'local');
      localModel.missing = !local.some((e) => e.installed && !e.runtime_missing);
      localModel.why = local.some((e) => e.installed && e.runtime_missing) ? 'runtime' : local.some((e) => e.installing) ? 'downloading' : 'absent';
    })
    .catch(() => { localModel.missing = false; });

  onMount(() => {
    void read();
    return api.onEngineProgress((p) => {
      if (p.engine === 'embedder') return;
      if (p.phase === 'ready' || p.phase === 'failed') void read();
      else if (localModel.why !== 'runtime') localModel.why = 'downloading';
    });
  });
</script>

{#if localModel.missing}<span class="need" data-testid="local-model-needed"><span {id}>{localModel.why === 'runtime' ? tm('m.engine.offlineRuntimeMissing') : `${tm(localModel.why === 'downloading' ? 'm.localModelDownloading' : 'm.localModelNeeded')}.`}</span> <a href={hrefs.speech} onclick={onnavigate}>{tm(localModel.why === 'absent' ? 'm.localModelGet' : 'm.engineNeeded.showProgress')}</a></span>{/if}

<style>
  .need { color: var(--tx2); font-size: 12px; line-height: 16px; min-width: 0; }
  a { color: var(--ac); }
</style>
