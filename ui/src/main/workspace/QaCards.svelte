<script lang="ts">
  // «Разбор вопросов»: every question of the call in order → the AI hint → «Мой ответ». Built from the saved Q&A.
  import { tick } from 'svelte';
  import { tm } from '../i18n';
  import { clock } from '../fmt';
  import type { QaItem } from '../api';
  import { boldParts } from './review';

  let { qa, onjump }: { qa: QaItem[]; onjump: (at_s: number) => void } = $props();

  // Cards whose hint is expanded, and the ones whose hint is longer than the three visible lines.
  let open = $state<Record<string, boolean>>({});
  let long = $state<Record<string, boolean>>({});
  function measure(node: HTMLElement, id: string) {
    const check = () => { if (!open[id]) long[id] = node.scrollHeight > node.clientHeight + 1; };
    void tick().then(check);
    const ro = new ResizeObserver(check);
    ro.observe(node);
    return { destroy: () => ro.disconnect() };
  }
</script>

<div class="cards" data-testid="qa-cards">
  {#each qa as q, n (q.id)}
    <article class="card" data-testid="qa-card">
      <header class="top">
        <span class="no lbl">{n + 1}</span>
        <button class="ts lbl" type="button" data-testid="qa-jump" title={tm('review.jump')} onclick={() => onjump(q.at_s)}>{clock(q.at_s)}</button>
        {#if q.origin}<span class="origin lbl" data-testid="qa-origin" data-origin={q.origin}>{tm(`review.origin.${q.origin}`)}</span>{/if}
      </header>
      <p class="q" data-testid="qa-question">{q.question}</p>
      <div class="hint">
        <span class="lab lbl">{tm('m.aiHint')}</span>
        <div class="ht" class:clamp={!open[q.id]} data-testid="qa-hint" use:measure={q.id}>{#each boldParts(q.answer) as p, i (i)}{#if p.b}<b>{p.t}</b>{:else}{p.t}{/if}{/each}</div>
        {#if long[q.id] || open[q.id]}
          <button class="more" type="button" data-testid="qa-more" aria-expanded={!!open[q.id]} onclick={() => (open[q.id] = !open[q.id])}>{open[q.id] ? tm('review.less') : tm('review.more')}</button>
        {/if}
      </div>
      <div class="mine" data-testid="qa-mine">
        <span class="lab lbl">{tm('m.myAnswer')}{q.my_answer && q.my_answer_at_s !== null ? ' · ' + clock(q.my_answer_at_s) : ''}</span>
        {#if q.my_answer}<p class="ans">«{q.my_answer}»</p>{:else}<p class="none" data-testid="qa-no-answer">{tm('review.noAnswer')}</p>{/if}
      </div>
    </article>
  {:else}
    <p class="empty">{tm('review.empty')}</p>
  {/each}
</div>

<style>
  .cards { display: flex; flex-direction: column; gap: var(--s3); }
  .card { border: 1px solid var(--line); border-left: 2px solid var(--ac); border-radius: 4px 12px 12px 4px; background: var(--bg); padding: var(--s3) var(--s4); min-width: 0; }
  .top { display: flex; align-items: center; gap: var(--s2); margin-bottom: var(--s2); min-width: 0; }
  .no { color: var(--tx3); font-size: 12px; }
  .ts { all: unset; cursor: pointer; font: 500 12px/20px var(--mono); color: var(--ac); border-radius: var(--r-sm); }
  .ts:hover { text-decoration: underline; }
  .ts:focus-visible { outline: 2px solid var(--ac); outline-offset: 2px; }
  .origin { height: 20px; padding: 0 var(--s2); border-radius: 99px; background: var(--hv); border: 1px solid var(--line); color: var(--tx2); font-size: var(--fs-xs); line-height: 18px; white-space: nowrap; }
  .q { margin: 0 0 var(--s3); font-weight: 600; overflow-wrap: anywhere; }
  .lab { display: block; font: 600 var(--fs-xs) var(--font); letter-spacing: 0.08em; text-transform: uppercase; color: var(--tx3); margin-bottom: var(--s1); }
  .hint { margin-bottom: var(--s3); min-width: 0; }
  .ht { color: var(--tx2); font-size: 13px; line-height: 20px; overflow-wrap: anywhere; white-space: pre-wrap; }
  .ht.clamp { display: -webkit-box; -webkit-line-clamp: 3; line-clamp: 3; -webkit-box-orient: vertical; overflow: hidden; }
  .more { all: unset; cursor: pointer; font-size: 12px; line-height: 20px; color: var(--ac); }
  .more:hover { text-decoration: underline; }
  .more:focus-visible { outline: 2px solid var(--ac); outline-offset: 2px; border-radius: 2px; }
  .mine { padding-top: var(--s3); border-top: 1px dashed var(--line); }
  .ans { margin: 0; font-size: 13px; font-style: italic; overflow-wrap: anywhere; }
  .none { margin: 0; font-size: 13px; color: var(--tx3); }
  .empty { color: var(--tx3); margin: var(--s4) 0; }
</style>
