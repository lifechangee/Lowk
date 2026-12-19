import type { OverlayStore } from './store.svelte';

export interface OverlaySource {
  start(store: OverlayStore): void;
  stop(): void;
  ask(): void;
  copyAnswer?(): void;
  cancelAnswer?(): void;
  doneMyAnswer?(): void;
  screenshot(): void;
  clearQueue?(): void;
  submitText(text: string): void;
  setTemplate(id: string): void;
  setScenario(scenario: import('../lib/ipc/bindings').Scenario): void;
  openSource?(s: import('../lib/ipc/bindings').SourceRef): void;
  openSettings?(): void;
  toggleRecord(): void;
  stopRecording?(): void;
  setMic?(on: boolean): void;
  escape?(): void;
  dragStart?(): void;
  dragTo?(dx: number, dy: number): void;
  dragEnd?(): void;
  resizeStart?(): void;
  resizeTo?(dw: number, dh: number): void;
  resizeEnd?(): void;
  pillDragStart?(): void;
  pillDragTo?(dx: number, dy: number): void;
  pillDragEnd?(): void;
}
