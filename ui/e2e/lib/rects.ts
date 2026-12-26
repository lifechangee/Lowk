import type { Page } from '@playwright/test';

export const rects = (page: Page, ...selectors: string[]) =>
  page.evaluate((all) => all.map((s) => document.querySelector(s)!.getBoundingClientRect().toJSON() as DOMRect), selectors);
