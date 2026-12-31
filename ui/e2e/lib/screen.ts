import type { Page } from '@playwright/test';

export const screenFromClient = (page: Page) =>
  page.addInitScript(() => {
    for (const [screen, client] of [['screenX', 'clientX'], ['screenY', 'clientY']] as const) {
      Object.defineProperty(MouseEvent.prototype, screen, { configurable: true, get(this: MouseEvent) { return this[client] + 100; } });
    }
  });
