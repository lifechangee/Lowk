import type { SelfTestReport, StealthStatus } from '../lib/ipc';
import { api } from './api';

export type StealthLevel = 'safe' | 'risk';

export function stealthLevel(s: StealthStatus | null, report: SelfTestReport | null = null): StealthLevel {
  if (!s || s.state !== 'verified') return 'risk';
  if (report && !report.overlay_hidden) return 'risk';
  return 'safe';
}

class Stealth {
  status = $state<StealthStatus | null>(null);
  report = $state<SelfTestReport | null>(null);
  mainRefused = $state(false);
  busy = $state(false);
  error = $state(false);
  #off: (() => void) | null = null;

  level = $derived<StealthLevel>(this.mainRefused ? 'risk' : stealthLevel(this.status, this.report));

  async refresh(): Promise<void> {
    try { this.status = await api.stealthStatus(); } catch { this.status = { state: 'unavailable', reason: 'status' }; }
    try { this.mainRefused = await api.stealthMainRefused(); } catch { this.mainRefused = false; }
  }
  async check(): Promise<void> {
    this.busy = true;
    this.error = false;
    try {
      this.report = await api.stealthSelftest();
    } catch {
      this.report = null;
      this.error = true;
    }
    await this.refresh();
    this.busy = false;
  }
  start(): () => void {
    void this.refresh();
    this.#off?.();
    const off = api.onStealthStatus((s) => { this.status = s; this.report = null; void this.refresh(); });
    const onFocus = () => void this.refresh();
    window.addEventListener('focus', onFocus);
    this.#off = () => { off(); window.removeEventListener('focus', onFocus); };
    return () => { this.#off?.(); this.#off = null; };
  }
}
export const stealth = new Stealth();
