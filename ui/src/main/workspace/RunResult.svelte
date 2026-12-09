<script lang="ts">
  // «Итоги встречи»: decisions, tasks («кто — что — срок»), open questions; items that come from a «Зафиксировать»
  // press are marked and link to the moment. Built from the summary Markdown (see meeting.ts).
  import Tag from '../../lib/components/Tag.svelte';
  import { tm } from '../i18n';
  import { clock } from '../fmt';
  import { parseMeeting, stampSeconds } from './meeting';

  let { md, onjump }: { md: string; onjump: (at_s: number) => void } = $props();
  const sections = $derived(parseMeeting(md));
</script>

<div class="meeting" data-testid="meeting-result">
  {#each sections as s (s.heading)}
    <section class="sec" data-testid="meeting-section" data-kind={s.kind}>
      <h3 class="h6">{s.heading}</h3>
      <ul>
        {#each s.items as it, i (i)}
          <li class:pin={!!it.pinnedAt} data-testid="meeting-item" data-pinned={it.pinnedAt ? 'true' : 'false'}>
            <span class="tx">
              {#if it.who}<b data-testid="meeting-who">{it.who}</b>{' — '}{/if}{it.text}{#if it.due}<span class="due" data-testid="meeting-due">{' — '}{tm('meeting.due')}: {it.due}</span>{/if}
            </span>
            {#if it.pinnedAt}
              <span class="mark">
                <Tag accent text={tm('meeting.pinned')} />
                <button class="ts lbl" type="button" data-testid="meeting-jump" title={tm('meeting.jump')} onclick={() => onjump(stampSeconds(it.pinnedAt!))}>{clock(stampSeconds(it.pinnedAt))}</button>
              </span>
            {/if}
          </li>
        {/each}
      </ul>
    </section>
  {/each}
</div>

<style>
  .meeting { display: flex; flex-direction: column; gap: var(--s4); }
  .h6 { margin: 0 0 var(--s2); font: 600 var(--fs-xs) var(--font); letter-spacing: 0.08em; text-transform: uppercase; color: var(--tx3); }
  ul { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: var(--s2); }
  li { display: flex; align-items: baseline; justify-content: space-between; gap: var(--s3); min-width: 0; font-size: 14px; line-height: 20px; padding-left: var(--s3); border-left: 2px solid var(--line); }
  li.pin { border-left-color: var(--ac); }
  .tx { min-width: 0; overflow-wrap: anywhere; }
  .due { color: var(--tx2); }
  .mark { flex: none; display: inline-flex; align-items: center; gap: var(--s2); }
  .ts { all: unset; cursor: pointer; font: 500 12px/20px var(--mono); color: var(--ac); border-radius: var(--r-sm); }
  .ts:hover { text-decoration: underline; }
  .ts:focus-visible { outline: 2px solid var(--ac); outline-offset: 2px; }
  @media (max-width: 640px) { li { flex-direction: column; align-items: flex-start; gap: var(--s1); } }
</style>
