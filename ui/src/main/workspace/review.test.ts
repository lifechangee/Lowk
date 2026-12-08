import { describe, expect, it } from 'vitest';
import { boldParts, pointsMarkdown, reviewText, type ReviewLabels, type ReviewQa } from './review';

const labels: ReviewLabels = {
  title: 'Разбор вопросов', points: 'Главное', questions: 'Вопросы', hint: 'Подсказка ИИ', myAnswer: 'Мой ответ', noAnswer: 'не записан',
  origin: (o) => ({ system: 'собеседник', me: 'моя речь', typed: 'напечатано', screenshot: 'скриншот' })[o],
};
const clock = (s: number) => `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;

describe('pointsMarkdown', () => {
  it('drops the model-written questions section in both languages and keeps the rest', () => {
    const md = '## Вопросы ко мне и мои ответы\n- **Q?** → Мой ответ: a\n\n## Главное\n- Один\n- Два\n\n## Questions to me\n- x';
    expect(pointsMarkdown(md)).toBe('## Главное\n- Один\n- Два');
  });
  it('is empty for no summary', () => {
    expect(pointsMarkdown(null)).toBe('');
  });
});

describe('boldParts', () => {
  it('splits **bold**', () => {
    expect(boldParts('a **b** c')).toEqual([{ b: false, t: 'a ' }, { b: true, t: 'b' }, { b: false, t: ' c' }]);
  });
});

describe('reviewText', () => {
  const qa: ReviewQa[] = [
    { at_s: 84, question: 'Расскажите о себе.', answer: '**Кратко:** опыт.', my_answer: 'Я разработчик.', my_answer_at_s: 90, origin: 'system' },
    { at_s: 130, question: 'Что такое EBITDA?', answer: 'Прибыль.', my_answer: null, my_answer_at_s: null, origin: 'typed' },
    { at_s: 200, question: '(скриншот)', answer: 'График.', my_answer: '  ', my_answer_at_s: null, origin: null },
  ];
  it('lists the main points and every question in order with the origin, hint and my answer', () => {
    const text = reviewText('Собес', '## Главное\n- Первый пункт\n- Второй **важный**', qa, labels, clock);
    expect(text).toBe([
      'Разбор вопросов: Собес', '', 'Главное', '- Первый пункт', '- Второй важный', '', 'Вопросы', '',
      '1. [1:24 · собеседник] Расскажите о себе.', '   Подсказка ИИ: Кратко: опыт.', '   Мой ответ [1:30]: Я разработчик.', '',
      '2. [2:10 · напечатано] Что такое EBITDA?', '   Подсказка ИИ: Прибыль.', '   Мой ответ: не записан', '',
      '3. [3:20] (скриншот)', '   Подсказка ИИ: График.', '   Мой ответ: не записан',
    ].join('\n'));
  });
  it('works before the main points exist', () => {
    expect(reviewText('T', null, qa.slice(1, 2), labels, clock)).not.toContain('Главное');
  });
});
