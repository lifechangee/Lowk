<script lang="ts">
  import { onMount } from 'svelte';
  import type { EngineDescriptor, HwInfo, LlmProvider, LocalServer } from '../../lib/ipc';
  import SettingRow from '../../lib/components/SettingRow.svelte';
  import Select from '../../lib/components/Select.svelte';
  import TextInput from '../../lib/components/TextInput.svelte';
  import Toggle from '../../lib/components/Toggle.svelte';
  import Button from '../../lib/components/Button.svelte';
  import { api } from '../api';
  import { tm } from '../i18n';
  import { prefs } from '../state.svelte';
  import { hrefs, router } from '../router.svelte';
  import EngineCard from './EngineCard.svelte';
  import HwCard from './HwCard.svelte';
  import ModelRows from './ModelRows.svelte';
  import KeyCard from './KeyCard.svelte';

  let engines = $state<EngineDescriptor[]>([]);
  let recommended = $state('');
  let offline = $state('');
  let hw = $state<HwInfo | null>(null);
  let found = $state<LocalServer[]>([]);
  let detecting = $state(false);
  let detected = $state(false);
  let deepseekModels = $state<string[]>(['deepseek-flash', 'deepseek-v4-pro']);
  const detect = async () => {
    detecting = true;
    try { found = await api.llmDetectLocal(); } catch { found = []; }
    detecting = false;
    detected = true;
  };
  const kindName = (k: string) => (k === 'ollama' ? 'Ollama' : k === 'lmstudio' ? 'LM Studio' : 'llama-server');
  const useModel = (s: LocalServer, name: string, vision: boolean) => {
    prefs.patch({ llm: { local_base_url: s.base_url, local_model: name, ...(vision ? { local_vision_model: name } : {}) } });
  };
  onMount(async () => {
    void detect();
    void api.hwProbe().then((h) => (hw = h)).catch(() => undefined);
    engines = await api.engines();
    const status = await api.engineStatus();
    recommended = status.find((i) => i.recommended)?.descriptor.id ?? '';
    const local = status.filter((i) => i.descriptor.kind === 'local');
    offline = (local.find((i) => i.installed) ?? local[0])?.descriptor.id ?? '';
  });

  const land = (node: HTMLElement) => {
    if (router.hash !== hrefs.speech) return;
    const grown = new ResizeObserver(() => node.scrollIntoView({ block: 'start' }));
    grown.observe(node.parentElement!);
    const inputs = ['wheel', 'pointerdown', 'keydown'];
    const stop = () => { grown.disconnect(); inputs.forEach((e) => removeEventListener(e, stop)); };
    inputs.forEach((e) => addEventListener(e, stop));
    return { destroy: stop };
  };

  const llm = $derived(prefs.value.llm ?? {});
  const localMain = $derived(llm.provider === 'ollama' || llm.provider === 'lmstudio' || llm.provider === 'llama_server');
  const engineId = $derived(prefs.value.stt?.engine || recommended);
  const engine = $derived(engines.find((e) => e.id === engineId));
  const providers: LlmProvider[] = ['openrouter', 'deepseek', 'ollama', 'lmstudio', 'llama_server', 'custom'];
  const savedModel = $derived(llm.model ?? '');
  const savedSummaryModel = $derived(llm.summary_model ?? '');
  const savedPinned = $derived(llm.pinned_provider ?? '');
  const savedLocalUrl = $derived(llm.local_base_url ?? '');
  const savedLocalModel = $derived(llm.local_model ?? '');
  const savedVisionModel = $derived(llm.vision_model ?? '');
  const savedLocalVision = $derived(llm.local_vision_model ?? '');
  let model = $derived(savedModel);
  let summaryModel = $derived(savedSummaryModel);
  let pinned = $derived(savedPinned);
  let localUrl = $derived(savedLocalUrl);
  let localModel = $derived(savedLocalModel);
  let visionModel = $derived(savedVisionModel);
  let localVision = $derived(savedLocalVision);
  const saveModel = () => {
    model = model.trim() || savedModel;
    prefs.patch({ llm: { model } });
  };
  const saveSummaryModel = () => {
    summaryModel = summaryModel.trim() || savedSummaryModel;
    prefs.patch({ llm: { summary_model: summaryModel } });
  };
  const pickEngine = (id: string) => {
    const e = engines.find((x) => x.id === id);
    prefs.patch({ stt: e?.kind === 'cloud' ? { engine: id, cloud_vendor: id } : { engine: id } });
  };
  const sizeLabel = (e: EngineDescriptor) => (e.kind === 'cloud' ? tm('m.cloud') : `${tm('m.local')} · ${(e.size_mb / 1000).toFixed(1)} GB`);
  const chooseProvider = (provider: LlmProvider) => {
    prefs.patch({ llm: { provider } });
    if (provider === 'deepseek') void api.llmModels().then((models) => { if (models.length) deepseekModels = models; }).catch(() => undefined);
  };
  $effect(() => { if (llm.provider === 'deepseek') void api.llmModels().then((models) => { if (models.length) deepseekModels = models; }).catch(() => undefined); });
</script>

<h2>{tm('m.set.llm')}</h2>
<SettingRow label={tm('m.llmProvider')} hint={localMain ? tm('m.localContextHint') : undefined}>
  <Select label={tm('m.llmProvider')} value={llm.provider ?? 'openrouter'} options={providers.map((p) => ({ value: p, label: p === 'openrouter' ? 'OpenRouter' : p === 'deepseek' ? tm('m.deepseekDirect') : p === 'ollama' ? 'Ollama' : p === 'lmstudio' ? 'LM Studio' : p === 'llama_server' ? 'llama-server' : tm('m.customEndpoint') }))} onchange={chooseProvider} />
</SettingRow>
<SettingRow label={tm('m.llmModel')} hint={tm('m.llmModelHint')}>
  <TextInput bind:value={model} mono label={tm('m.llmModel')} suggestions={llm.provider === 'deepseek' ? deepseekModels : undefined} onchange={saveModel} />
</SettingRow>
<SettingRow label={tm('m.visionModel')} hint={tm('m.visionModelHint')}>
  <TextInput bind:value={visionModel} mono label={tm('m.visionModel')} onchange={() => prefs.patch({ llm: { vision_model: (visionModel = visionModel.trim()) } })} />
</SettingRow>
<SettingRow label={tm('m.localVisionModel')} hint={tm('m.localVisionModelHint')}>
  <TextInput bind:value={localVision} mono label={tm('m.localVisionModel')} onchange={() => prefs.patch({ llm: { local_vision_model: (localVision = localVision.trim()) } })} />
</SettingRow>
<SettingRow label={tm('m.reasoning')} hint={tm('m.reasoningHint')}>
  <Toggle checked={llm.reasoning ?? false} label={tm('m.reasoning')} onchange={(v) => prefs.patch({ llm: { reasoning: v } })} />
</SettingRow>
<SettingRow label={tm('m.presend')} hint={tm('m.presendHint')}>
  <Toggle checked={llm.presend ?? true} label={tm('m.presend')} onchange={(v) => prefs.patch({ llm: { presend: v } })} />
</SettingRow>
{#if llm.provider === 'openrouter' || !llm.provider}
  <SettingRow label={tm('m.noDataCollection')} hint={tm('m.noDataCollectionHint')}>
    <Toggle checked={llm.data_collection_deny ?? true} label={tm('m.noDataCollection')} onchange={(v) => prefs.patch({ llm: { data_collection_deny: v } })} />
  </SettingRow>
{/if}
<SettingRow label={tm('summary.settings.model')} hint={tm('summary.settings.modelHint')}>
  <TextInput bind:value={summaryModel} mono label={tm('summary.settings.model')} onchange={saveSummaryModel} />
</SettingRow>
{#if llm.provider === 'openrouter' || !llm.provider}
  <SettingRow label={tm('summary.settings.pinned')} hint={tm('summary.settings.pinnedHint')}>
    <TextInput bind:value={pinned} mono label={tm('summary.settings.pinned')} placeholder={tm('summary.settings.pinnedAuto')} onchange={() => prefs.patch({ llm: { pinned_provider: (pinned = pinned.trim()) || null, pinned_model: null } })} />
  </SettingRow>
{/if}
<div class="detect" data-testid="local-detect">
  <div class="detect-head">
    <strong>{tm('m.detectTitle')}</strong>
    <Button size="sm" icon="refresh" disabled={detecting} onclick={detect}>{detecting ? tm('m.detecting') : tm('m.detectLocal')}</Button>
  </div>
  {#if detected && found.length === 0}
    <p class="empty" data-testid="local-empty">{tm('m.detectEmpty')}
      <a href="https://ollama.com/download" target="_blank" rel="noreferrer">Ollama</a> ·
      <a href="https://lmstudio.ai" target="_blank" rel="noreferrer">LM Studio</a></p>
  {/if}
  {#each found as s (s.base_url)}
    <div class="server" data-testid="local-server" data-kind={s.kind}>
      <span class="sname">{kindName(s.kind)} <code>{s.base_url}</code></span>
      {#if s.models.length === 0}<span class="muted">{tm('m.detectNoModels')}</span>{/if}
      {#each s.models as m (m.name)}
        <span data-testid="local-model"><Button size="sm" onclick={() => useModel(s, m.name, m.vision)}>{m.name}{m.vision ? ' · ' + tm('m.detectVision') : ''}</Button></span>
      {/each}
    </div>
  {/each}
</div>
<SettingRow label={tm('summary.settings.localUrl')} hint={tm('summary.settings.localUrlHint')}>
  <TextInput bind:value={localUrl} mono label={tm('summary.settings.localUrl')} placeholder="http://localhost:11434/v1" onchange={() => prefs.patch({ llm: { local_base_url: (localUrl = localUrl.trim()) } })} />
</SettingRow>
<SettingRow label={tm('summary.settings.localModel')} hint={localMain ? undefined : tm('m.localContextHint')}>
  <TextInput bind:value={localModel} mono label={tm('summary.settings.localModel')} onchange={() => prefs.patch({ llm: { local_model: (localModel = localModel.trim()) } })} />
</SettingRow>
<KeyCard provider="openrouter" title={tm('settings.apiKey')} placeholder="sk-or-v1-…" />
<KeyCard provider="deepseek" title={tm('settings.deepseekKey')} placeholder="sk-…" note={tm('m.deepseekKeyHint')} />

<h2 class="gap">{tm('m.models.title')}</h2>
<ModelRows />
<h2 class="gap">{tm('m.hw.title')}</h2>
<HwCard {hw} />

<h2 class="gap" use:land>{tm('m.set.stt')}</h2>
<SettingRow label={tm('settings.stt')} hint={engine ? sizeLabel(engine) : undefined}>
  <Select label={tm('settings.stt')} value={engineId} options={engines.map((e) => ({ value: e.id, label: e.name }))} onchange={pickEngine} />
</SettingRow>
{#if engine?.kind === 'local'}
  <EngineCard engine={engine.id} />
{:else if engine?.kind === 'cloud'}
  <KeyCard provider="stt-cloud" title={tm('m.sttKey', { vendor: engine.name })} placeholder={tm('m.sttKeyPlaceholder')} note={tm('m.sttCloudNote')} />
  {#if offline}<EngineCard engine={offline} forLocalOnly />{/if}
{/if}

<style>
  h2 { font: 600 var(--fs-lg) var(--font); margin: 0 0 var(--s2); }
  .gap { margin-top: var(--s8); }
  .detect { display: grid; gap: var(--s2); margin: var(--s3) 0; padding: var(--s3); border: 1px solid var(--line); border-radius: var(--r); }
  .detect-head { display: flex; justify-content: space-between; align-items: center; gap: var(--s2); }
  .server { display: flex; flex-wrap: wrap; align-items: center; gap: var(--s2); }
  .empty, .muted { margin: 0; opacity: 0.75; }
</style>
