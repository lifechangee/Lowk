<script lang="ts">
  // A finished call: tabs Transcript / Summary / Questions to AI / Screenshots / Sources; page actions in the ⋯ menu.
  import { onMount, tick } from 'svelte';
  import type { AppError, QaOrigin, SourceRef, LlmProviderStatus, RetxStatus, Settings } from '../../lib/ipc';
  import Button from '../../lib/components/Button.svelte';
  import Icon from '../../lib/components/Icon.svelte';
  import Menu from '../../lib/components/Menu.svelte';
  import SourceLabel from '../../lib/components/SourceLabel.svelte';
  import Tabs from '../../lib/components/Tabs.svelte';
  import Tag from '../../lib/components/Tag.svelte';
  import InlineTitle from '../shell/InlineTitle.svelte';
  import { tPlural } from '../../lib/i18n/locale.svelte';
  import { api, CommandError, folderKey, type CallDetail } from '../api';
  import { appErrorText, errText } from '../errors';
  import { clock, download, duration, fullDate, langTag } from '../fmt';
  import { tm } from '../i18n';
  import Md from '../Md.svelte';
  import CallMissing from './CallMissing.svelte';
  import { hrefs, router } from '../router.svelte';
  import { pickLine } from '../search/util';
  import { summaryRoute } from './summary-route';
  import QaCards from './QaCards.svelte';
  import RunResult from './RunResult.svelte';
  import { chatText } from './meeting';
  import { pointsMarkdown, reviewText } from './review';
  import { library, ui } from '../state.svelte';

  let { id, at = null, match = null }: { id: string; at?: number | null; match?: string | null } = $props();

  let detail = $state<CallDetail | null>(null);
  let preview = $state<string | null>(null);
  let images = $state<Record<string, string>>({});
  let requested = new Set<string>();
  function observeShot(node: HTMLElement, relPath: string) {
    const cid = id;
    const observer = new IntersectionObserver((entries) => {
      if (!entries.some((entry) => entry.isIntersecting)) return;
      observer.disconnect();
      if (requested.has(relPath)) return;
      requested.add(relPath);
      void api.callImage(cid, relPath).then((url) => {
        if (cid === id) images[relPath] = url;
      }).catch(() => {});
    });
    observer.observe(node);
    return { destroy: () => observer.disconnect() };
  }
  /** The load finished: no such call (`missing`) or a read error (`loadError`). */
  let missing = $state(false);
  let loadError = $state('');
  let md = $state('');
  let showProps = $state(false);
  let renaming = $state(false);
  const title = $derived(library.call(id)?.title ?? detail?.meta.title ?? '');
  let provider = $state<LlmProviderStatus | null>(null);
  let llmSettings = $state<Settings['llm'] | null>(null);
  let body: HTMLElement | undefined = $state();
  let hitIdx = $state<number | null>(null);

  let readableProgress = $state<{step: number; total: number} | null>(null);
  let readablePhase = $state<'idle' | 'generating' | 'error'>('idle');
  let readableError = $state('');
  // ---- summary ----
  let sum = $state<{ phase: 'idle' | 'streaming' | 'error'; text: string; error: AppError | null; step?: number; total?: number }>({ phase: 'idle', text: '', error: null });
  // ---- re-transcription of the saved audio ----
  let retx = $state<RetxStatus | null>(null);

  $effect(() => {
    const cid = id;
    detail = null;
    images = {};
    requested = new Set();
    preview = null;
    missing = false;
    loadError = '';
    sum = { phase: 'idle', text: '', error: null };
    readablePhase = 'idle';
    retx = null;
    api.retxStatus(cid).then((s) => { if (cid === id) retx = s; }).catch(() => (retx = null));
    api.callGet(cid).then((d) => { if (cid !== id) return; detail = d; missing = d === null; }).catch((e) => { if (cid === id) loadError = errText(e); });
    api.llmProviderStatus().then((p) => (provider = p)).catch(() => (provider = null));
    api.settingsGet().then((s) => (llmSettings = s.llm)).catch(() => (llmSettings = null));
  });
  const summaryNotice = $derived.by(() => {
    if (!detail || !llmSettings) return null;
    const folder = library.folder(folderKey(detail.meta.folder));
    return summaryRoute(llmSettings, folder?.allow_cloud ?? true, provider?.pinned_provider);
  });
  $effect(() => {
    if (ui.callTab === 'md' && detail) api.exportMarkdown(detail.meta.id).then((t) => (md = t));
  });
  // A search hit / source label opens the call at a minute: scroll to the nearest preceding line and flash it.
  function focusLine(t: number, m: string | null) {
    ui.callTab = 'transcript';
    void tick().then(() => {
      if (!detail) return;
      const best = pickLine(detail.transcript, t, m);
      hitIdx = best;
      body?.querySelector<HTMLElement>(`[data-line="${best}"]`)?.scrollIntoView({ block: 'center' });
      setTimeout(() => { if (hitIdx === best) hitIdx = null; }, 2600);
    });
  }
  $effect(() => {
    const t = at;
    if (t === null || !detail) return;
    focusLine(t, match);
  });

  onMount(() =>
    api.onSummaryEvent((e) => {
      if (e.call !== id) return;
      if (e.type === 'readable_progress') { readableProgress = { step: e.step, total: e.total }; return; }
      if (e.type === 'start') sum = { phase: 'streaming', text: '', error: null };
      else if (e.type === 'progress') { sum.step = e.step; sum.total = e.total; }
      else if (e.type === 'delta') sum.text += e.text;
      else if (e.type === 'done') {
        sum = { phase: 'idle', text: '', error: null };
        if (detail) detail.summary = e.summary.md;
        void library.reload();
      } else if (e.error.code === 'llm_cancelled') sum = { phase: 'idle', text: '', error: null };
      else sum = { phase: 'error', text: '', error: e.error };
    }),
  );

  onMount(() =>
    api.onRetxEvent((e) => {
      if (e.call !== id || !retx) return;
      if (e.type === 'start') retx = { ...retx, running: true, paused: false, done_s: 0, total_s: e.total_s };
      else if (e.type === 'progress') retx = { ...retx, running: true, done_s: e.done_s, total_s: e.total_s };
      else if (e.type === 'paused') retx = { ...retx, paused: true };
      else if (e.type === 'resumed') retx = { ...retx, paused: false };
      else if (e.type === 'cancelled') { retx = { ...retx, running: false, paused: false }; ui.notify(tm('m.retx.cancelled')); }
      else if (e.type === 'error') { retx = { ...retx, running: false, paused: false }; ui.notify(retxErrText(e.error)); }
      else if (e.type === 'done') {
        retx = { ...retx, running: false, paused: false };
        ui.notify(tm('m.retx.done'));
        const cid = id;
        void api.callGet(cid).then((d) => { if (cid === id) detail = d; });
        void api.retxStatus(cid).then((s) => { if (cid === id) retx = s; });
        void library.reload();
      }
    }),
  );
  /** Specific wording for the errors a re-transcription can end with; anything else uses the common text. */
  function retxErrText(e: AppError): string {
    if (e.code === 'not_found') return tm('m.retx.noAudio');
    if (e.code === 'local_only_blocked') return tm('m.retx.localOnly');
    if (e.code === 'api_key_missing') return tm('m.retx.noKey');
    if (e.code === 'session_busy') return tm('m.retx.busy');
    return appErrorText(e);
  }
  async function retxStart() {
    if (!detail || !retx || retx.running) return;
    retx = { ...retx, running: true, paused: false, done_s: 0, total_s: 0 };
    try { await api.retxStart(detail.meta.id); } catch (e) {
      retx = { ...retx, running: false };
      ui.notify(e instanceof CommandError ? retxErrText(e.app) : tm('error.unknown'));
    }
  }
  const retxCancel = () => detail && void api.retxCancel(detail.meta.id);
  async function retxRestore() {
    if (!detail || !retx) return;
    const live = retx.revisions.find((r) => r.kind === 'live');
    if (!live) return;
    const cid = detail.meta.id;
    try {
      await api.retxRestore(cid, live.rev);
      ui.notify(tm('m.retx.restored'));
      detail = await api.callGet(cid);
      retx = await api.retxStatus(cid);
      await library.reload();
    } catch (e) { ui.notify(errText(e)); }
  }
  const retxPct = $derived(retx && retx.total_s > 0 ? Math.min(100, Math.round((retx.done_s / retx.total_s) * 100)) : 0);

  async function makeReadable() {
    if (!detail || readablePhase === 'generating') return;
    const cid = detail.meta.id;
    readableProgress = null;
    readablePhase = 'generating';
    try {
      const text = await api.llmReadableText(cid);
      if (cid === id && detail) { detail.readable_text = text; readablePhase = 'idle'; }
      void library.reload();
    } catch (e) {
      if (cid === id) { if ((e as {code?: string}).code === 'llm_cancelled') readablePhase = 'idle'; else { readableError = errText(e); readablePhase = 'error'; } }
    }
  }
  async function copyReadable() {
    if (detail?.readable_text) {
      try { await navigator.clipboard.writeText(detail.readable_text); ui.notify(tm('summary.copied')); }
      catch { ui.notify(tm('summary.copyFailed')); }
    }
  }

  async function summarize() {
    if (!detail || sum.phase === 'streaming') return;
    ui.callTab = 'summary';
    sum = { phase: 'streaming', text: '', error: null };
    try { await api.llmSummarize(detail.meta.id); } catch (e) { sum = { phase: 'error', text: '', error: e instanceof Error && 'app' in e ? (e as { app: AppError }).app : { code: 'unknown' } }; }
  }
  const cancelSummary = () => detail && void api.llmSummarizeCancel(detail.meta.id);

  async function doExport() {
    if (detail) download(`${detail.meta.title}.md`, await api.exportMarkdown(detail.meta.id));
  }
  async function trashCall() {
    if (!detail) return;
    await api.callTrash(detail.meta.id);
    await library.reload();
    ui.notify(tm('m.movedToTrash'));
    router.go(hrefs.folder(folderKey(detail.meta.folder)));
  }
  function moveCall() {
    const r = document.querySelector('[data-testid=call-menu]')?.getBoundingClientRect();
    if (detail) ui.openMove(detail.meta.id, r?.right ?? 600, r?.bottom ?? 120);
  }
  async function copySummary() {
    if (detail?.summary) { try { await navigator.clipboard.writeText(detail.summary); ui.notify(tm('summary.copied')); } catch { ui.notify(tm('summary.copyFailed')); } }
  }

  const speaker = (s: 'me' | 'system') => (s === 'me' ? tm('main.speakerMe') : tm('main.speakerSystem'));
  type Item = { at: number; kind: 'line'; i: number } | { at: number; kind: 'qa'; i: number } | { at: number; kind: 'shot'; i: number };
  const timeline = $derived.by<Item[]>(() => {
    if (!detail) return [];
    const items: Item[] = [
      ...detail.transcript.map((u, i): Item => ({ at: u.at_s, kind: 'line', i })),
      ...detail.qa.map((q, i): Item => ({ at: q.at_s + 0.1, kind: 'qa', i })),
      ...detail.shots.map((s, i): Item => ({ at: s.at_s + 0.2, kind: 'shot', i })),
    ];
    return items.sort((a, b) => a.at - b.at);
  });
  const sources = $derived(detail?.sources ?? []);
  const withheld = $derived((detail?.qa ?? []).reduce((n, q) => n + (q.withheld ?? 0), 0));
  const byKind = (k: SourceRef['kind']) => sources.filter((s) => s.kind === k);

  const hasSummary = $derived(!!detail?.summary);
  // Assist: the result tab is «Разбор вопросов» (main points + every question with the hint and my answer);
  // «Вопросы к AI» is merged into it. Other scenarios keep «Саммари» and «Вопросы к AI».
  const assist = $derived(detail?.scenario === 'assist');
  const points = $derived(pointsMarkdown(sum.phase === 'streaming' ? sum.text : detail?.summary));
  const reviewLabels = () => ({
    title: tm('review.tab'), points: tm('review.points'), questions: tm('review.questions'), hint: tm('m.aiHint'),
    myAnswer: tm('m.myAnswer'), noAnswer: tm('review.noAnswer'), origin: (o: QaOrigin) => tm(`review.origin.${o}`),
  });
  async function copyReview() {
    if (!detail) return;
    try { await navigator.clipboard.writeText(reviewText(detail.meta.title, detail.summary, detail.qa, reviewLabels(), clock)); ui.notify(tm('summary.copied')); }
    catch { ui.notify(tm('summary.copyFailed')); }
  }
  // Run: the result tab is «Итоги встречи» (decisions, tasks, open questions, pinned items) with a chat-ready copy.
  const run = $derived(detail?.scenario === 'run');
  async function copyForChat() {
    if (!detail) return;
    try { await navigator.clipboard.writeText(chatText(detail.meta.title, fullDate(detail.meta.started), detail.summary, { title: tm('meeting.tab') })); ui.notify(tm('meeting.copied')); }
    catch { ui.notify(tm('summary.copyFailed')); }
  }
  $effect(() => { if (assist && ui.callTab === 'qa') ui.callTab = 'summary'; });
  const tabs = $derived([
    { id: 'transcript' as const, label: tm('main.transcript') },
    { id: 'readable' as const, label: 'Читаемый текст' },
    { id: 'summary' as const, label: assist ? tm('review.tab') : run ? tm('meeting.tab') : tm('main.summary') },
    ...(assist ? [] : [{ id: 'qa' as const, label: tm('main.aiQuestions'), count: detail?.qa.length ?? 0 }]),
    { id: 'shots' as const, label: tm('main.screenshots'), count: detail?.shots.length ?? 0 },
    { id: 'sources' as const, label: tm('main.sources'), count: sources.length },
  ]);
  const bold = (s: string): { b: boolean; t: string }[] => s.split(/\*\*(.+?)\*\*/g).map((t, i) => ({ b: i % 2 === 1, t })).filter((x) => x.t);
</script>

{#snippet answer(text: string)}{#each bold(text) as p, i (i)}{#if p.b}<b>{p.t}</b>{:else}{p.t}{/if}{/each}{/snippet}
{#snippet srcs(list: SourceRef[] | undefined, held: number | undefined)}
  {#if (list?.length ?? 0) > 0 || (held ?? 0) > 0}
    <div class="srcs" data-testid="answer-sources">
      <span class="sl lbl">{tm('main.basedOn')}</span>
      {#each list ?? [] as s, i (i)}<SourceLabel source={s} />{/each}
      {#if (held ?? 0) > 0}<span class="held lbl" title={tm('source.withheldHint')}><Icon name="shield" size={12} />{tPlural('source.withheld', held ?? 0)}</span>{/if}
    </div>
  {/if}
{/snippet}

{#if detail}
  <div class="page">
    <div class="cin chead">
      <div class="row1">
        <div class="hd">
          <InlineTitle value={title} bind:editing={renaming} testid="call-title" onsave={async (t) => { const ok = await library.rename('call', id, t); if (ok && detail) detail.meta.title = t; return ok; }} />
          <div class="meta">
            <span>{fullDate(detail.meta.started)}</span><i class="d"></i><span>{duration(detail.meta.duration_s)}</span>
            {#if detail.meta.sources.system}<i class="d"></i><span class="lbl mx">{detail.meta.sources.system}</span>{/if}
            <i class="d"></i><span>{langTag(detail.meta.languages)}</span>
          </div>
        </div>
        <Menu label={tm('main.callMenu')} testid="call-menu" items={[
          { id: 'props', label: showProps ? tm('main.hideProps') : tm('main.showProps'), icon: 'info', onselect: () => (showProps = !showProps) },
          { id: 'md', label: tm('main.exportMd'), icon: 'doc', onselect: () => (ui.callTab = 'md') },
          { id: 'export', label: tm('main.export'), icon: 'download', onselect: doExport },
          ...(retx?.has_audio && !retx.running ? [{ id: 'retx', label: tm('m.retx.title'), icon: 'refresh' as const, onselect: retxStart }] : []),
          { sep: true },
          { id: 'rename', label: tm('m.rename'), icon: 'pencil', onselect: () => (renaming = true) },
          { id: 'move', label: tm('m.moveTo'), icon: 'folder', onselect: moveCall },
          { id: 'trash', label: tm('m.moveToTrash'), icon: 'trash', danger: true, onselect: trashCall },
        ]} />
      </div>
      {#if retx?.has_audio}
        <div class="retx" data-testid="retx-bar">
          {#if retx.running}
            <div class="rp" role="status">
              <span class="lbl rt" data-testid="retx-state">{retx.paused ? tm('m.retx.paused') : retx.total_s > 0 ? tm('m.retx.progress', { done: clock(retx.done_s), total: clock(retx.total_s), pct: retxPct }) : tm('m.retx.starting')}</span>
              <span class="bar" role="progressbar" aria-label={tm('m.retx.title')} aria-valuemin="0" aria-valuemax="100" aria-valuenow={retxPct} data-testid="retx-progress"><i style:width="{retxPct}%"></i></span>
            </div>
            <Button size="sm" onclick={retxCancel}>{tm('common.cancel')}</Button>
          {:else}
            <Button size="sm" icon="refresh" onclick={retxStart}>{tm('m.retx.title')}</Button>
            {#if retx.rev > 1}
              <span class="lbl rt" data-testid="retx-rev">{tm('m.retx.revision', { rev: retx.rev })}</span>
              {#if retx.revisions.some((r) => r.kind === 'live')}<button class="lk rb" type="button" data-testid="retx-restore" onclick={retxRestore}>{tm('m.retx.restore')}</button>{/if}
            {:else}
              <span class="lbl rt">{tm('m.retx.hint')}</span>
            {/if}
          {/if}
        </div>
      {/if}
      {#if showProps}
        <dl class="props" data-testid="call-props">
          <div><dt>{tm('settings.source')}</dt><dd class="lbl">{detail.meta.sources.system ?? '—'}</dd></div>
          <div><dt>{tm('m.languages')}</dt><dd class="lbl">{langTag(detail.meta.languages)}</dd></div>
          <div><dt>{tm('settings.stt')}</dt><dd class="lbl">{detail.meta.stt_engine ?? '—'}</dd></div>
          <div><dt>{tm('settings.answers')}</dt><dd class="lbl">{detail.model}</dd></div>
        </dl>
      {/if}
    </div>

    <Tabs {tabs} value={ui.callTab === 'md' ? 'transcript' : ui.callTab} label={detail.meta.title} onselect={(t) => (ui.callTab = t)} />

    <div class="doc" bind:this={body}>
      <div class="cin">
        {#if ui.callTab === 'transcript'}
          {#each timeline as it (it.kind + it.i)}
            {#if it.kind === 'line'}
              {@const u = detail.transcript[it.i]!}
              <div class="ln" class:sys={u.speaker === 'system'} class:hit={hitIdx === it.i} data-line={it.i}><span class="ts">{clock(u.at_s)}</span><span class={u.speaker === 'me' ? 'sp-me' : 'sp-sys'}>{u.marker ? '◆' : speaker(u.speaker)}</span><span class="tx">{u.text}</span></div>
            {:else if it.kind === 'qa'}
              {@const q = detail.qa[it.i]!}
              <div class="qa ind">
                <div class="q"><Icon name="sparkle" size={12} /><span class="lbl">{tm('m.aiHint')} · {q.template} · {clock(q.at_s)}</span></div>
                <p>{@render answer(q.answer)}</p>
                {@render srcs(q.sources, q.withheld)}
                {#if q.my_answer}<div class="mine"><div class="q"><span class="lbl">{tm('m.myAnswer')}{q.my_answer_at_s !== null ? ' · ' + clock(q.my_answer_at_s) : ''}</span></div><i>«{q.my_answer}»</i></div>{/if}
              </div>
            {:else}
              {@const s = detail.shots[it.i]!}
              <div class="shot ind"><button class="im" type="button" use:observeShot={s.rel_path} onclick={() => preview = images[s.rel_path] ?? null} aria-label={s.title}>{#if images[s.rel_path]}<img src={images[s.rel_path]} alt={s.title} />{:else}{s.title}{/if}</button><div class="cp"><Tag text={tm('m.screenshot')} /><span class="lbl">{clock(s.at_s)} · {s.caption}</span></div></div>
            {/if}
          {/each}
          {#if timeline.length === 0}<p class="empty">{tm('m.emptyTranscript')}</p>{/if}
        {:else if ui.callTab === 'readable'}
          <div class="sumbox" data-testid="readable-tab">
            {#if summaryNotice?.kind === 'blocked'}<small class="note warnl">{tm('summary.route.blocked')}</small>{/if}
            {#if readablePhase === 'generating'}
              <Button size="sm" disabled>{detail.readable_text ? "Обновить" : "Подготовить"}</Button><div role="status"><i class="spin"></i> Обрабатываю… {#if readableProgress}часть {readableProgress.step} из {readableProgress.total}{/if}</div><Button size="sm" onclick={() => api.llmReadableTextCancel(id)}>Остановить</Button>
            {:else}
              {#if readablePhase === 'error'}<div class="err" role="alert">Не удалось подготовить текст: {readableError}</div>{/if}
              {#if detail.readable_text}
                <div class="sh"><span></span><span class="acts"><Button size="sm" icon="copy" onclick={copyReadable}>{tm('common.copy')}</Button><Button size="sm" icon="refresh" disabled={summaryNotice?.kind === 'blocked'} onclick={makeReadable}>Обновить</Button></span></div>
                <Md md={detail.readable_text} />
              {:else}
                <div class="start"><h2>Читаемый текст</h2><p>Исправим ошибки и разделим текст на абзацы.</p><Button variant="primary" icon="sparkle" disabled={summaryNotice?.kind === 'blocked'} onclick={makeReadable}>Подготовить</Button></div>
              {/if}
            {/if}
          </div>
        {:else if ui.callTab === 'summary'}
          <div class="sumbox" data-testid="summary-tab">
            {#if summaryNotice?.kind === 'cloud'}<small class="note">{tm('summary.route.cloud', { model: summaryNotice.model, provider: summaryNotice.provider === 'custom' ? tm('summary.provider.custom') : summaryNotice.provider })}</small>
            {:else if summaryNotice?.kind === 'local'}<small class="note">{tm('summary.route.local', { model: summaryNotice.model })}</small>
            {:else if summaryNotice?.kind === 'blocked'}<small class="note warnl"><Icon name="alert" size={12} />{tm('summary.route.blocked')}</small>{/if}
            {#if sum.phase === 'streaming'}
              <div class="sh" role="status"><span class="lbl"><i class="spin"></i>{tm('summary.building')}</span><Button size="sm" onclick={cancelSummary}>{tm('common.cancel')}</Button></div>
              {#if sum.text}<Md md={assist ? points : sum.text} cursor />{:else}<p class="muted">{sum.total && sum.total > 2 ? tm('summary.progress', { step: sum.step ?? 1, total: sum.total }) : tm('summary.waiting')}</p>{/if}
            {:else}
              {#if sum.phase === 'error' && sum.error}
                <div class="err" role="alert" data-testid="summary-error"><Icon name="alert" size={16} /><span>{appErrorText(sum.error)}</span>
                  {#if sum.error.code === 'api_key_missing' || sum.error.code === 'llm_provider'}<a class="lk" href={hrefs.settings('providers')}>{tm('summary.openSettings')}</a>{/if}
                  <Button size="sm" icon="refresh" disabled={summaryNotice?.kind === 'blocked'} onclick={summarize}>{tm('common.retry')}</Button></div>
              {/if}
              {#if detail.summary}
                <div class="sh"><span class="lbl muted">{tm('summary.by', { model: provider?.model ?? detail.model })}</span>
                  <span class="acts"><Button size="sm" icon="copy" onclick={assist ? copyReview : copySummary}>{tm('common.copy')}</Button>{#if run}<Button size="sm" icon="copy" onclick={copyForChat}>{tm('meeting.copyChat')}</Button>{/if}<Button size="sm" icon="refresh" disabled={summaryNotice?.kind === 'blocked'} onclick={summarize}>{tm('m.regenerate')}</Button></span></div>
                {#if run}<RunResult md={detail.summary} onjump={(t) => focusLine(t, null)} />{:else}<Md md={assist ? points : detail.summary} />{/if}
              {:else if sum.phase !== 'error'}
                <div class="start" data-testid="summary-empty">
                  <div class="eic"><Icon name="sparkle" size={20} /></div>
                  <h2>{assist ? tm('review.noPoints.title') : run ? tm('meeting.noSummary.title') : tm('summary.empty.title')}</h2>
                  <p>{assist ? tm('review.noPoints.body') : run ? tm('meeting.noSummary.body') : tm('summary.empty.body')}</p>
                  {#if provider && !provider.key_present}<small class="note warnl" data-testid="summary-nokey"><Icon name="key" size={12} />{tm('summary.noKey')} <a class="lk" href={hrefs.settings('providers')}>{tm('summary.openSettings')}</a></small>{/if}
                  <Button variant="primary" icon="sparkle" disabled={summaryNotice?.kind === 'blocked'} onclick={summarize}>{tm('summary.create')}</Button>
                </div>
              {/if}
            {/if}
            {#if assist}
              <div class="sh"><h3 class="h6">{tm('review.questions')}</h3>{#if !detail.summary}<Button size="sm" icon="copy" onclick={copyReview}>{tm('common.copy')}</Button>{/if}</div>
              <QaCards qa={detail.qa} onjump={(t) => focusLine(t, null)} />
            {/if}
          </div>
        {:else if ui.callTab === 'qa'}
          {#each detail.qa as q (q.id)}
            <div class="chain3">
              <div class="st q"><div class="lab"><span class="lbl">{tm('m.question')} · {clock(q.at_s)} · {speaker(q.question_stream)}</span></div><div class="box">{q.question}</div></div>
              <div class="st ai"><div class="lab"><span class="lbl">{tm('m.aiHint')}</span><Tag text={q.template} /></div><div class="box">{@render answer(q.answer)}{@render srcs(q.sources, q.withheld)}</div></div>
              <div class="st mine"><div class="lab"><span class="lbl">{tm('m.myAnswer')}{q.my_answer_at_s !== null ? ' · ' + clock(q.my_answer_at_s) : ''}</span></div><div class="box">{q.my_answer ? `«${q.my_answer}»` : tm('m.noMyAnswer')}</div></div>
            </div>
          {:else}
            <p class="empty">{tm('m.emptyQa')}</p>
          {/each}
        {:else if ui.callTab === 'shots'}
          <div class="shots2">
            {#each detail.shots as s (s.id)}<div class="sh2"><button class="im" type="button" use:observeShot={s.rel_path} onclick={() => preview = images[s.rel_path] ?? null} aria-label={s.title}>{#if images[s.rel_path]}<img src={images[s.rel_path]} alt={s.title} />{:else}{s.title}{/if}</button><div class="cp lbl">{clock(s.at_s)} · {s.caption}</div></div>{:else}<p class="empty">{tm('m.emptyShots')}</p>{/each}
          </div>
        {:else if ui.callTab === 'sources'}
          <div class="srctab" data-testid="sources-tab">
            {#if sources.length === 0 && withheld === 0}
              <div class="start"><div class="eic"><Icon name="layers" size={20} /></div><h2>{tm('source.empty.title')}</h2><p>{tm('source.empty.body')}</p></div>
            {:else}
              <p class="lead">{tm('source.intro')}</p>
              {#each [['instructions', 'source.group.instructions'], ['doc', 'source.group.docs'], ['call', 'source.group.calls'], ['image', 'source.group.images']] as const as [kind, label] (kind)}
                {#if byKind(kind).length}
                  <section class="grp"><h3 class="h6">{tm(label)}</h3><div class="chips">{#each byKind(kind) as s, i (i)}<SourceLabel source={s} />{/each}</div></section>
                {/if}
              {/each}
              {#if withheld > 0}<p class="held2"><Icon name="shield" size={14} />{tPlural('source.withheld', withheld)}. {tm('source.withheldHint')}</p>{/if}
            {/if}
          </div>
        {:else}
          <div class="mdh"><Button size="sm" icon="chevron-left" onclick={() => (ui.callTab = 'transcript')}>{tm('main.transcript')}</Button></div>
          <pre class="md">{md}</pre>
        {/if}
      </div>
    </div>
  </div>
{:else if missing || loadError}
  <CallMissing error={loadError} />
{:else}
  <p class="empty pad">{tm('common.loading')}</p>
{/if}

<svelte:window onkeydown={(event) => { if (event.key === 'Escape') preview = null; }} />
{#if preview}
  <div class="image-modal" role="presentation" onclick={() => preview = null}>
    <div role="dialog" tabindex="-1" aria-modal="true" aria-label={tm('m.screenshotPreview')} onclick={(event) => event.stopPropagation()} onkeydown={(event) => { if (event.key === 'Escape') preview = null; }}>
      <button type="button" onclick={() => preview = null} aria-label={tm('common.close')}>×</button>
      <img src={preview} alt={tm('m.screenshotPreview')} />
    </div>
  </div>
{/if}

<style>
  .page { display: flex; flex-direction: column; min-height: 0; flex: 1; }
  .cin { max-width: 768px; width: 100%; margin: 0 auto; padding: 0 var(--s8); }
  .chead { padding-top: var(--s6); padding-bottom: var(--s4); }
  .row1 { display: flex; justify-content: space-between; gap: var(--s4); align-items: flex-start; }
  .hd { min-width: 0; flex: 1; }
  .meta { display: flex; flex-wrap: wrap; gap: var(--s1) var(--s3); align-items: center; color: var(--tx2); font-size: 12px; line-height: 20px; margin-top: var(--s1); }
  .mx { max-width: 200px; }
  .d { width: 3px; height: 3px; border-radius: 50%; background: var(--tx3); }
  .retx { display: flex; align-items: center; gap: var(--s3); margin-top: var(--s3); min-width: 0; }
  .retx > :global(button) { flex-shrink: 0; }
  .retx .rt { font-size: 12px; color: var(--tx2); min-width: 0; white-space: normal; overflow: visible; }
  .retx .rb { all: unset; cursor: pointer; font-size: 12px; color: var(--ac); }
  .retx .rb:focus-visible { outline: 2px solid var(--ac); outline-offset: 2px; border-radius: 2px; }
  .rp { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: var(--s1); }
  .bar { display: block; height: 4px; border-radius: 2px; background: var(--hv); overflow: hidden; }
  .bar i { display: block; height: 100%; background: var(--ac); transition: width 0.3s; }
  .props { display: grid; grid-template-columns: repeat(auto-fit, minmax(160px, 1fr)); gap: var(--s3) var(--s6); margin: var(--s4) 0 0; padding: var(--s3) var(--s4); border: 1px solid var(--line); border-radius: var(--r-lg); background: var(--panel); }
  .props div { min-width: 0; }
  .props dt { font: 600 var(--fs-xs) var(--font); letter-spacing: 0.08em; text-transform: uppercase; color: var(--tx3); }
  .props dd { margin: var(--s0) 0 0; font-size: 13px; }
  .doc { flex: 1; overflow: auto; padding: var(--s6) 0 64px; min-height: 0; }
  .ln { display: grid; grid-template-columns: 64px 72px minmax(0, 1fr); gap: var(--s3); padding: var(--s1) 0; border-radius: var(--r-sm); }
  .ln.hit { background: var(--acbg); box-shadow: -8px 0 0 var(--acbg), 8px 0 0 var(--acbg); }
  .ts { font: 500 12px/20px var(--mono); color: var(--tx3); }
  .sp-me { font-size: 12px; font-weight: 700; color: var(--tx); }
  .sp-sys { font-size: 12px; font-weight: 600; color: var(--tx2); }
  .sys .tx { color: var(--tx2); }
  .ind { margin-left: 148px; }
  .qa { margin-top: var(--s2); margin-bottom: var(--s2); border: 1px solid var(--line); border-left: 2px solid var(--ac); border-radius: 4px 12px 12px 4px; background: var(--panel); padding: var(--s3) var(--s4); }
  .qa .q { font: 600 var(--fs-xs) var(--font); letter-spacing: 0.03em; color: var(--ac); margin-bottom: var(--s2); display: flex; gap: var(--s2); align-items: center; }
  .qa p { margin: 0 0 var(--s1); }
  .srcs { display: flex; flex-wrap: wrap; gap: var(--s1) var(--s2); align-items: center; margin-top: var(--s2); }
  .sl { font: 600 var(--fs-xs) var(--font); letter-spacing: 0.08em; text-transform: uppercase; color: var(--tx3); margin-right: var(--s1); }
  .held { display: inline-flex; align-items: center; gap: var(--s1); height: 24px; padding: 0 var(--s2); border-radius: var(--r-sm); border: 1px dashed var(--line-strong); color: var(--tx2); font-size: 12px; max-width: 280px; }
  .mine { margin-top: var(--s3); padding-top: var(--s3); border-top: 1px dashed var(--line); font-size: 13px; }
  .mine .q { color: var(--tx2); margin-bottom: var(--s1); }
  .mine i { color: var(--tx); }
  .shot { margin-top: var(--s2); margin-bottom: var(--s2); max-width: 420px; border: 1px solid var(--line); border-radius: var(--r-lg); overflow: hidden; background: var(--panel); }
  .im { display: block; width: 100%; cursor: pointer; border: 0; background: linear-gradient(135deg, #3a3d44, #1d1e22); color: #fff; font-weight: 650; height: 152px; padding: var(--s4); font-size: 20px; line-height: 24px; }
  .im img { width: 100%; height: 100%; object-fit: contain; }
  .image-modal { position: fixed; inset: 0; z-index: 1000; background: #000b; display: grid; place-items: center; }
  .image-modal div { max-width: 90vw; max-height: 90vh; display: flex; flex-direction: column; align-items: end; }
  .image-modal img { max-width: 90vw; max-height: 80vh; object-fit: contain; }
  .cp { padding: var(--s2) var(--s3); font-size: 12px; line-height: 16px; color: var(--tx2); display: flex; gap: var(--s2); align-items: center; min-width: 0; }
  .shots2 { display: grid; grid-template-columns: 1fr 1fr; gap: var(--s4); }
  .sh2 { border: 1px solid var(--line); border-radius: var(--r-lg); overflow: hidden; background: var(--panel); }
  .sumbox { border: 1px solid var(--line); background: var(--panel); border-radius: var(--r-lg); padding: var(--s4); display: flex; flex-direction: column; gap: var(--s3); }
  .sh { display: flex; justify-content: space-between; align-items: center; gap: var(--s3); min-width: 0; }
  .sh .lbl { display: inline-flex; align-items: center; gap: var(--s2); font-size: 12px; }
  .acts { display: flex; gap: var(--s2); flex: none; }
  .spin { width: 10px; height: 10px; border-radius: 50%; border: 2px solid var(--ac); border-top-color: transparent; animation: sp 0.9s linear infinite; flex: none; }
  @keyframes sp { to { transform: rotate(360deg); } }
  @media (prefers-reduced-motion: reduce) { .spin { animation: none; } }
  .muted { color: var(--tx2); margin: 0; }
  .start { display: flex; flex-direction: column; align-items: center; text-align: center; gap: var(--s2); padding: var(--s6) var(--s4); }
  .start h2 { margin: 0; font: 600 var(--fs-lg) var(--font); }
  .start p { margin: 0 0 var(--s1); max-width: 460px; color: var(--tx2); }
  .note { display: flex; align-items: center; gap: var(--s1); max-width: 460px; color: var(--tx3); font-size: 12px; line-height: 16px; text-align: center; }
  .warnl { color: var(--tx2); }
  .sumbox .note { max-width: none; text-align: left; }
  .start :global(.btn) { margin-top: var(--s2); }
  .eic { width: 44px; height: 44px; border-radius: var(--r-lg); background: var(--hv); border: 1px solid var(--line); display: grid; place-items: center; color: var(--tx2); margin-bottom: var(--s1); }
  .lk { color: var(--ac); }
  .err { display: flex; align-items: center; gap: var(--s3); border: 1px solid rgba(255, 77, 79, 0.4); border-radius: var(--r); padding: var(--s3); color: #ff8f90; font-size: 13px; }
  .err span { flex: 1; min-width: 0; }
  .chips { display: flex; flex-wrap: wrap; gap: var(--s2); }
  .srctab .lead { margin: 0 0 var(--s4); color: var(--tx2); }
  .grp { margin-bottom: var(--s4); }
  .sumbox .h6 { margin: 0; }
  .h6 { margin: 0 0 var(--s2); font: 600 var(--fs-xs) var(--font); letter-spacing: 0.08em; text-transform: uppercase; color: var(--tx3); }
  .held2 { display: flex; gap: var(--s2); align-items: flex-start; color: var(--tx2); font-size: 13px; margin: 0; }
  .held2 :global(svg) { margin-top: 2px; flex: none; }
  .chain3 { position: relative; margin: 0 0 var(--s6) var(--s1); padding-left: var(--s6); }
  .chain3::before { content: ''; position: absolute; left: 3px; top: 8px; bottom: 8px; width: 1px; background: var(--line); }
  .st.q, .st.ai, .st.mine { position: relative; margin-bottom: var(--s3); display: block; }
  .st.q::before, .st.ai::before, .st.mine::before { content: ''; position: absolute; left: -25px; top: 4px; width: 8px; height: 8px; border-radius: 50%; background: var(--bg); border: 1.5px solid var(--tx3); }
  .st.ai::before { background: var(--ac); border-color: var(--ac); }
  .st.mine::before { border-color: var(--tx); }
  .lab { font: 600 var(--fs-xs) var(--font); letter-spacing: 0.08em; text-transform: uppercase; color: var(--tx3); margin-bottom: var(--s1); display: flex; gap: var(--s2); align-items: center; min-width: 0; }
  .box { border: 1px solid var(--line); background: var(--panel); border-radius: var(--r); padding: var(--s2) var(--s3); }
  .st.mine .box { background: transparent; border-style: dashed; font-style: italic; }
  .st.q .box { background: transparent; border: none; padding: 0; color: var(--tx2); }
  .mdh { margin-bottom: var(--s3); }
  pre.md { font: 12px/20px var(--mono); color: var(--tx2); white-space: pre-wrap; margin: 0; }
  .empty { color: var(--tx3); margin: var(--s6) 0; }
  .pad { padding: var(--s6); }
  @media (max-width: 900px) { .ind { margin-left: 0; } .shots2 { grid-template-columns: 1fr; } }
</style>
