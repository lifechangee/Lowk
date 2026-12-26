import type { Page } from '@playwright/test';

export const rects = (page: Page, ...selectors: string[]) =>
  page.evaluate(
    (all) =>
      all.map((s) => {
        const found = document.querySelectorAll(s);
        const r = found[0]?.getBoundingClientRect();
        if (found.length !== 1 || (!r!.width && !r!.height)) throw new Error(`rects: ${s} matched ${found.length} element(s), need exactly one that is rendered`);
        return r!.toJSON() as DOMRect;
      }),
    selectors,
  );
