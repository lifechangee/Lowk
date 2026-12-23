<script lang="ts">
  import type { OverlayStore } from './store.svelte';
  import type { OverlaySource } from './source';
  import type { SourceRef } from '../lib/ipc/bindings';
  import { answerParts } from './cite';
  import { et, ot } from './i18n';
  import { copyPlainAnswer } from './clipboard';
  import { follow } from './follow';
  import { hscroll } from './hscroll';
  import { answerChips } from './source-groups';

  let { store, source }: { store: OverlayStore; source?: OverlaySource } = $props();
  const ERR_KEYS: Record<string, Parameters<typeof ot>[0]> = {
    api_key_missing: 'overlay.answer.noKey',
    provider_blocked: 'overlay.answer.blocked',
    local_only_blocked: 'overlay.answer.localOnly',
    image_local_only: 'overlay.answer.imageLocalOnly',
    image_too_large: 'overlay.answer.imageTooLarge',
    no_vision: 'overlay.answer.noVision',
  };
  const errKey = $derived(ERR_KEYS[store.errorCode ?? ''] ?? 'overlay.answer.error');
  const lang = $derived(store.lang);
  const parts = $derived(answerParts(store.answer.trim(), (n) => n in store.citeRefs, store.streaming));
  const sources = $derived(answerChips(store.sources, store.citeRefs, parts.flatMap((p) => (p.cite === undefined ? [] : [p.cite])), lang));
  const isFile = (r?: SourceRef) => !!r && r.kind !== 'instructions';
  const noFiles = $derived(store.hasAnswered && !store.answerError && !store.cancelled && !!store.answer && Object.values(store.citeRefs).some(isFile) && !parts.some((p) => p.cite !== undefined && isFile(store.citeRefs[p.cite])));
  const order = ['question', 'hint', 'my'] as const;
  const idx = $derived(order.indexOf(store.stage));
  const labels = $derived(store.scenario === 'assist' ? (['overlay.chain.question', 'overlay.chain.hint', 'overlay.chain.my'] as const) : (['overlay.chain.question', 'overlay.chain.hint'] as const));
  const generic = $derived(errKey === 'overlay.answer.error');
  let body: HTMLDivElement | undefined = $state();
  let more = $state(false);
  const opts = $derived({ idleMs: Infinity, endSelector: '.bt', fromTop: true, epoch: store.askSeq, done: !store.streaming && store.hasAnswered && !!store.answer, onState: (s: { overflow: boolean; atEnd: boolean; cutTop: boolean }) => (more = s.overflow && !s.atEnd) });
  async function copy() {
    try {
      await copyPlainAnswer(store.answer);
      store.markCopied();
    } catch {
      store.flash(ot('overlay.answer.copyFailed', lang));
    }
  }
</script>

<div class="ans" data-blk>
  <div class="chain" data-blk>
    {#each labels as l, i (l)}
      {#if i}<em data-gt>›</em>{/if}
      <span data-gt class:on={i === idx} class:done={i < idx}>{ot(l, lang)}</span>
    {/each}
    {#if more}<button class="more" tabindex="-1" data-testid="ans-more" onwheel={(e) => body?.scrollBy(0, e.deltaY)} onclick={() => body?.dispatchEvent(new Event('lowk-jump'))}>{ot('overlay.more.ans', lang)}</button>{/if}
    <b class="mdl lbl" data-gt data-testid="ans-model">{store.model}</b>
  </div>
  <div class="bodywrap">
    <div class="body" bind:this={body} use:follow={opts} data-more={more || undefined} data-testid="ans-body"><div class="bt" data-gt>
      {#if store.errorCode === 'my_answer_empty'}
        <span class="empty" role="status">{et('error.my_answer_empty', lang)}</span>
      {:else if store.streaming && store.slowSeconds >= 6 && !store.answer}
        <span class="empty" role="status">{ot('overlay.answer.slow', lang, { seconds: store.slowSeconds })}{#if store.slowSeconds >= 20}<br />{ot('overlay.answer.slowAgain', lang)}{/if}</span>
      {:else if store.answerError}
        <span class="err">{ot(errKey, lang)}</span>
        {#if store.errorCode === 'api_key_missing'}<button class="lnk" onclick={() => source?.openSettings?.()}>{ot('overlay.answer.openSettings', lang)}</button>{/if}
        {#if generic}<div class="err-row"><button class="answer-action" type="button" data-testid="ans-retry" onclick={() => source?.ask()}>{ot('overlay.answer.retry', lang)}</button>{#if store.errorDetail}<span class="err-detail" data-testid="ans-err-detail">{store.errorDetail.slice(0, 80)}</span>{/if}</div>{/if}
      {:else if !store.hasAnswered}
        <span class="empty">{ot('overlay.answer.empty', lang, { key: store.keys.ask })}</span>
      {:else}
        {#each parts as p, i (i)}{#if p.cite !== undefined}<button class="cite" type="button" data-testid="cite" title={store.citeRefs[p.cite]?.title} onclick={() => source?.openSource?.(store.citeRefs[p.cite!]!)}>{p.cite}</button>{:else if p.bold}<b>{p.text}</b>{:else}{p.text}{/if}{/each}{#if store.streaming}<span class="caret"></span>{/if}
      {/if}
    </div>
      {#if !store.streaming}
        <div class="message-footer" data-testid="ans-footer">
          {#if (store.hasAnswered && !store.answerError) || store.cancelled || (store.imagesSent > 0 && !store.answerError)}
            <div class="answer-actions">
              {#if store.hasAnswered && !store.answerError}<button class="answer-action" type="button" data-testid="ans-copy" onclick={copy}>{ot(store.copied ? 'overlay.answer.copied' : 'overlay.answer.copy', lang)}</button>{/if}
              {#if store.cancelled}<span class="answer-status" role="status">{ot('overlay.answer.cancelled', lang)}</span>{/if}
              {#if store.imagesSent > 0 && !store.answerError}<span class="chip held" data-testid="ans-images">{ot('overlay.answer.imagesSent', lang, { n: store.imagesSent })}</span>{/if}
            </div>
          {/if}
          {#if sources.length || store.withheld || noFiles}
            <div class="srcs" use:hscroll data-testid="ans-srcs">
              {#if noFiles}<span class="chip held" data-testid="ans-no-files">{ot('overlay.src.none', lang)}</span>{/if}
              {#each sources as s, i (i)}<button class="chip lbl" title={s.ref.title} onclick={() => source?.openSource?.(s.ref)}>{s.label}</button>{/each}
              {#if store.withheld}<span class="chip held">{ot('overlay.src.withheld', lang, { n: store.withheld })}</span>{/if}
            </div>
          {/if}
        </div>
      {/if}
    </div>
    {#if store.streaming}
      <button class="answer-action cancel" type="button" data-testid="ans-cancel" onclick={() => source?.cancelAnswer?.()}>{ot('overlay.answer.cancel', lang)}</button>
    {/if}
  </div>
</div>
