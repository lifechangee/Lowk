import type { AiIssue, Scenario, SourceRef, LlmEvent, OverlayMode, OverlayVisibility, PillEdge, QaUpdate, SessionPhase, SttEvent, Template, ToneKind } from '../lib/ipc/bindings';
import type { Lang } from '../lib/i18n';
import { keyLabels, type KeyLabels } from './keys';
import { GRID_COLS, GRID_ROWS, PRESETS, kFromTransparency, parseGrid, toneToVars, type ToneEvent, type ToneVars } from './tone';

export type LlmIn = LlmEvent & { seq?: number };

export interface SubLine {
  stream: 'me' | 'system';
  utt: number;
  rev: number;
  text: string;
  partial: boolean;
}

export const MAX_SUB_LINES = 60;

export type ChainStage = 'question' | 'hint' | 'my';

export const DEFAULT_TEMPLATES: Template[] = [
  { id: 'explain', names: { ru: 'Объясни', en: 'Explain' }, instruction: '' },
  { id: 'brief', names: { ru: 'Кратко ответить', en: 'Brief answer' }, instruction: '' },
  { id: 'complement', names: { ru: 'Дополни мой ответ', en: 'Complement my answer' }, instruction: '', needs_my_answer: true },
  { id: 'say', names: { ru: 'Что сказать?', en: 'What to say?' }, instruction: '' },
  { id: 'factcheck', names: { ru: 'Фактчек', en: 'Fact-check' }, instruction: '' },
  { id: 'followup', names: { ru: 'Follow-up вопросы', en: 'Follow-up questions' }, instruction: '' },
  { id: 'recap', names: { ru: 'Рекап за 5 минут', en: '5-minute recap' }, instruction: '' },
];

export class OverlayStore {
  lang = $state<Lang>('ru');
  mode = $state<OverlayMode>('passive');
  phase = $state<SessionPhase>('idle');
  micOn = $state(true);
  micAuto = $state(false);
  elapsedMs = $state(0);
  tone = $state<ToneVars>(PRESETS.dark);
  toneKind = $state<ToneKind>('dark');
  grid = $state<ToneVars[] | null>(null);
  transparency = $state(60);
  fontPx = $state(13);
  visibility = $state<OverlayVisibility>('recording_only');
  pillEdge = $state<PillEdge>('right');
  isMac = $state(true);
  keysOverride = $state<Partial<KeyLabels> | null>(null);
  keys = $derived<KeyLabels>({ ...keyLabels(this.isMac), ...this.keysOverride });
  pillWindow = $state<boolean | null>(null);
  serverMyAnswer = false;
  sentinel = $state(false);
  captureVisible = $state(false);
  holdDegraded = $state(false);

  templates = $state<Template[]>(DEFAULT_TEMPLATES);
  scenario = $state<Scenario | null>(null);
  scenarioMenuOpen = $state(false);
  templateId = $state('explain');
  menuOpen = $state(false);

  lines = $state<SubLine[]>([]);
  sub = $derived<SubLine | null>(this.lines.length ? this.lines[this.lines.length - 1]! : null);
  sttError = $state<{ recoverable: boolean } | null>(null);
  sttLoading = $state(false);
  audioLost = $state(false);
  stopAfterLostMin = $state(60);
  aiIssue = $state<AiIssue | null>(null);
  sttBehind = $state(0);
  sttDropped = $state(false);
  notice = $state<string | null>(null);
  answer = $state('');
  streaming = $state(false);
  cancelled = $state(false);
  copied = $state(false);
  answerError = $state(false);
  errorCode = $state<string | null>(null);
  errorDetail = $state<string | null>(null);
  sources = $state<SourceRef[]>([]);
  withheld = $state(0);
  citeRefs = $state<Record<number, SourceRef>>({});
  hasAnswered = $state(false);
  model = $state('DeepSeek V4.1 Flash');
  imagesSent = $state(0);
  myAnswer = $state('');
  myAnswerState = $state<QaUpdate['state']>('before_first_ask');
  myAnswerPartial = $state('');
  myAnswerElapsedMs = $state(0);
  myAnswerQaId: QaUpdate['qa_id'] = null;
  armed = $state(false);
  stage = $state<ChainStage>('question');

  shots = $state(0);
  thumbs = $state<string[]>([]);
  toast = $state<string | null>(null);

  k = $derived(kFromTransparency(this.transparency));
  cells = $derived(this.grid ?? Array.from({ length: GRID_COLS * GRID_ROWS }, () => this.tone));
  template = $derived(this.templates.find((x) => x.id === this.templateId) ?? this.templates[0]);
  recording = $derived(this.phase === 'recording');
  showPill = $derived(this.pillWindow ?? (this.visibility === 'pill' && this.phase !== 'recording' && this.phase !== 'paused'));

  #toastTimer: ReturnType<typeof setTimeout> | undefined;
  #copyTimer: ReturnType<typeof setTimeout> | undefined;
  #req: string | null = null;
  #started = new Set<string>();
  #seq = -1;
  #slowTimer: ReturnType<typeof setInterval> | undefined;
  #myAnswerTimer: ReturnType<typeof setInterval> | undefined;
  #askStartedAt = 0;
  slowSeconds = $state(0);
  askSeq = $state(0);

  applyStt(e: SttEvent): void {
    const stream = e.stream;
    const partial = e.kind === 'partial';
    this.sttError = null;
    let i = -1;
    for (let k = this.lines.length - 1; k >= 0; k--) {
      const l = this.lines[k]!;
      if (l.stream === stream && l.utt === e.utt) {
        i = k;
        break;
      }
    }
    if (i >= 0) {
      const cur = this.lines[i]!;
      if (e.rev < cur.rev || (partial && !cur.partial)) return;
      this.lines[i] = { stream, utt: e.utt, rev: e.rev, text: e.text, partial };
    } else {
      for (const l of this.lines) if (l.stream === stream && l.partial) l.partial = false;
      this.lines.push({ stream, utt: e.utt, rev: e.rev, text: e.text, partial });
      if (this.lines.length > MAX_SUB_LINES) this.lines.splice(0, this.lines.length - MAX_SUB_LINES);
    }
    if (!partial) {
      if (stream === 'system' && this.stage !== 'hint') this.stage = 'question';
      if (stream === 'me' && this.armed && !this.serverMyAnswer) {
        this.myAnswer = (this.myAnswer ? this.myAnswer + ' ' : '') + e.text.trim();
        this.stage = 'my';
      }
    }
  }

  applyLlm(e: LlmIn): void {
    if (e.type === 'start') {
      if (this.#req === e.req_id) return;
      this.#req = e.req_id;
      this.#started.add(e.req_id);
      this.#seq = -1;
      this.answer = '';
      this.answerError = false;
      this.cancelled = false;
      this.copied = false;
      this.errorCode = null;
      this.errorDetail = null;
      this.sources = [];
      this.withheld = 0;
      this.imagesSent = 0;
      this.streaming = true;
      this.askSeq++;
      this.#askStartedAt = Date.now();
      this.slowSeconds = 0;
      clearInterval(this.#slowTimer);
      this.#slowTimer = setInterval(() => {
        if (this.streaming && !this.answer) this.slowSeconds = Math.floor((Date.now() - this.#askStartedAt) / 1000);
      }, 250);
      this.hasAnswered = true;
      this.armed = false;
      this.stage = 'hint';
    } else if (e.type === 'meta') {
      if (this.#req !== e.req_id) return;
      this.model = modelLabel(e.model);
      this.imagesSent = e.images;
    } else if (e.type === 'sources') {
      if (this.#req !== e.req_id) return;
      this.sources = e.sources;
      this.withheld = e.withheld;
      for (const s of e.sources) if (typeof s.cite === 'number' && !(s.cite in this.citeRefs)) this.citeRefs[s.cite] = s;
    } else if (e.type === 'delta') {
      if (this.#req !== e.req_id || !this.streaming) return;
      if (typeof e.seq === 'number') {
        if (e.seq <= this.#seq) return;
        this.#seq = e.seq;
      }
      this.answer += e.text;
      if (this.answer) clearInterval(this.#slowTimer);
    } else if (e.type === 'done') {
      if (!this.streaming || this.#req !== e.req_id) return;
      this.streaming = false;
      clearInterval(this.#slowTimer);
      this.armed = true;
    } else {
      if (this.#req !== null && this.#req !== e.req_id) {
        if (this.#started.has(e.req_id)) return;
        this.answerError = true;
        this.errorCode = e.error.code;
        this.errorDetail = e.error.detail ?? null;
        return;
      }
      this.streaming = false;
      clearInterval(this.#slowTimer);
      if (e.error.code === 'llm_cancelled') {
        this.cancelled = true;
        return;
      }
      this.answerError = true;
      this.errorCode = e.error.code;
      this.errorDetail = e.error.detail ?? null;
    }
  }

  applyMyAnswer(text: string): void {
    this.myAnswer = text;
    if (text) this.stage = 'my';
  }

  backdateAsk(ms: number): void {
    this.#askStartedAt -= ms;
    this.slowSeconds = Math.floor((Date.now() - this.#askStartedAt) / 1000);
  }

  applyQa(e: QaUpdate): void {
    if (e.state === 'closed' && e.qa_id !== this.myAnswerQaId) return;
    clearInterval(this.#myAnswerTimer);
    this.myAnswerState = e.state;
    this.myAnswerQaId = e.qa_id;
    this.myAnswer = e.text;
    this.myAnswerPartial = e.partial_text;
    this.myAnswerElapsedMs = e.elapsed_ms;
    if (e.state === 'listening') this.#myAnswerTimer = setInterval(() => (this.myAnswerElapsedMs += 1000), 1000);
    if (e.text || e.partial_text) this.stage = 'my';
  }

  applyTone(t: ToneEvent): void {
    this.toneKind = t.tone;
    const global = toneToVars(t);
    const grid = parseGrid(t);
    this.grid = grid;
    this.tone = grid ? { ...global, smin: Math.max(global.smin, ...grid.map((c) => c.smin)) } : global;
  }

  setMode(m: OverlayMode): void {
    this.mode = m;
    if (m !== 'interactive' && m !== 'hover') { this.menuOpen = false; this.scenarioMenuOpen = false; }
  }

  setQueue(shots: number, thumbs: string[] = []): void {
    this.shots = shots;
    this.thumbs = thumbs.slice(-3);
    if (shots === 0) this.thumbs = [];
  }

  flash(msg: string): void {
    this.toast = msg;
    clearTimeout(this.#toastTimer);
    this.#toastTimer = setTimeout(() => (this.toast = null), 1600);
  }

  markCopied(): void {
    this.copied = true;
    clearTimeout(this.#copyTimer);
    this.#copyTimer = setTimeout(() => (this.copied = false), 1500);
  }

  setScenario(scenario: Scenario | null): void {
    if (this.scenario !== scenario) {
      this.scenario = scenario;
      this.templateId = scenario === 'assist' ? 'brief' : scenario === 'run' ? 'say' : 'explain';
    }
    this.scenarioMenuOpen = false;
  }

  selectTemplate(id: string): void {
    this.templateId = id;
    this.menuOpen = false;
  }

  reset(): void {
    this.lines = [];
    this.sttError = null;
    this.aiIssue = null;
    this.answer = '';
    this.streaming = false;
    clearInterval(this.#slowTimer);
    this.slowSeconds = 0;
    this.answerError = false;
    this.cancelled = false;
    this.copied = false;
    this.errorCode = null;
    this.errorDetail = null;
    this.sources = [];
    this.withheld = 0;
    this.citeRefs = {};
    this.imagesSent = 0;
    this.hasAnswered = false;
    this.myAnswer = '';
    this.myAnswerPartial = '';
    this.myAnswerElapsedMs = 0;
    this.myAnswerState = 'before_first_ask';
    this.myAnswerQaId = null;
    clearInterval(this.#myAnswerTimer);
    this.armed = false;
    this.#req = null;
    this.#started.clear();
    this.stage = 'question';
    this.shots = 0;
    this.thumbs = [];
  }
}

export function modelLabel(slug: string): string {
  if (slug.startsWith('deepseek/deepseek-v4.1-flash')) return 'DeepSeek V4.1 Flash';
  const name = slug.split('/').pop() || slug;
  return name;
}

export function formatElapsed(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const p = (n: number) => String(n).padStart(2, '0');
  return `${p(h)}:${p(m)}:${p(s % 60)}`;
}

export function splitBold(s: string): { text: string; bold: boolean }[] {
  const out: { text: string; bold: boolean }[] = [];
  const re = /\*\*(.+?)\*\*/gs;
  let last = 0;
  for (const m of s.matchAll(re)) {
    if (m.index > last) out.push({ text: s.slice(last, m.index), bold: false });
    out.push({ text: m[1]!, bold: true });
    last = m.index + m[0].length;
  }
  if (last < s.length) out.push({ text: s.slice(last), bold: false });
  return out;
}
