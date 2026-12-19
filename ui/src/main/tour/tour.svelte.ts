import { prefs } from '../state.svelte';

export const TOUR_STEPS = 6;

export type TourStepDef = {
  target: 'newcall' | 'folders' | null;
  thumb: 'subtitles' | 'answer' | 'header' | 'shot' | null;
  tryIt: 'ask' | 'hold' | 'shot' | null;
};
export const TOUR: TourStepDef[] = [
  { target: 'newcall', thumb: null, tryIt: null },
  { target: null, thumb: 'subtitles', tryIt: null },
  { target: null, thumb: 'answer', tryIt: 'ask' },
  { target: null, thumb: 'header', tryIt: 'hold' },
  { target: null, thumb: 'shot', tryIt: 'shot' },
  { target: 'folders', thumb: null, tryIt: null },
];

class Tour {
  offer = $state(false);
  open = $state(false);
  step = $state(0);

  start(): void {
    this.offer = false;
    this.step = 0;
    this.open = true;
  }
  next(): void {
    if (this.step >= TOUR_STEPS - 1) void this.finish();
    else this.step += 1;
  }
  back(): void { this.step = Math.max(0, this.step - 1); }
  async finish(): Promise<void> {
    this.open = false;
    this.offer = false;
    await prefs.patch({ onboarding: { tour_done: true } });
  }
}
export const tour = new Tour();
