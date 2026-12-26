import { describe, expect, it } from 'vitest';
import { readOn, words } from './reading';

const answer = [
  '**Коротко:** маржа выросла до 23,4%, но часть роста разовая. [1]',
  'Без разовых статей получается около 22,2%, и это честная база для прогноза.',
  'Стоимость привлечения клиента снизилась на 11%. [2]',
  'Да, 77.',
  'Главная причина в партнёрском канале.',
];
const read = (text: string, said = -1) => readOn({ said, used: 0 }, answer, words(text)).said;

describe('reading aloud', () => {
  it('follows sentences read almost word for word', () => {
    expect(read('коротко маржа')).toBe(-1);
    expect(read('Коротко, маржа выросла до двадцати трёх и четырёх, но часть роста разовая')).toBe(0);
    expect(read('Маржа выросла, но часть роста разовая. Без разовых статей получается около двадцати двух, это честная база для прогноза')).toBe(1);
  });
  it('steps over one skipped sentence and one without words', () => {
    expect(read('Стоимость привлечения клиентов снизилась на одиннадцать процентов', 0)).toBe(2);
    expect(read('Главная причина в партнёрском канале', 2)).toBe(4);
  });
  it('stays in place on other talk and never goes back', () => {
    expect(read('Подождите, давайте сначала обсудим сроки и бюджет проекта', 1)).toBe(1);
    expect(read('Коротко, маржа выросла, но часть роста разовая', 2)).toBe(2);
  });
});
