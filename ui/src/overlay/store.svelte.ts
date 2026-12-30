import type { AiIssue, Scenario, SourceRef, LlmEvent, OverlayMode, OverlayVisibility, PillEdge, MicIssue, SystemIssue, OverlayLayout, SessionPhase, SttEvent, Template, ToneKind } from '../lib/ipc/bindings';
import type { Lang } from '../lib/i18n';
import { ot } from './i18n';
import { keyLabels, type KeyLabels } from './keys';
import { answerBlocks, blockSentences } from './blocks';
import { fences, splitBold } from './cite';
import { readOn, words, type Reading } from './reading';
import { GRID_COLS, GRID_ROWS, PRESETS, parseGrid, toneToVars, type ToneEvent, type ToneVars } from './tone';

export type LlmIn = LlmEvent & { seq?: number };

export interface SubLine {
  stream: 'me' | 'system';
  utt: number;
  rev: number;
  text: string;
  partial: boolean;
}

export const MAX_SUB_LINES = 60;

export const NOTE_MS = 8000;

export interface Note {
  text: string;
  amber: boolean;
  action: 'show' | 'permissions' | null;
}

export const LIVE_CODE = 'livecode';

export interface SttFailure {
  recoverable: boolean;
  code?: string | null;
  service?: string | null;
}

export function sttRefused(e: SttFailure): boolean {
  return !e.recoverable && (e.code === 'no_credit' || e.code === 'api_key_rejected');
}

export const DEFAULT_TEMPLATES: Template[] = [
  { id: 'brief', names: { ru: 'Кратко ответить', en: 'Brief answer' }, instruction: '' },
  { id: LIVE_CODE, names: { ru: 'Лайвкодинг', en: 'Live coding' }, instruction: '' },
  { id: 'complement', names: { ru: 'Дополни мой ответ', en: 'Complement my answer' }, instruction: '', needs_my_answer: true },
  { id: 'say', names: { ru: 'Что сказать?', en: 'What to say?' }, instruction: '' },
  { id: 'factcheck', names: { ru: 'Фактчек', en: 'Fact-check' }, instruction: '' },
  { id: 'followup', names: { ru: 'Follow-up вопросы', en: 'Follow-up questions' }, instruction: '' },
  { id: 'recap', names: { ru: 'Рекап за 5 минут', en: '5-minute recap' }, instruction: '' },
  { id: 'explain', names: { ru: 'Объясни', en: 'Explain' }, instruction: '' },
];

export class OverlayStore {
  lang = $state<Lang>('ru');
  mode = $state<OverlayMode>('passive');
  phase = $state<SessionPhase>('idle');
  micOn = $state(true);
  micAuto = $state(false);
  micIssue = $state<MicIssue | null>(null);
  elapsedMs = $state(0);
  tone = $state<ToneVars>(PRESETS.dark);
  toneKind = $state<ToneKind>('dark');
  grid = $state<ToneVars[] | null>(null);
  transparency = $state(25);
  fontPx = $state(13);
  visibility = $state<OverlayVisibility>('recording_only');
  pillEdge = $state<PillEdge>('right');
  isMac = $state(true);
  keysOverride = $state<Partial<KeyLabels> | null>(null);
  keys = $derived<KeyLabels>({ ...keyLabels(this.isMac), ...this.keysOverride });
  pillWindow = $state<boolean | null>(null);
  #layout = $state<OverlayLayout | null>(null);
  get layout(): OverlayLayout | null {
    return this.#layout;
  }
  set layout(next: OverlayLayout | null) {
    if (next && this.#layout && next.revision < this.#layout.revision) return;
    this.#layout = next;
  }
  typing = $state(false);
  panel = $state(0);
  menuAbove = $state<boolean | null>(false);
  sentinel = $state(false);
  captureVisible = $state(false);
  holdDegraded = $state(false);

  templates = $state<Template[]>(DEFAULT_TEMPLATES);
  scenario = $state<Scenario | null>(null);
  templateId = $state('explain');
  menuOpen = $state(false);
  still = $state(false);

  lines = $state<SubLine[]>([]);
  sub = $derived<SubLine | null>(this.lines.length ? this.lines[this.lines.length - 1]! : null);
  sttErrors = $state<Partial<Record<SubLine['stream'], SttFailure>>>({});
  sttError = $derived(Object.values(this.sttErrors).find(sttRefused) ?? Object.values(this.sttErrors).find((e) => !e.recoverable) ?? Object.values(this.sttErrors)[0] ?? null);
  systemIssue = $state<SystemIssue | null>(null);
  sttLoading = $state(false);
  audioLost = $state(false);
  cloudCut = $state(false);
  stopAfterLostMin = $state(60);
  aiIssue = $state<AiIssue | null>(null);
  aiService = $state<string | null>(null);
  sttBehind = $state(0);
  sttDropped = $state(false);
  notice = $state<string | null>(null);
  answer = $state('');
  streaming = $state(false);
  cancelled = $state(false);
  copied = $state(false);
  answerError = $state(false);
  errorCode = $state<string | null>(null);
  errorService = $state<string | null>(null);
  cut = $state(false);
  draft = $state('');
  sources = $state<SourceRef[]>([]);
  withheld = $state(0);
  unsearched = $state(false);
  citeRefs = $state<Record<number, SourceRef>>({});
  hasAnswered = $state(false);
  fresh = $state(false);
  imagesSent = $state(0);
  said = $state(-1);
  full = $state(false);
  codeLine = $state<number | null>(null);
  followOff = $state(false);
  onCode: (lines: string[]) => void = () => {};
  onSubtitlesBack: (awayMs: number) => void = () => {};

  shots = $state(0);
  thumbs = $state<string[]>([]);
  note = $state<Note | null>(null);

  cells = $derived(this.grid ?? Array.from({ length: GRID_COLS * GRID_ROWS }, () => this.tone));
  template = $derived(this.templates.find((x) => x.id === this.templateId) ?? this.templates[0]);
  recording = $derived(this.phase === 'recording');
  waiting = $derived(this.streaming && !this.fresh);
  #template = $state('');
  coding = $derived(this.streaming && this.#template === LIVE_CODE && !(this.fresh && fences(this.answer.split('\n')).includes('open')));
  short = $derived<'reading' | 'code' | null>(this.full || (this.streaming && this.fresh) ? null : this.codeLine !== null ? (this.codeLine >= 3 ? 'code' : null) : this.said >= 1 ? 'reading' : null);
  showPill = $derived(this.pillWindow ?? (this.visibility === 'pill' && this.phase !== 'recording' && this.phase !== 'paused'));

  #noteTimer: ReturnType<typeof setTimeout> | undefined;
  #next = { sources: [] as SourceRef[], withheld: 0, unsearched: false, images: 0 };
  #sentences: string[] = [];
  #reading: Reading = { said: -1, used: 0 };
  #before = new Map<number, number>();
  #copyTimer: ReturnType<typeof setTimeout> | undefined;
  #req: string | null = null;
  #unanswered = '';
  #refusals = 0;
  #submitting = false;
  #started = new Set<string>();
  #seq = -1;
  #slowTimer: ReturnType<typeof setInterval> | undefined;
  #askStartedAt = 0;
  slowSeconds = $state(0);
  askSeq = $state(0);

  applySttError({ stream, ...failure }: SttFailure & { stream: SubLine['stream'] }): void {
    const before = this.sttErrors[stream];
    if (failure.code === 'stt_cloud_late' && before && sttRefused(before)) return;
    this.sttErrors[stream] = failure;
  }

  applySttRecovered(stream: SubLine['stream']): void {
    if (this.sttErrors[stream]?.recoverable) delete this.sttErrors[stream];
  }

  applyStt(e: SttEvent): void {
    const stream = e.stream;
    const partial = e.kind === 'partial';
    if (this.sttErrors[stream]) delete this.sttErrors[stream];
    let i = -1;
    for (let k = this.lines.length - 1; k >= 0; k--) {
      const l = this.lines[k]!;
      if (l.stream === stream && l.utt === e.utt) {
        i = k;
        break;
      }
    }
    if (!e.text) {
      if (i >= 0) this.lines.splice(i, 1);
      return;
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
    if (stream === 'me') this.#follow();
  }

  #follow(): void {
    if (this.streaming || !this.hasAnswered || this.codeLine !== null || this.followOff || this.scenario === 'listen') return;
    const heard = this.lines.filter((l) => l.stream === 'me').map((l) => l.text.slice(this.#before.get(l.utt) ?? 0)).join(' ');
    this.#reading = readOn(this.#reading, this.#sentences, words(heard));
    this.said = this.#reading.said;
  }

  #show(): void {
    this.fresh = true;
    this.hasAnswered = true;
    this.answer = '';
    this.cancelled = false;
    this.cut = false;
    this.#unanswered = '';
    this.copied = false;
    this.sources = this.#next.sources;
    this.withheld = this.#next.withheld;
    this.unsearched = this.#next.unsearched;
    this.imagesSent = this.#next.images;
    this.said = -1;
    this.full = false;
    this.#dropCode();
    this.askSeq++;
  }

  #finish(): void {
    this.streaming = false;
    clearInterval(this.#slowTimer);
    if (!this.fresh) return;
    this.#sentences = answerBlocks(this.answer, () => true).flatMap((b) => blockSentences(b).map((x) => x.text));
    const code = answerBlocks(this.answer, () => true).flatMap((b) => (b.kind === 'code' ? b.lines.filter((l) => l.n !== undefined).map((l) => l.text) : []));
    if (this.#template === LIVE_CODE && code.length) {
      this.codeLine = 0;
      this.onCode(code);
    }
    this.#reading = { said: -1, used: 0 };
    this.#before = new Map(this.lines.filter((l) => l.stream === 'me').map((l) => [l.utt, l.text.length]));
  }

  applyLlm(e: LlmIn): void {
    if (e.type === 'start') {
      if (this.#req === e.req_id) return;
      this.#req = e.req_id;
      this.#started.add(e.req_id);
      this.#seq = -1;
      if (this.streaming && this.fresh) this.cut = true;
      this.#next = { sources: [], withheld: 0, unsearched: false, images: 0 };
      this.answerError = false;
      this.errorCode = null;
      this.aiIssue = null;
      this.aiService = null;
      this.errorService = null;
      this.fresh = false;
      this.streaming = true;
      this.#template = '';
      this.#askStartedAt = Date.now();
      this.slowSeconds = 0;
      clearInterval(this.#slowTimer);
      this.#slowTimer = setInterval(() => {
        if (this.waiting || this.coding) this.slowSeconds = Math.floor((Date.now() - this.#askStartedAt) / 1000);
      }, 250);
    } else if (e.type === 'meta') {
      if (this.#req !== e.req_id) return;
      this.#template = e.template_id;
      this.#next.images = e.images;
      if (this.fresh) this.imagesSent = e.images;
    } else if (e.type === 'sources') {
      if (this.#req !== e.req_id) return;
      const { sources, withheld, unsearched } = e;
      Object.assign(this.#next, { sources, withheld, unsearched });
      if (this.fresh) Object.assign(this, { sources, withheld, unsearched });
      for (const s of e.sources) if (typeof s.cite === 'number' && !(s.cite in this.citeRefs)) this.citeRefs[s.cite] = s;
    } else if (e.type === 'delta') {
      if (this.#req !== e.req_id || !this.streaming) return;
      if (typeof e.seq === 'number') {
        if (e.seq <= this.#seq) return;
        this.#seq = e.seq;
      }
      if (!this.fresh) this.#show();
      this.answer += e.text;
      if (!this.coding) clearInterval(this.#slowTimer);
    } else if (e.type === 'done') {
      if (!this.streaming || this.#req !== e.req_id) return;
      if (!this.fresh) this.#show();
      this.cut = e.truncated;
      this.#finish();
    } else {
      if (this.#req !== null && this.#req !== e.req_id) {
        if (this.#started.has(e.req_id)) return;
      } else {
        if (this.streaming && this.fresh && e.error.code !== 'llm_cancelled') this.cut = true;
        this.#finish();
        if (e.error.code === 'llm_cancelled') {
          this.cancelled = this.fresh;
          return;
        }
      }
      this.answerError = true;
      this.errorCode = e.error.code;
      this.errorService = e.error.params?.service ?? null;
      if (!this.fresh && this.#unanswered) {
        this.draft ||= this.#unanswered;
        this.#unanswered = '';
        this.#refusals++;
      }
    }
  }

  async submitDraft(send: (text: string) => Promise<boolean>): Promise<void> {
    const text = this.draft;
    if (!text.trim() || this.#submitting) return;
    this.#submitting = true;
    this.#unanswered = text;
    const refusals = this.#refusals;
    const accepted = await send(text).finally(() => (this.#submitting = false));
    if (accepted && refusals === this.#refusals && this.draft === text) this.draft = '';
  }

  setCodeLine(n: number | null): void {
    if (this.codeLine === null) return;
    if (n !== null) this.codeLine = n;
    else {
      this.followOff = true;
      if (this.codeLine === 0) this.codeLine = -1;
    }
  }

  #dropCode(): void {
    if (this.codeLine !== null) this.onCode([]);
    this.codeLine = null;
    this.followOff = false;
  }

  backdateAsk(ms: number): void {
    this.#askStartedAt -= ms;
    this.slowSeconds = Math.floor((Date.now() - this.#askStartedAt) / 1000);
  }

  applyTone(t: ToneEvent): void {
    this.toneKind = t.tone;
    const global = toneToVars(t);
    const grid = parseGrid(t);
    this.grid = grid;
    this.tone = grid ? { ...global, smin: Math.max(global.smin, ...grid.map((c) => c.smin)) } : global;
  }

  micWarning(): void {
    if (this.micIssue) this.say(ot(this.micIssue === 'no_permission' ? 'overlay.mic.denied' : 'overlay.mic.missing', this.lang), true, this.micIssue === 'no_permission' ? 'permissions' : null);
  }

  setMode(m: OverlayMode): void {
    if (m !== this.mode) this.still = m === 'hover';
    this.mode = m;
    if (m !== 'interactive' && m !== 'hover') this.menuOpen = false;
  }

  setQueue(shots: number, thumbs: string[] = []): void {
    this.shots = shots;
    this.thumbs = thumbs.slice(-3);
    if (shots === 0) this.thumbs = [];
  }

  say(text: string, amber = false, action: Note['action'] = null): void {
    this.note = { text, amber, action };
    clearTimeout(this.#noteTimer);
    this.#noteTimer = setTimeout(() => (this.note = null), NOTE_MS);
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
  }

  selectTemplate(id: string): void {
    this.templateId = id;
    this.menuOpen = false;
  }

  reset(): void {
    this.lines = [];
    this.sttErrors = {};
    this.systemIssue = null;
    this.cut = false;
    this.#unanswered = '';
    this.aiIssue = null;
    this.aiService = null;
    this.errorService = null;
    this.answer = '';
    this.streaming = false;
    this.fresh = false;
    clearInterval(this.#slowTimer);
    this.slowSeconds = 0;
    this.answerError = false;
    this.cancelled = false;
    this.copied = false;
    this.errorCode = null;
    this.sources = [];
    this.withheld = 0;
    this.unsearched = false;
    this.citeRefs = {};
    this.imagesSent = 0;
    this.hasAnswered = false;
    this.said = -1;
    this.full = false;
    this.#dropCode();
    this.note = null;
    this.#req = null;
    this.#started.clear();
    this.shots = 0;
    this.thumbs = [];
  }
}

export function formatElapsed(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const p = (n: number) => String(n).padStart(2, '0');
  return `${p(h)}:${p(m)}:${p(s % 60)}`;
}

export { splitBold };
