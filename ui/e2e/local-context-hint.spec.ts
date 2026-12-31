import { expect, test } from '@playwright/test';

const T = {
  en: { provider: 'LLM provider', hint: 'a context of at least 16 thousand tokens' },
  ru: { provider: 'Провайдер нейронки', hint: 'с контекстом от 16 тысяч токенов' },
} as const;

for (const lang of ['en', 'ru'] as const) {
  const t = T[lang];

  test(`the context hint stands where a local model is chosen, not for a cloud provider ${lang}`, async ({ page }) => {
    await page.goto(`/main.html?lang=${lang}#/settings/providers`);
    const provider = page.getByRole('combobox', { name: t.provider });
    const hint = page.getByText(t.hint);
    const atProvider = page.locator('.row', { has: provider }).getByText(t.hint);
    await expect(provider).toHaveValue('openrouter');
    await expect(hint).toHaveCount(1);
    await expect(atProvider).toHaveCount(0);
    for (const local of ['ollama', 'lmstudio', 'llama_server']) {
      await provider.selectOption(local);
      await expect(atProvider).toHaveCount(1);
      await expect(hint).toHaveCount(1);
    }
    await provider.selectOption('deepseek');
    await expect(atProvider).toHaveCount(0);
    await expect(hint).toHaveCount(1);
  });
}
