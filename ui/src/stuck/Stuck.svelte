<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { listen } from '@tauri-apps/api/event';
  import { commands, type StuckScreen } from '../lib/ipc/bindings';
  import { windowFor } from './texts';

  let screen = $state<StuckScreen | null>(null);
  let card = $state<HTMLElement>();
  const win = $derived(screen && windowFor(screen.view, screen.ru));

  async function show(next: StuckScreen) {
    screen = next;
    await tick();
    if (card) await commands.stuckFit(card.offsetHeight);
  }

  onMount(() => {
    const off = listen<StuckScreen>('stuck://screen', (e) => void show(e.payload));
    void off.then(() => commands.stuckScreen()).then((now) => (now && !screen ? show(now) : undefined));
    return () => void off.then((f) => f());
  });

  function onkeydown(e: KeyboardEvent) {
    if (e.key === 'Enter' || e.key === 'Escape') e.preventDefault();
  }
</script>

<svelte:window {onkeydown} oncontextmenu={(e) => e.preventDefault()} />

{#if screen && win}
  <div class="w" class:light={screen.light} lang={screen.ru ? 'ru' : 'en'} role="dialog" aria-label={win.title} bind:this={card}>
    <div class="t">{#if win.warn}<i></i>{/if}{win.title}</div>
    {#if win.call}
      <p class="call"><b>{win.call.name}</b><span>, {win.call.length}</span></p>
    {:else}
      <p>{#each win.lines as line, i (i)}{#if i}<br />{/if}{#each line as part, j (j)}{#if typeof part === 'string'}{part}{:else}<span class="nm"><b>{part.b}</b>{part.tail}</span>{/if}{/each}{/each}</p>
    {/if}
    {#if win.buttons.length}
      <div class="b">
        {#each win.buttons as button, i (button.id)}
          <button type="button" class:go={!i} disabled={button.saving !== undefined} onclick={() => void commands.stuckPress(button.id)}>
            {#if button.saving !== undefined}<span class="hold" aria-hidden="true">{button.label}</span><span>{button.saving}</span>{:else}{button.label}{/if}
          </button>
        {/each}
      </div>
    {/if}
  </div>
{/if}

<style>
  .w { --fg: 247, 247, 249; --bg: rgba(13, 13, 16, 0.94); --quiet: 0.64; --amber: #e59a1c; box-sizing: border-box; width: 100%; padding: 16px; border-radius: 14px; background: var(--bg); border: 1px solid rgba(var(--fg), 0.16); color: rgb(var(--fg)); font: 14px/20px -apple-system, 'Segoe UI', sans-serif; overflow-wrap: anywhere; }
  .w.light { --fg: 17, 17, 20; --bg: rgba(253, 253, 254, 0.96); --quiet: 0.68; --amber: #b26a00; }
  .t { display: flex; align-items: center; gap: 8px; font-weight: 500; }
  i { width: 8px; height: 8px; border-radius: 50%; flex: none; background: var(--amber); }
  p { margin: 4px 0 0; font-size: 13px; color: rgba(var(--fg), var(--quiet)); text-wrap: pretty; }
  b { font-weight: 500; color: rgba(var(--fg), 0.94); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .nm { display: inline-flex; max-width: 100%; vertical-align: bottom; }
  .nm b { min-width: 0; }
  .call { display: flex; }
  .call b { min-width: 0; }
  .call span { flex: none; white-space: pre; }
  .b { display: flex; gap: 8px; margin: 16px 0 0; }
  button { box-sizing: border-box; font-family: inherit; font-size: 11px; height: 28px; padding: 0 12px; border-radius: 8px; border: 1px solid transparent; background: rgba(var(--fg), 0.1); color: rgb(var(--fg)); cursor: pointer; white-space: nowrap; }
  button.go { background: #8ba6c4; color: #10161d; }
  button:hover { background: rgba(var(--fg), 0.16); }
  button.go:hover { background: #9bb4cf; }
  button:disabled { display: inline-grid; align-items: center; justify-items: center; background: rgba(var(--fg), 0.1); color: rgba(var(--fg), var(--quiet)); pointer-events: none; }
  button:disabled span { grid-area: 1 / 1; }
  .hold { visibility: hidden; }
  button:focus-visible { outline: 2px solid #8ba6c4; outline-offset: 2px; }
</style>
