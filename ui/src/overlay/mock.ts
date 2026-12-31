import type { LlmIn, OverlayStore } from './store.svelte';
import type { OverlaySource } from './source';
import { ot } from './i18n';
import type { SourceRef, Stream } from '../lib/ipc/bindings';

interface Beat {
  stream: Stream;
  text: string;
}

interface Scenario {
  lang: 'ru' | 'en';
  question: Beat;
  answer: string;
  mine: string;
}

const SCENARIOS: Scenario[] = [
  {
    lang: 'ru',
    question: { stream: 'system', text: 'А что у нас по EBITDA margin и по customer acquisition cost за третий квартал?' },
    answer:
      '**EBITDA margin** вырос с 21,3% до **23,4%** (+2,1 п.п.). **CAC** снизился на 11%, с 86 до 77 тыс. ₽, главным образом за счёт partner-канала. Стоит упомянуть, что в марже есть one-off эффект.',
    mine: 'EBITDA margin вырос до двадцати трёх и четырёх, а CAC упал на одиннадцать процентов благодаря партнёрам.',
  },
  {
    lang: 'en',
    question: { stream: 'system', text: "Got it. And how risky are the one-off items for the Q4 forecast?" },
    answer:
      '**One-off items** added about **1.2 pp** to the Q3 margin, so the Q4 forecast should exclude them. Underlying margin is roughly 22.2%. Suggest showing both numbers.',
    mine: 'The one-offs added around one point two, so I would exclude them from the forecast.',
  },
];

const OPENING: Beat[] = [
  { stream: 'system', text: 'Давайте посмотрим на итоги третьего квартала. Выручка выросла на 18% к прошлому кварталу.' },
  { stream: 'me', text: 'Да, я подготовил отчёт, сейчас покажу слайды.' },
];

export function fakeThumb(i: number): string {
  const c = ['#4b6a9b', '#7a5c9e', '#4f8f7a'][i % 3];
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="160" height="100"><rect width="160" height="100" fill="${c}"/><rect x="12" y="14" width="96" height="8" fill="#fff" opacity=".8"/><rect x="12" y="32" width="136" height="6" fill="#fff" opacity=".5"/><rect x="12" y="46" width="120" height="6" fill="#fff" opacity=".5"/></svg>`;
  return `data:image/svg+xml;utf8,${encodeURIComponent(svg)}`;
}

const SEED_ELAPSED_MS = (47 * 60 + 12) * 1000;

export class MockSource implements OverlaySource {
  #store!: OverlayStore;
  #gen = 0;
  #utt = 1;
  #scenario = 0;
  #answerReq: string | null = null;
  #tick: ReturnType<typeof setInterval> | undefined;
  #autoplay: boolean;

  #dup: boolean;

  constructor(opts: { autoplay?: boolean; duplicate?: boolean } = {}) {
    this.#autoplay = opts.autoplay ?? true;
    this.#dup = opts.duplicate ?? false;
  }

  start(store: OverlayStore): void {
    this.#store = store;
    store.phase = 'recording';
    store.layout ??= { bottom: false, limit: 664, own: null, height: 384, above: 0, inset: 0, revision: 0 };
    store.elapsedMs = SEED_ELAPSED_MS;
    this.#tick = setInterval(() => {
      if (this.#store.phase === 'recording') this.#store.elapsedMs += 1000;
    }, 1000);
    if (this.#autoplay) void this.#run(++this.#gen);
  }

  stop(): void {
    this.#gen++;
    clearInterval(this.#tick);
  }

  async #sleep(ms: number, g: number): Promise<void> {
    await new Promise((r) => setTimeout(r, ms));
    if (g !== this.#gen) throw new Error('cancelled');
  }

  async #say(b: Beat, g: number, wordMs = 140): Promise<void> {
    const utt = this.#utt++;
    const words = b.text.split(' ');
    let acc = '';
    for (let i = 0; i < words.length; i++) {
      acc += (i ? ' ' : '') + words[i];
      this.#store.applyStt(ev(b.stream, utt, i === words.length - 1 ? 'final' : 'partial', acc));
      await this.#sleep(wordMs, g);
    }
  }

  async #answer(text: string, g: number): Promise<void> {
    const s = this.#store;
    const emit = (e: LlmIn) => {
      s.applyLlm(e);
      if (this.#dup) s.applyLlm(e);
    };
    emit({ type: 'start', req_id: 'r' + g, qa_id: 'q' + g });
    this.#answerReq = 'r' + g;
    const chunks = text.match(/.{1,6}/gs) ?? [];
    let seq = 0;
    for (const c of chunks) {
      emit({ type: 'delta', req_id: 'r' + g, seq: seq++, text: c });
      await this.#sleep(38, g);
    }
    emit({ type: 'done', req_id: 'r' + g, truncated: false, usage: null });
  }

  async #run(g: number): Promise<void> {
    const s = this.#store;
    try {
      for (;;) {
        s.reset();
        s.selectTemplate('brief');
        for (const b of OPENING) {
          await this.#say(b, g);
          await this.#sleep(900, g);
        }
        for (let i = 0; i < SCENARIOS.length; i++) {
          const sc = SCENARIOS[(this.#scenario + i) % SCENARIOS.length]!;
          if (i === 1) s.selectTemplate('complement');
          await this.#say(sc.question, g);
          await this.#sleep(500, g);
          this.screenshot();
          await this.#sleep(500, g);
          if (i === 0) this.screenshot();
          await this.#sleep(600, g);
          await this.#answer(sc.answer, g);
          s.setQueue(0);
          await this.#sleep(1200, g);
          await this.#say({ stream: 'me', text: sc.mine }, g, 160);
          await this.#sleep(2500, g);
        }
        await this.#sleep(2500, g);
      }
    } catch {
    }
  }

  ask(): void {
    if (this.#store.streaming) return;
    const sc = SCENARIOS[this.#scenario++ % SCENARIOS.length]!;
    void this.#answer(sc.answer, ++this.#gen).then(() => this.#store.setQueue(0));
  }

  copyAnswer(): void {
    this.#store.markCopied();
  }

  cancelAnswer(): void {
    if (!this.#store.streaming) return;
    const req = this.#answerReq;
    if (!req) return;
    this.#gen++;
    this.#store.applyLlm({ type: 'error', req_id: req, error: { code: 'llm_cancelled', params: {}, detail: null } });
    this.#answerReq = null;
  }

  screenshot(): void {
    const s = this.#store;
    s.setQueue(s.shots + 1, [...s.thumbs, fakeThumb(s.shots)]);
  }

  clearQueue(): void {
    this.#store.setQueue(0);
  }

  submitText(text: string): Promise<boolean> {
    const t = text.trim();
    const cyr = /[Ѐ-ӿ]/.test(t);
    const reply = cyr
      ? `По вашему вопросу «${t}»: коротко, **главное**: цифры по кварталу совпадают с отчётом.`
      : `On "${t}": in short, the **key point** is that the quarterly numbers match the report.`;
    void this.#answer(reply, ++this.#gen);
    return Promise.resolve(true);
  }

  setTemplate(id: string): void {
    this.#store.selectTemplate(id);
  }

  stopRecording(): void {
    const s = this.#store;
    s.phase = 'idle';
  }

  openSource(s: SourceRef): void {
    ((window as unknown as { __ovOpened?: SourceRef[] }).__ovOpened ??= []).push(s);
  }

  fit(height: number, above: number): Promise<void> | void {
    const fail = Reflect.get(window, '__ovFitFail') as 'reject' | 'hang' | 'ignore' | undefined;
    if (fail === 'reject') return Promise.reject(new Error('fit'));
    if (fail === 'hang') return new Promise(() => {});
    if (fail) return;
    ((window as Window & { __ovFit?: number[] }).__ovFit ??= []).push(height);
    const l = this.#store.layout;
    const room = Reflect.get(window, '__ovRoom') as number | undefined;
    this.#store.layout = { bottom: l?.bottom ?? false, limit: l?.limit ?? 664, own: l?.own ?? null, inset: l?.inset ?? 0, height, above: Math.min(above, room ?? above), revision: (l?.revision ?? 0) + 1 };
    const late = Reflect.get(window, '__ovFitLate') as number | undefined;
    if (late) return new Promise((r) => setTimeout(r, late));
  }
  showToOthers(on: boolean): void {
    const s = this.#store;
    s.captureVisible = on;
    s.say(ot(on ? 'overlay.captureVisible.on' : 'overlay.captureVisible.off', s.lang), on, on ? null : 'show');
  }
  openSettings(page?: string): void {
    ((Reflect.get(window, '__ovSettings') as string[] | undefined) ?? (Reflect.set(window, '__ovSettings', []), Reflect.get(window, '__ovSettings') as string[])).push(page ?? 'providers');
  }
  codeAt(line: number): void {
    this.#store.setCodeLine(line);
  }
  resizeReset(): void {
    this.#resize('reset');
  }

  #resize(call: string) {
    ((window as unknown as { __ovResize?: string[] }).__ovResize ??= []).push(call);
  }
  resizeStart(height: number): void {
    this.#resize(`start ${Math.round(height)}`);
  }
  dragStart(): void {
    this.#drag('start');
  }
  dragTo(): void {
    this.#drag('to');
  }
  dragEnd(): void {
    this.#drag('end');
  }
  pillDragStart(): void {
    this.#drag('start');
  }
  pillDragTo(): void {
    this.#drag('to');
  }
  pillDragEnd(): void {
    this.#drag('end');
  }
  #drag(call: string) {
    ((window as Window & { __ovDrag?: string[] }).__ovDrag ??= []).push(call);
  }
  resizeTo(dw: number, dh: number): void {
    this.#resize(`to ${Math.round(dw)} ${Math.round(dh)}`);
  }
  resizeEnd(): void {
    this.#resize('end');
  }

  setMic(on: boolean): void {
    this.#store.micOn = on;
  }

  toggleRecord(): void {
    const s = this.#store;
    s.phase = s.phase === 'recording' ? 'idle' : 'recording';
    if (s.phase === 'recording') {
      s.elapsedMs = 0;
      s.reset();
    }
  }
}

function ev(stream: Stream, utt: number, kind: 'partial' | 'final', text: string) {
  return { stream, utt, rev: 0, kind, text, lang: null, t_start_ns: 0, t_audio_end_ns: 0, t_emit_ns: 0 };
}
