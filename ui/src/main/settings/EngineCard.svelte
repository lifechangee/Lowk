<script lang="ts">
  import { onMount } from 'svelte';
  import type { EngineInfo } from '../../lib/ipc';
  import Button from '../../lib/components/Button.svelte';
  import { api } from '../api';
  import { installs } from '../installs.svelte';
  import { tm } from '../i18n';
  import ModelChip, { type ModelState } from './ModelChip.svelte';
  import ModelProgress from './ModelProgress.svelte';

  let { engine, forLocalOnly = false }: { engine: string; forLocalOnly?: boolean } = $props();

  let info = $state<EngineInfo | null>(null);
  let cpu = $state(false);
  const dl = $derived(installs.dl(engine));
  const busy = $derived(installs.active[engine] ?? false);
  const error = $derived(installs.failed[engine] ?? null);

  const refresh = async () => {
    info = (await api.engineStatus()).find((i) => i.descriptor.id === engine) ?? null;
    if (info?.installing) installs.adopt(engine, info.installing);
    cpu = !!(await api.sttDiagnostics().catch(() => null))?.cpu_fallback;
  };
  onMount(() => { installs.ensure(); });
  $effect(() => { engine; installs.ended; void refresh(); });

  const extra = $derived(info?.extra_mb ?? 0);
  const totalGb = $derived((((info?.descriptor.size_mb ?? 0) + extra) / 1000).toFixed(1));
  const needsInstall = $derived(!!info && needsEngineInstall(info.installed, extra, error !== null));
  const mst = $derived<ModelState>(busy ? (dl.view.phase === 'verifying' ? 'verifying' : 'downloading') : error !== null ? 'error' : info?.installed ? 'ready' : 'missing');
  const reason = (m: string) => (m.includes('checksum') ? tm('m.engine.errChecksum') : m.includes('network') || m.includes('Network') ? tm('m.engine.errNetwork') : tm('m.engine.errGeneric'));

  const install = () => installs.start(engine);
</script>

<script module lang="ts">
  export function needsEngineInstall(installed: boolean, missingExtraMb: number, failed: boolean): boolean {
    return !installed || missingExtraMb > 0 || failed;
  }
</script>

{#if info && info.descriptor.kind === 'local'}
  <div class="card" data-testid="engine-card">
    <div class="top">
      <b class="name">{tm(forLocalOnly ? 'm.engine.offlineTitle' : 'm.engine.title', { name: info.descriptor.name })}</b>
      <ModelChip state={mst} />
    </div>
    <ModelProgress state={mst} view={dl.view} reason={error ? reason(error) : ''} sizeMb={!info.installed ? info.descriptor.size_mb + extra : 0} />
    {#if busy}
      <div class="acts">
        <span></span>
        <Button size="sm" onclick={() => installs.cancel(engine)}>{tm('common.cancel')}</Button>
      </div>
    {:else if needsInstall}
      <p class="note" data-testid="engine-total">{forLocalOnly ? (info.installed ? tm('m.engine.whisperNote') : tm('m.engine.offlineNeedsDownload', { size: totalGb })) : extra > 0 ? tm('m.engine.needsDownloadBoth', { size: totalGb, live: (info.descriptor.size_mb / 1000).toFixed(1), corr: (extra / 1000).toFixed(1) }) : tm('m.engine.needsDownload', { size: totalGb })}</p>
      <div class="acts">
        <Button variant="primary" size="sm" onclick={install}>{error ? tm('m.engine.retry') : tm('m.engine.install', { size: totalGb })}</Button>
      </div>
      <p class="note">{tm('m.engine.license', { license: info.descriptor.license })} · {info.license_url}</p>
    {:else if info.runtime_missing}
      <p class="note msg err" role="alert" data-testid="engine-runtime-missing">{tm(forLocalOnly ? 'm.engine.offlineRuntimeMissing' : 'm.engine.runtimeMissing')}</p>
    {:else}
      <p class="note">{tm(forLocalOnly ? 'm.engine.offlineReady' : 'm.engine.ready')}</p>
      {#if cpu && !forLocalOnly}<p class="note msg" role="status" data-testid="engine-cpu-notice">{tm('m.engine.cpuNotice')}</p>{/if}
    {/if}
  </div>
{/if}

<style>
  .card { border: 1px solid var(--line); background: var(--panel); border-radius: var(--r-lg); padding: var(--s4); margin: var(--s3) 0; display: flex; flex-direction: column; gap: var(--s3); }
  .top { display: flex; justify-content: space-between; align-items: center; gap: var(--s3); min-width: 0; }
  .name { min-width: 0; font-weight: 600; overflow-wrap: anywhere; }
  .acts { display: flex; gap: var(--s2); align-items: center; justify-content: space-between; min-width: 0; }
  .msg { font-size: 12px; color: var(--tx3); }
  .msg.err { color: var(--warn); }
  .note { margin: 0; color: var(--tx3); font-size: 12px; line-height: 16px; overflow-wrap: anywhere; }
</style>
