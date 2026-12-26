export const MIN_CHANGED = 200;
export const BROWSER_BARS = 200;
const MARGIN = 60;

export function pageRegion(window, frame) {
  const top = window.y + BROWSER_BARS, right = window.x + window.w, bottom = window.y + window.h;
  if (frame.x < window.x || frame.y < top || frame.x + frame.w > right || frame.y + frame.h > bottom) return null;
  const x = Math.max(window.x, frame.x - MARGIN), y = Math.max(top, frame.y - MARGIN);
  return { x, y, w: Math.min(right, frame.x + frame.w + MARGIN) - x, h: Math.min(bottom, frame.y + frame.h + MARGIN) - y };
}

export function fullScreenPlace(space, frame) {
  if (!space) return { unchecked: 'the system did not report the browser window on screen' };
  if (!space.fullscreen) return { unchecked: 'the browser window is not in a full-screen Space of its own' };
  const region = pageRegion(space, frame);
  return region ? { region } : { unchecked: 'the overlay is not inside the page area of the full-screen window' };
}

export function clicksOk({ cursor, ignores_mouse }, frame, passes) {
  if (!cursor) return null;
  const [x, y] = cursor;
  const inside = x >= frame.x && x < frame.x + frame.w && y >= frame.y && y < frame.y + frame.h;
  return inside === passes ? null : ignores_mouse === passes;
}

export const changedPixels = (a, b) => a.reduce((n, v, i) => n + (Math.abs(v - b[i]) > 30), 0);

export function textsNotDrawn({ px, w, h }, texts, x0, y0) {
  return texts.filter((t) => {
    let low = 255, high = 0;
    for (let y = Math.max(0, Math.round(y0 + t.y) + 3); y < Math.min(h, y0 + t.y + t.h - 3); y++) {
      for (let x = Math.max(0, Math.round(x0 + t.x)); x < Math.min(w, x0 + t.x + t.w); x++) {
        const v = px[y * w + x];
        low = Math.min(low, v);
        high = Math.max(high, v);
      }
    }
    return high - low < 30;
  });
}

export function drawnProblem(shot, texts, x0, y0) {
  if (!texts.some((t) => t.wanted)) return 'the expected text is not in the overlay page';
  const missing = textsNotDrawn(shot, texts, x0, y0);
  return missing.length ? `not drawn: ${missing.map((m) => m.text).join(' | ')}` : null;
}

export function fullScreenProblem(shot, frame, backdrop, texts, x0, y0) {
  let outside = 0, covered = 0;
  for (let y = 0; y < shot.h; y++) {
    for (let x = 0; x < shot.w; x++) {
      if (x >= frame.x && x < frame.x + frame.w && y >= frame.y && y < frame.y + frame.h) continue;
      outside++;
      covered += Math.abs(shot.px[y * shot.w + x] - backdrop) <= 12;
    }
  }
  if (!outside || covered / outside < 0.98) return `the full-screen app is not what is on screen around the overlay (${covered} of ${outside} pixels)`;
  const problem = drawnProblem(shot, texts, x0, y0);
  return problem && `the overlay is not on screen over the full-screen app: ${problem}`;
}
