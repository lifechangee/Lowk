import { describe, expect, it } from 'vitest';
import { chatText, parseItem, parseMeeting, stampSeconds } from './meeting';

const RU = '## Решения\n- Берём вариант Б (зафиксировано 00:01:10)\n- Релиз в пятницу\n\n## Задачи\n- **Аня:** прислать смету (срок: среда) (зафиксировано 00:02:05)\n- **Пётр:** созвониться с клиентом\n- Подготовить демо (срок: четверг)\n\n## Открытые вопросы\n- Кто тестирует **платежи**?\n';
const EN = '## Decisions\n- Go with option B (pinned 00:01:10)\n\n## Tasks\n- **Anna:** send the estimate (due: Wednesday)\n- **Pete:** call the client\n\n## Open questions\n- Who tests payments?\n';

describe('parseMeeting', () => {
  it('reads sections, kinds and the pin / deadline tags', () => {
    const s = parseMeeting(RU);
    expect(s.map((x) => [x.kind, x.items.length])).toEqual([['decisions', 2], ['tasks', 3], ['questions', 1]]);
    expect(s[0]!.items[0]).toEqual({ text: 'Берём вариант Б', who: null, due: null, pinnedAt: '00:01:10' });
    expect(s[0]!.items[1]!.pinnedAt).toBeNull();
    expect(s[1]!.items[0]).toEqual({ text: 'прислать смету', who: 'Аня', due: 'среда', pinnedAt: '00:02:05' });
    expect(s[1]!.items[2]).toEqual({ text: 'Подготовить демо', who: null, due: 'четверг', pinnedAt: null });
    expect(s[2]!.items[0]!.text).toBe('Кто тестирует платежи?');
  });
  it('knows the English headings and tags, and drops empty sections', () => {
    const s = parseMeeting(`${EN}\n## Pinned\n`);
    expect(s.map((x) => x.kind)).toEqual(['decisions', 'tasks', 'questions']);
    expect(s[0]!.items[0]!.pinnedAt).toBe('00:01:10');
    expect(s[1]!.items[0]!.due).toBe('Wednesday');
  });
  it('keeps the fallback «Зафиксировано» section and unknown ones', () => {
    const s = parseMeeting('## Зафиксировано\n- [00:00:40] Собеседник: Берём Б (зафиксировано 00:01:10)\n\n## Прочее\n- x');
    expect(s.map((x) => x.kind)).toEqual(['pinned', 'other']);
    expect(s[0]!.items[0]!.pinnedAt).toBe('00:01:10');
  });
  it('is empty for no summary', () => {
    expect(parseMeeting(null)).toEqual([]);
  });
});

describe('parseItem', () => {
  it('does not take a deadline-looking text in the middle for a tag', () => {
    expect(parseItem('Обсудили (срок: позже) и разошлись', true).due).toBeNull();
  });
});

describe('stampSeconds', () => {
  it('reads hh:mm:ss', () => expect(stampSeconds('01:02:03')).toBe(3723));
});

describe('chatText', () => {
  it('formats a Russian result for Telegram: bullets, «кто — что — срок», no markdown', () => {
    const t = chatText('Daily', '9 дек', RU, { title: 'Итоги встречи' });
    expect(t).toBe([
      'Итоги встречи: Daily, 9 дек',
      '',
      'Решения',
      '• Берём вариант Б',
      '• Релиз в пятницу',
      '',
      'Задачи',
      '• Аня — прислать смету — среда',
      '• Пётр — созвониться с клиентом',
      '• Подготовить демо — четверг',
      '',
      'Открытые вопросы',
      '• Кто тестирует платежи?',
    ].join('\n'));
    expect(t).not.toMatch(/\*\*|##|зафиксировано/);
  });
  it('formats an English result and omits empty sections and an empty date', () => {
    const t = chatText('Sync', '', EN.replace('## Open questions\n- Who tests payments?\n', '## Open questions\n'), { title: 'Meeting summary' });
    expect(t).toBe(['Meeting summary: Sync', '', 'Decisions', '• Go with option B', '', 'Tasks', '• Anna — send the estimate — Wednesday', '• Pete — call the client'].join('\n'));
  });
  it('is just the heading when nothing was found', () => {
    expect(chatText('X', '', '', { title: 'T' })).toBe('T: X');
  });
});
