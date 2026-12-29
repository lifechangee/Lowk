<script lang="ts">
  import { arrowFocus } from './focus';
  import { tick, untrack } from 'svelte';
  import type { OverlayStore } from './store.svelte';
  import type { OverlaySource } from './source';
  import type { SourceRef } from '../lib/ipc/bindings';
  import { answerBlocks, blockParts, inlineCode, type Cell, type Sentence } from './blocks';
  import { ot } from './i18n';
  import { shortKey } from './keys';
  import { copyPlainAnswer } from './clipboard';
  import { hscroll } from './hscroll';
  import { answerProblem } from './problem';
  import { answerChips } from './source-groups';

  let { store, source }: { store: OverlayStore; source?: OverlaySource } = $props();
  const lang = $derived(store.lang);
  const writing = $derived(store.streaming && store.fresh);
  const blocks = $derived(answerBlocks(store.answer, (n) => n in store.citeRefs, writing));
  const cited = $derived(blocks.flatMap((b) => blockParts(b).flatMap((p) => (p.cite === undefined ? [] : [p.cite]))));
    const isFile = (r?: SourceRef) => !!r && r.kind !== 'instructions';
  const ready = $derived(store.hasAnswered && !store.streaming);
  const noFiles = $derived(ready && !store.unsearched && !store.cancelled && !store.cut && store.codeLine === null && !!store.answer && Object.values(store.citeRefs).some(isFile) && !cited.some((n) => isFile(store.citeRefs[n])));
  const sources = $derived(noFiles || store.cancelled || store.codeLine !== null ? [] : answerChips(store.sources, store.citeRefs, cited, lang));
  const steps = $derived(blocks.flatMap((b) => (b.kind === 'code' ? [Math.max(...b.lines.map((l) => l.n ?? -1))] : [])).filter((n) => n >= 0));
  const step = $derived.by(() => {
    const at = store.codeLine;
    if (at === null || at < 0 || !ready || store.cancelled) return '';
    const i = steps.findIndex((last) => at <= last);
    return i < 0 ? (store.cut ? '' : ot('overlay.code.done', lang)) : ot('overlay.code.step', lang, { n: i + 1, all: steps.length });
  });
  const problem = $derived(store.hasAnswered ? null : answerProblem(store));
  const slow = $derived(store.waiting && !store.coding && store.slowSeconds >= 6 ? ot('overlay.answer.slow', lang, { seconds: store.slowSeconds }) : '');
  const thinking = $derived(store.coding ? ot('overlay.answer.coding', lang, { seconds: Math.max(1, store.slowSeconds) }) : '');
  const intro = $derived.by(() => {
    const at = blocks.findIndex((b) => b.kind === 'code') - 1;
    if (store.codeLine === null || at < 0) return -1;
    return blockParts(blocks[at]!).every((p) => p.bold || !/\p{L}/u.test(p.text)) ? at - 1 : at;
  });
  const label = (h: string) => (/^\p{Lu}\p{Ll}/u.test(h) ? h[0]!.toLowerCase() + h.slice(1) : h);
  const lastBlock = $derived(blocks.length - 1);
  const titleEnd = $derived(
    blocks.map((b, i) => {
      if (store.codeLine === null || b.kind === 'code') return Infinity;
      const next = blocks.slice(i + 1).findIndex((x) => x.kind === 'code');
      if (next < 0) return Infinity;
      if (next > 0) return blocks.slice(0, i).some((x) => x.kind === 'code') ? Infinity : 0;
      const code = blocks[i + 1]!;
      return code.kind === 'code' ? Math.max(0, ...code.lines.map((l) => l.n ?? 0)) : Infinity;
    }),
  );
  const over = (i: number) => store.codeLine !== null && store.codeLine > titleEnd[i]!;

  let body: HTMLDivElement | undefined = $state();
  let below = $state(false);
  let scrolled = $state(false);
  function look() {
    if (!body) return;
    below = body.scrollHeight - body.clientHeight - body.scrollTop > 4;
    scrolled = body.scrollTop > 4;
  }
  const more = $derived(store.hasAnswered && (below || (store.short !== null && scrolled) || store.full));
  const moreLabel = $derived(ot(store.full ? 'overlay.more.less' : store.short === 'code' ? 'overlay.more.code' : store.short ? 'overlay.more.all' : 'overlay.more.ans', lang));
  function showMore() {
    if (store.full || store.short) store.full = !store.full;
    else body?.scrollBy({ top: 120, behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' });
  }

  let run = 0;
  let atEnd = false;
  function stop() {
    run++;
    atEnd = false;
  }
  function scrollKey(e: KeyboardEvent) {
    if (/^(Tab| |Home|End|Page|Arrow)/.test(e.key)) stop();
  }
  function keepInView() {
    const pieces = [...(body?.querySelectorAll<HTMLElement>('.s, .cb, .tbl') ?? [])];
    const last = pieces.map((p) => p.classList.contains('said')).lastIndexOf(true);
    const el = body?.querySelector<HTMLElement>('.now') ?? (last < 0 ? null : pieces[last + 1]);
    const root = body?.closest<HTMLElement>('.ov');
    if (!body || !root) return;
    stop();
    const me = run;
    const lead = el?.classList.contains('now') ? 3 * (store.fontPx + 6) : 24;
    const y = el ? Math.max(0, el.getBoundingClientRect().top - body.getBoundingClientRect().top + body.scrollTop - lead) : null;
    const from = body.scrollTop;
    const t0 = performance.now();
    const h0 = root.getBoundingClientRect().height;
    const step = (now: number) => {
      if (me !== run || !body) return;
      const h = root.getBoundingClientRect().height;
      const goal = store.panel || h;
      const shrinking = Math.abs(h - goal) > 0.5;
      const part = matchMedia('(prefers-reduced-motion: reduce)').matches ? 1 : shrinking && h0 - goal > 1 ? (h0 - h) / (h0 - goal) : Math.min(1, (now - t0) / 300);
      body.scrollTop = from + ((y ?? body.scrollHeight - body.clientHeight) - from) * Math.min(1, Math.max(0, part));
      if (shrinking || part < 1) requestAnimationFrame(step);
      else {
        atEnd = y === null;
        look();
      }
    };
    requestAnimationFrame(step);
  }
  $effect(() => {
    void store.askSeq;
    stop();
    if (body) body.scrollTop = 0;
  });
  $effect(() => {
    const at = store.codeLine ?? store.said;
    const full = store.full;
    if (at < 0 || (store.codeLine === 0 && !full)) return;
    void untrack(() => tick().then(keepInView));
  });
  $effect(() => {
    if (!body) return;
    const ro = new ResizeObserver(() => {
      if (atEnd && body) body.scrollTop = body.scrollHeight;
      look();
    });
    ro.observe(body);
    for (const el of body.children) ro.observe(el);
    return () => ro.disconnect();
  });

  async function copy() {
    try {
      await copyPlainAnswer(store.answer);
      store.markCopied();
    } catch {
      store.say(ot('overlay.answer.copyFailed', lang), true);
    }
  }
</script>

<svelte:window onkeydown={scrollKey} />

{#snippet pieces(parts: Cell['parts'])}{#each parts as p, j (j)}{#if p.cite !== undefined}<button class="cite" data-blk type="button" data-testid="cite" title={store.citeRefs[p.cite]?.title} onclick={() => source?.openSource?.(store.citeRefs[p.cite!]!)}>{p.cite}</button>{:else}{#each inlineCode(p.text) as c, n (n)}{#if c.code}<code>{c.text}</code>{:else if p.bold}<b>{c.text}</b>{:else}{c.text}{/if}{/each}{/if}{/each}{/snippet}

{#snippet ticking(note: string)}{@const at = note.lastIndexOf(', ')}{note.slice(0, at)}<span aria-hidden="true">{note.slice(at)}</span>{/snippet}

{#snippet said(list: Sentence[], end: boolean)}
  {#each list as s, k (s.i)}{@const last = s.parts.at(-1)}{@const tail = last && last.cite === undefined ? last.text.slice(last.text.trimEnd().length) : ''}<span class="s" class:said={s.i <= store.said} class:cur={store.said >= 0 && s.i === store.said + 1}>{@render pieces(tail ? [...s.parts.slice(0, -1), { ...last!, text: last!.text.trimEnd() }] : s.parts)}{#if end && k === list.length - 1}<span class="caret"></span>{/if}</span>{tail}{/each}
{/snippet}

<div class="ans" data-blk>
  <div class="body" role="presentation" bind:this={body} onscroll={look} onwheel={stop} onpointerdown={stop} data-more={below || undefined} data-testid="ans-body">
    <div class="bt" data-blk data-gt data-testid="ans-text">
      {#if store.hasAnswered}
        {#each blocks as b, i (i)}
          {#if b.kind === 'code'}
            {@const stop = b.lines.find((l) => l.n === store.codeLine && l.n !== undefined) ?? b.lines.find((l) => l.n !== undefined)}
            <div class="cb" class:steps={store.codeLine !== null}>
              {#each b.lines as l, k (k)}
                <svelte:element this={store.codeLine !== null && l.n !== undefined ? 'button' : 'div'} class="cl" type={store.codeLine !== null && l.n !== undefined ? 'button' : undefined} role={store.codeLine !== null && l.n !== undefined ? undefined : 'presentation'} class:ok={store.codeLine !== null && l.n !== undefined && l.n < store.codeLine} class:now={store.codeLine !== null && l.n === store.codeLine} tabindex={store.codeLine !== null && l.n !== undefined ? (l === stop ? 0 : -1) : undefined} onkeydown={(e: KeyboardEvent) => arrowFocus(e, (e.currentTarget as HTMLElement).parentElement!)} onclick={() => l.n !== undefined && store.codeLine !== null && source?.codeAt?.(l.n)}>{l.text.match(/^\s*/)![0]}<span>{l.text.trimStart()}</span>{#if writing && i === lastBlock && k === b.lines.length - 1}<span class="caret"></span>{/if}{#if !l.text}&nbsp;{/if}</svelte:element>
              {/each}
            </div>
          {:else if b.kind === 'table' && b.head.length > 4}
            <div class="tbl">
              {#each b.rows as r, k (k)}<p><b>{@render pieces(r[0]!.parts)}</b> {#each r.slice(1) as c, n (n)}{#if c.text}<span>{n ? ', ' : ''}{label(b.head[n + 1]!.text)} <i>{@render pieces(c.parts)}</i></span>{/if}{/each}</p>{/each}
            </div>
          {:else if b.kind === 'table'}
            <table class="tbl">
              <thead><tr>{#each b.head as c, n (n)}<th class:n={b.right[n]}>{@render pieces(c.parts)}</th>{/each}</tr></thead>
              <tbody>{#each b.rows as r, k (k)}<tr>{#each r as c, n (n)}<td class:n={b.right[n]}>{@render pieces(c.parts)}</td>{/each}</tr>{/each}</tbody>
            </table>
          {:else if b.kind === 'item'}
            <div class="li" class:first={b.first} class:last={b.last} class:say1={i === intro} class:ok={over(i)} data-m={b.mark} style:margin-left={b.depth ? `${b.depth * 16}px` : undefined}>{@render said(b.sentences, writing && i === lastBlock)}</div>
          {:else}
            <div class="p" class:gap={b.gap} class:say1={i === intro} class:ok={over(i)}>{@render said(b.sentences, writing && i === lastBlock)}</div>
          {/if}
        {/each}
      {:else if store.coding}
      {:else if slow}<span class="empty" role="status">{@render ticking(slow)}</span>
      {:else if problem}<span class="why" role="alert" data-testid="ans-problem">{problem.text}</span>
      {:else if store.phase !== 'idle'}<span class="empty">{ot(store.waiting ? 'overlay.answer.thinking' : 'overlay.answer.empty', lang, { key: shortKey(store.keys.ask) })}</span>
      {/if}
    </div>
  </div>
  <div class="fo">
    {#if store.streaming}
      <div class="row">
        <button class="tb" data-blk type="button" data-testid="ans-cancel" onclick={() => source?.cancelAnswer?.()}>{ot('overlay.answer.cancel', lang)}</button>
        {#if thinking || (slow && store.hasAnswered)}<span class="st" data-blk role="status"><span class="lbl">{@render ticking(thinking || slow)}</span></span>{/if}
      </div>
    {:else if store.hasAnswered}
      <div class="row" data-testid="ans-footer">
        <button class="stop" data-blk type="button" data-testid="ans-copy" title={ot(store.copied ? 'overlay.answer.copied' : 'overlay.answer.copy', lang)} aria-label={ot(store.copied ? 'overlay.answer.copied' : 'overlay.answer.copy', lang)} onclick={copy}>
          <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true">{#if store.copied}<path d="M3 8.5l3.5 3.5L13 4.5" />{:else}<rect x="5.5" y="5.5" width="8" height="8" rx="1.5" /><path d="M3.5 10.5h-.5a1 1 0 0 1-1-1V3a1 1 0 0 1 1-1h6.5a1 1 0 0 1 1 1v.5" />{/if}</svg>
        </button>
        {#if store.cancelled}<span class="st" data-blk role="status">{ot('overlay.answer.cancelled', lang)}</span>
        {:else if store.cut}<span class="st" data-blk role="status" data-testid="ans-cut">{ot('overlay.answer.cut', lang)}</span>{/if}
        {#if store.imagesSent > 0}<span class="st" data-blk data-testid="ans-images">{ot('overlay.answer.imagesSent', lang, { n: store.imagesSent })}</span>{/if}
        {#if step}<span class="st" data-blk data-testid="ans-step">{step}</span>{/if}
        {#if sources.length || store.withheld || store.unsearched || noFiles}
          <div class="srcs" use:hscroll data-testid="ans-srcs">
            {#if store.unsearched}<span class="st" data-blk role="status" data-testid="ans-unsearched">{ot('overlay.src.unsearched', lang)}</span>{/if}
            {#if noFiles}<span class="st" data-blk data-testid="ans-no-files">{ot('overlay.src.none', lang)}</span>{/if}
            {#each sources as s, i (i)}<button class="chip" data-blk type="button" title={s.ref.title} onclick={() => source?.openSource?.(s.ref)}><span class="lbl">{s.label}</span></button>{/each}
            {#if store.withheld}<span class="st" data-blk>{ot('overlay.src.withheld', lang, { n: store.withheld })}</span>{/if}
          </div>
        {/if}
      </div>
    {:else if problem?.settings || problem?.retry}
      <div class="row">
        {#if problem.settings}<button class="tb" data-blk type="button" data-testid="open-settings" onclick={() => source?.openSettings?.(problem.settings)}><span class="lbl">{ot('overlay.answer.openSettings', lang)}</span></button>
        {:else}<button class="tb" data-blk type="button" data-testid="ans-retry" onclick={() => source?.ask()}><span class="lbl">{ot('overlay.answer.retry', lang)}</span></button>{/if}
      </div>
    {/if}
    {#if more}<button class="tb more" data-blk type="button" data-testid="ans-more" onwheel={(e) => { stop(); body?.scrollBy(0, e.deltaY); }} onclick={showMore}><span class="lbl">{moreLabel}</span></button>{/if}
  </div>
</div>
