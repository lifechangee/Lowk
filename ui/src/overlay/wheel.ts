
import { wheelToX } from './hscroll';

const LINE_PX = 16;

export function wheelPixels(deltaY: number, deltaMode: number, pageSize: number): number {
  return deltaMode === 1 ? deltaY * LINE_PX : deltaMode === 2 ? deltaY * pageSize : deltaY;
}

export function scrollableFrom(start: Element | null): HTMLElement | null {
  for (let n = start; n; n = n.parentElement) {
    if (!(n instanceof HTMLElement)) continue;
    const oy = getComputedStyle(n).overflowY;
    if ((oy === 'auto' || oy === 'scroll') && n.scrollHeight > n.clientHeight) return n;
  }
  return null;
}

export function onCtrlWheel(e: WheelEvent) {
  if (!e.ctrlKey) return;
  e.preventDefault();
  const strip = (e.target as Element | null)?.closest?.('[data-hscroll]');
  if (strip instanceof HTMLElement) {
    const d = wheelToX(e.deltaX, wheelPixels(e.deltaY, e.deltaMode, strip.clientWidth), strip.scrollLeft, strip.scrollWidth - strip.clientWidth);
    if (d) {
      strip.scrollLeft += d;
      return;
    }
  }
  const el = scrollableFrom(e.target as Element | null);
  if (el) el.scrollBy(0, wheelPixels(e.deltaY, e.deltaMode, el.clientHeight));
}

export function installCtrlWheel(): () => void {
  window.addEventListener('wheel', onCtrlWheel, { passive: false, capture: true });
  return () => window.removeEventListener('wheel', onCtrlWheel, { capture: true });
}
