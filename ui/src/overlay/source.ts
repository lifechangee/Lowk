import type { OverlayStore } from './store.svelte';

export interface OverlaySource {
  start(store: OverlayStore): void;
  stop(): void;
  ask(): void;
  copyAnswer?(): void;
  cancelAnswer?(): void;
  screenshot(): void;
  clearQueue?(): void;
  submitText(text: string): void;
  setTemplate(id: string): void;
  openSource?(s: import('../lib/ipc/bindings').SourceRef): void;
  openSettings?(page?: import('./problem').SettingsPage): void;
  showToOthers?(on: boolean): void;
  fit?(height: number, above: number): Promise<void> | void;
  resizeReset?(): void;
  codeAt?(line: number): void;
  toggleRecord(): void;
  stopRecording?(): void;
  setMic?(on: boolean): void;
  escape?(): void;
  dragStart?(): void;
  dragTo?(dx: number, dy: number): void;
  dragEnd?(): void;
  resizeStart?(height: number): void;
  resizeTo?(dw: number, dh: number): void;
  resizeEnd?(): void;
  pillDragStart?(): void;
  pillDragTo?(dx: number, dy: number): void;
  pillDragEnd?(): void;
}
