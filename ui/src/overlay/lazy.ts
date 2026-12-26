import type { OverlayStore } from './store.svelte';
import type { OverlaySource } from './source';
import type { TauriSource } from './tauri';

type M = Exclude<keyof OverlaySource, 'start' | 'stop'>;
const ACTIONS: M[] = ['ask', 'copyAnswer', 'cancelAnswer', 'screenshot', 'clearQueue', 'submitText', 'setTemplate', 'openSource', 'openSettings', 'showToOthers', 'fit', 'resizeReset', 'codeAt', 'toggleRecord', 'stopRecording', 'setMic', 'escape', 'dragStart', 'dragTo', 'dragEnd', 'resizeStart', 'resizeTo', 'resizeEnd', 'pillDragStart', 'pillDragTo', 'pillDragEnd'];

export class LazyTauriSource implements OverlaySource {
  #real: TauriSource | undefined;
  #pending: Array<() => void> = [];
  #want = false;
  #loaded: Promise<void> | undefined;
  ask!: () => void;
  screenshot!: () => void;
  submitText!: (text: string) => Promise<boolean>;
  setTemplate!: (id: string) => void;
  toggleRecord!: () => void;

  constructor() {
    for (const m of ACTIONS) {
      Reflect.set(this, m, (...a: unknown[]) => {
        const call = () => (Reflect.get(this.#real!, m) as (...x: unknown[]) => unknown).apply(this.#real, a);
        if (this.#real) return call();
        return new Promise((resolve) => this.#pending.push(() => resolve(call())));
      });
    }
  }

  start(store: OverlayStore): void {
    this.#want = true;
    this.#loaded ??= import('./tauri').then(({ TauriSource }) => {
      this.#real = new TauriSource();
    });
    void this.#loaded.then(() => {
      if (!this.#want || !this.#real) return;
      this.#real.start(store);
      const p = this.#pending;
      this.#pending = [];
      p.forEach((f) => f());
    });
  }

  stop(): void {
    this.#want = false;
    this.#real?.stop();
  }
}
