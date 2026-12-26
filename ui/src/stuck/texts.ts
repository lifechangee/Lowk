import type { StuckScreen } from '../lib/ipc/bindings';

type View = StuckScreen['view'];
export type Button = 'restart' | 'discard_edit' | 'later' | 'open_document' | 'open' | 'close' | 'show_file';
export type Part = string | { b: string; tail?: string };
export type Win = {
  warn: boolean;
  title: string;
  lines: Part[][];
  call?: { name: string; length: string };
  buttons: { id: Button; label: string; saving?: string }[];
};

export function length(s: number, ru: boolean): string {
  if (s < 60) return ru ? `${s} сек` : `${s} s`;
  const m = Math.round(s / 60);
  const h = Math.floor(m / 60);
  const min = (n: number | string) => (ru ? `${n} мин` : `${n} min`);
  const hours = ru ? `${h} ч` : `${h} h`;
  if (!h) return min(m);
  return m % 60 ? `${hours} ${min(String(m % 60).padStart(2, '0'))}` : hours;
}

const RU = {
  stuck: 'Прошлый звонок завис при сохранении',
  restartFirst: 'Чтобы начать новый, перезапустите Lowk.',
  onDisk: 'Расшифровка на диске, может пропасть последняя фраза.',
  lost: 'Часть расшифровки не записалась и пропадёт.',
  unsaved: (b: string): Part[] => ['Правка в документе ', { b }, ' не сохранена.'],
  failedTitle: 'Правку сохранить не удалось',
  failed: (b: string): Part[] => ['Скопируйте её из документа ', { b, tail: ',' }, ' иначе при перезапуске она пропадёт.'],
  restarting: 'Lowk перезапускается',
  comesBack: 'После запуска звонок восстановится сам',
  recovered: 'Звонок восстановлен',
  partly: 'Звонок восстановлен не полностью',
  notRecovered: 'Звонок не восстановился',
  inFile: 'Расшифровка осталась в файле на диске',
  untitled: 'Без названия',
  restart: 'Перезапустить',
  later: 'Позже',
  saveRestart: 'Сохранить правку и перезапустить',
  saving: 'Сохраняю правку…',
  openDoc: 'Открыть документ',
  discard: 'Перезапустить без правки',
  open: 'Открыть',
  close: 'Закрыть',
  showFile: 'Показать файл',
};

const EN: typeof RU = {
  stuck: 'The last call got stuck while saving',
  restartFirst: 'Restart Lowk to start a new one.',
  onDisk: 'The transcript is on disk, the last phrase may be lost.',
  lost: 'Part of the transcript was not saved and will be lost.',
  unsaved: (b) => ['Your edit in ', { b }, ' is not saved.'],
  failedTitle: 'The edit could not be saved',
  failed: (b) => ['Copy it from ', { b, tail: ',' }, ' or it will be lost on restart.'],
  restarting: 'Lowk is restarting',
  comesBack: 'The call will be recovered after the start',
  recovered: 'Call recovered',
  partly: 'Call partly recovered',
  notRecovered: 'The call could not be recovered',
  inFile: 'The transcript is still in a file on disk',
  untitled: 'Untitled',
  restart: 'Restart',
  later: 'Later',
  saveRestart: 'Save edit and restart',
  saving: 'Saving the edit…',
  openDoc: 'Open document',
  discard: 'Restart without the edit',
  open: 'Open',
  close: 'Close',
  showFile: 'Show file',
};

export function windowFor(view: View, ru: boolean): Win {
  const t = ru ? RU : EN;
  const name = (title: string) => title.trim() || t.untitled;
  const later = { id: 'later' as const, label: t.later };
  const close = { id: 'close' as const, label: t.close };
  switch (view.kind) {
    case 'stuck':
      return { warn: true, title: t.stuck, lines: [[t.restartFirst, ...(view.lost_lines ? [] : [' ' + t.onDisk])], ...(view.lost_lines ? [[t.lost]] : [])], buttons: [{ id: 'restart', label: t.restart }, later] };
    case 'unsaved':
    case 'saving': {
      const edit = t.unsaved(name(view.title));
      const lines = view.lost_lines ? [[t.lost], edit] : [[t.onDisk + ' ', ...edit]];
      const go = { id: 'restart' as const, label: t.saveRestart, ...(view.kind === 'saving' ? { saving: t.saving } : {}) };
      return { warn: true, title: t.stuck, lines, buttons: [go, later] };
    }
    case 'save_failed':
      return { warn: true, title: t.failedTitle, lines: [t.failed(name(view.title))], buttons: [{ id: 'open_document', label: t.openDoc }, { id: 'discard_edit', label: t.discard }] };
    case 'restarting':
      return { warn: false, title: t.restarting, lines: [[t.comesBack]], buttons: [] };
    case 'recovered':
      return { warn: view.partly, title: view.partly ? t.partly : t.recovered, lines: [], call: { name: name(view.title), length: length(view.duration_s, ru) }, buttons: [{ id: 'open', label: t.open }, close] };
    case 'failed':
      return { warn: true, title: t.notRecovered, lines: [[t.inFile]], buttons: [{ id: 'show_file', label: t.showFile }, close] };
  }
}
