// «Разбор вопросов»: the Assist result of a call (main points + every question → hint → «Мой ответ»), mock IPC.
import { expect, test } from '@playwright/test';

const CALL = '01JC8Z3K6Q9X2M4N7R5T0V0101';
const SHOTS = '/private/tmp/claude-501/s/025459540078/scratchpad/p5-shots';
const T = {
  ru: { tab: 'Разбор вопросов', origins: ['собеседник', 'напечатано', 'скриншот'], more: 'ещё', none: 'не записан', points: 'Главное', summary: 'Саммари', aiq: 'Вопросы к AI' },
  en: { tab: 'Question review', origins: ['other side', 'typed', 'screenshot'], more: 'more', none: 'not recorded', points: 'Main points', summary: 'Summary', aiq: 'AI questions' },
} as const;

for (const lang of ['ru', 'en'] as const) {
  const t = T[lang];
  test.describe(`review (${lang})`, () => {
    test('an Assist call shows main points and a card per question, in order', async ({ page }) => {
      await page.addInitScript(() => {
        Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: (s: string) => { (window as unknown as { __copied: string }).__copied = s; return Promise.resolve(); } } });
      });
      await page.setViewportSize({ width: 1200, height: 900 });
      await page.goto(`/main.html?lang=${lang}&callScenario=assist#/call/${CALL}`);
      const tab = page.getByRole('tab', { name: t.tab });
      await expect(tab).toBeVisible();
      await expect(page.getByRole('tab', { name: t.summary })).toHaveCount(0);
      await expect(page.getByRole('tab', { name: t.aiq })).toHaveCount(0);
      await tab.click();
      const box = page.getByTestId('summary-tab');
      await expect(box.locator('[data-testid=md]').getByRole('heading').first()).toBeVisible();
      await expect(box.locator('[data-testid=md] li')).toHaveCount(3);

      const cards = page.getByTestId('qa-card');
      await expect(cards).toHaveCount(3);
      // origins: system speech, typed, screenshot
      for (let i = 0; i < 3; i++) await expect(cards.nth(i).getByTestId('qa-origin')).toHaveText(t.origins[i]!);
      await expect(cards.nth(0).getByTestId('qa-question')).toContainText('EBITDA');
      // my answer present vs. missing
      await expect(cards.nth(0).getByTestId('qa-mine')).toContainText('двадцати трёх');
      await expect(cards.nth(2).getByTestId('qa-no-answer')).toHaveText(t.none);
      // a short hint has no «ещё»; the long one is clamped to ~3 lines and expands
      await expect(cards.nth(0).getByTestId('qa-more')).toHaveCount(0);
      const hint = cards.nth(2).getByTestId('qa-hint');
      const more = cards.nth(2).getByTestId('qa-more');
      await expect(more).toHaveText(t.more);
      const clamped = await hint.evaluate((e) => e.clientHeight);
      expect(clamped).toBeLessThanOrEqual(3 * 20 + 2);
      await page.screenshot({ path: `${SHOTS}/review-${lang}.png`, fullPage: false });
      await page.getByTestId('qa-cards').screenshot({ path: `${SHOTS}/review-${lang}-cards.png` });
      await more.click();
      await expect.poll(() => hint.evaluate((e) => e.clientHeight)).toBeGreaterThan(clamped);
      await page.screenshot({ path: `${SHOTS}/review-${lang}-expanded.png`, fullPage: false });

      // copy: the whole review as plain text
      await box.getByRole('button', { name: lang === 'ru' ? 'Копировать' : 'Copy' }).click();
      const copied = await page.evaluate(() => (window as unknown as { __copied: string }).__copied);
      expect(copied.startsWith(`${t.tab}:`)).toBe(true);
      expect(copied).toContain(t.points);
      expect(copied).not.toContain('**');
      const at = (s: string) => copied.indexOf(s);
      expect(at('сейчас EBITDA margin')).toBeGreaterThan(at(t.points));
      expect(at('сейчас EBITDA margin')).toBeLessThan(at('объясните рост CAC'));
      expect(at('объясните рост CAC')).toBeLessThan(at('Какой срок интеграции'));
      expect(copied).toContain(`${t.origins[1]}]`);
      expect(copied).toContain(t.none);
    });

    test('the timestamp opens the transcript at that moment', async ({ page }) => {
      await page.goto(`/main.html?lang=${lang}&callScenario=assist#/call/${CALL}`);
      await page.getByRole('tab', { name: t.tab }).click();
      await page.getByTestId('qa-jump').nth(1).click();
      await expect(page.locator('.ln.hit')).toBeVisible();
      await expect(page.getByRole('tab', { name: lang === 'ru' ? 'Транскрипт' : 'Transcript' })).toHaveAttribute('aria-selected', 'true');
    });

    test('a Listen call keeps its own result tab and the AI questions tab', async ({ page }) => {
      await page.goto(`/main.html?lang=${lang}&callScenario=listen#/call/${CALL}`);
      await expect(page.getByRole('tab', { name: t.summary })).toBeVisible();
      await expect(page.getByRole('tab', { name: t.aiq })).toBeVisible();
      await expect(page.getByRole('tab', { name: t.tab })).toHaveCount(0);
    });

    test('a call without a saved scenario is unchanged', async ({ page }) => {
      await page.goto(`/main.html?lang=${lang}#/call/${CALL}`);
      await expect(page.getByRole('tab', { name: t.summary })).toBeVisible();
      await expect(page.getByRole('tab', { name: t.tab })).toHaveCount(0);
    });
  });
}
