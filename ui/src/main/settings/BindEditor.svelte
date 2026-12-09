<script lang="ts">
  import { onMount } from 'svelte';
  import type { ActionId, BindReport, BindSpec, Mods, Trigger } from '../../lib/ipc';
  import Button from '../../lib/components/Button.svelte';
  import Icon from '../../lib/components/Icon.svelte';
  import { api } from '../api';
  import { bindFor, bindWarnings, defaultBinds, formatTrigger, hasMods, isModifierCode, modsOf, sameSlot, slotKey, triggerFromKeyEvent, triggerFromMouse, withBind, type Slot } from '../binds';
  import { tm } from '../i18n';
  import type { MKey } from '../i18n';
  import { mouseNames } from '../names';
  import { prefs } from '../state.svelte';

  type Row = { slot: Slot; label: string; hint?: string };
  /** `templates`: one row per template (built-in or user-created), each with its own key. */
  let { actions, templates = [], showReset = true, hints = true }: { actions: ActionId[]; templates?: { slot: Slot; label: string }[]; showReset?: boolean; hints?: boolean } = $props();

  const os = api.platform();
  let rec = $state<Slot | null>(null);
  let peak: Mods = {};
  let report = $state<BindReport>({ entries: [] });

  const binds = $derived<BindSpec[]>(prefs.value.binds ?? []);
  onMount(() => {
    void api.bindReport().then((r) => (report = r));
    return api.onBindReport((r) => (report = r));
  });

  const label = (a: ActionId) => tm(`m.act.${a}` as MKey);
  const hint = (a: ActionId): string => (hints && HINTS.has(a) ? tm(`m.act.${a}.hint` as MKey) : '');
  const rows = $derived<Row[]>([
    ...actions.map((a) => ({ slot: { action: a } as Slot, label: label(a), hint: hint(a) })),
    ...templates.map((t) => ({ slot: t.slot, label: t.label })),
  ]);
  const HINTS = new Set<ActionId>(['ask', 'ask_brief', 'ask_complement', 'click_hold', 'screenshot', 'toggle_interactive', 'move_hold', 'next_template', 'toggle_overlay', 'panic_hide', 'toggle_capture_visible', 'toggle_mic', 'pin_moment']);

  async function commit(a: Slot, tr: Trigger | null) {
    rec = null;
    peak = {};
    await prefs.patch({ binds: withBind(binds, a.action, tr, a.template) });
    report = await api.bindReport();
  }
  function stopRec() { rec = null; peak = {}; }

  function onkeydown(e: KeyboardEvent) {
    if (!rec) return;
    e.preventDefault();
    e.stopPropagation();
    if (e.code === 'Escape') return stopRec();
    if (isModifierCode(e.code)) { peak = { ...peak, ...modsOf(e) }; return; }
    const tr = triggerFromKeyEvent(e);
    if (tr) commit(rec, tr);
  }
  function onkeyup(e: KeyboardEvent) {
    if (!rec || !isModifierCode(e.code) || !hasMods(peak)) return;
    e.preventDefault();
    commit(rec, { kind: 'modifier_only', mods: peak });
  }
  function onmousedown(e: MouseEvent) {
    if (!rec) return;
    const tr = triggerFromMouse(e.button, modsOf(e));
    if (!tr) return;
    e.preventDefault();
    commit(rec, tr);
  }
  const reset = () => prefs.patch({ binds: defaultBinds(os) });
  const status = (a: Slot) => report.entries.find((x) => sameSlot(x, a))?.status;
</script>

<svelte:window onkeydowncapture={onkeydown} onkeyupcapture={onkeyup} onmousedowncapture={onmousedown} oncontextmenu={(e) => rec && e.preventDefault()} onauxclick={(e) => rec && e.preventDefault()} />

<div class="be">
  {#each rows as row (slotKey(row.slot))}
    {@const a = row.slot}
    {@const b = bindFor(binds, a.action, a.template)}
    {@const warns = b ? bindWarnings(b, binds, os) : []}
    {@const st = status(a)}
    {@const on = rec !== null && sameSlot(rec, a)}
    <div class="hk" data-slot={slotKey(a)}>
      <span class="l"><span class="n lbl">{row.label}</span>{#if row.hint}<small class="lbl">{row.hint}</small>{/if}</span>
      <div class="ctl">
        <button class="key" class:rec={on} class:m={b?.trigger.kind === 'mouse'} onclick={(e) => { e.stopPropagation(); rec = on ? null : a; peak = {}; }} aria-label={row.label}>
          {#if on}<span class="lbl">{tm('m.pressKey')}</span>
          {:else if b}{#each formatTrigger(b.trigger, os, mouseNames()) as part, i (i)}<kbd>{part}</kbd>{/each}{#if b.trigger.kind === 'modifier_only' && (a.action === 'move_hold' || a.action === 'click_hold')}<span class="hold lbl">{tm('m.hold')}</span>{/if}
          {:else}<span class="unset lbl">{tm('m.notSet')}</span>{/if}
        </button>
        {#if b && !on}<button class="clr" aria-label={tm('m.clearBind')} title={tm('m.clearBind')} onclick={() => commit(a, null)}><Icon name="close" size={12} /></button>{:else}<span class="clr"></span>{/if}
      </div>
      {#if st && st.state !== 'active' && b}
        <p class="wn">{st.state === 'degraded' ? tm('m.bindDegraded', { perm: tm(`m.perm.${st.reason}` as MKey) }) : tm('m.bindProblem', { reason: st.reason })}</p>
      {/if}
      {#each warns as w (w)}<p class="wn">{tm(`m.warn.${w}` as MKey)}</p>{/each}
    </div>
  {/each}
  {#if showReset}<div class="foot"><Button size="sm" icon="restore" onclick={reset}>{tm('settings.hotkeys.reset')}</Button></div>{/if}
  {#if hints}<p class="note">{tm('onboarding.hotkeys.rebind')}</p>{/if}
</div>

<style>
  /* One grid for the whole list: every row shares the label column and the (max-content) key column, so the chips line up. */
  .be { display: grid; grid-template-columns: minmax(0, 1fr) max-content; column-gap: var(--s3); }
  .hk { display: grid; grid-template-columns: subgrid; grid-column: 1 / -1; align-items: center; row-gap: var(--s1); padding: var(--s2) 0; border-bottom: 1px solid var(--line); min-height: 56px; }
  .l { min-width: 0; display: block; }
  .n { display: block; }
  small { display: block; color: var(--tx3); font: var(--fs-sm) var(--font); }
  .ctl { display: flex; align-items: center; gap: var(--s1); }
  .ctl .clr { flex: none; }
  .key { all: unset; box-sizing: border-box; min-width: 144px; flex: 1 0 auto; height: 32px; padding: 0 var(--s3); border-radius: var(--r); border: 1px solid var(--line); background: var(--panel); display: inline-flex; align-items: center; justify-content: center; gap: var(--s1); white-space: nowrap; cursor: pointer; color: var(--tx); }
  .key:hover { border-color: var(--tx3); }
  .key.rec { border-color: var(--ac); color: var(--ac); animation: bl 1.2s infinite; font-size: 12px; }
  @keyframes bl { 50% { box-shadow: 0 0 0 4px var(--acbg); } }
  kbd { white-space: nowrap; flex: none; font: 600 12px/16px var(--mono); padding: 0 var(--s1); }
  .key.m kbd { color: var(--ac); }
  .hold, .unset { font-size: 12px; color: var(--tx3); }
  .clr { all: unset; display: block; cursor: pointer; width: 24px; height: 24px; display: grid; place-items: center; border-radius: var(--r-sm); color: var(--tx3); }
  .clr:hover { background: var(--hv); color: var(--tx); }
  .wn { grid-column: 1 / -1; margin: 0; font-size: 12px; line-height: 16px; color: var(--warn); }
  .foot { grid-column: 1 / -1; padding: var(--s3) 0; }
  .note { grid-column: 1 / -1; color: var(--tx2); font-size: 12px; margin: var(--s2) 0 0; }
  @media (prefers-reduced-motion: reduce) { .key.rec { animation: none; } }
</style>
