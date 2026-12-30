import type { UnlistenFn } from '@tauri-apps/api/event';
import { EVENTS, on, commands } from '../lib/ipc';
import type { AiIssue, SourceRef, BindReport, ActionId, LlmEvent, OverlayLayout, OverlayMode, QueueState, SessionState, Settings, SttError, SttEvent } from '../lib/ipc/bindings';
import { bindFor, triggerText } from '../main/binds';
import { et, ot, resolveOverlayLang } from './i18n';
import type { AppError } from '../lib/ipc/bindings';
import { formatElapsed, type OverlayStore } from './store.svelte';
import type { OverlaySource } from './source';
import type { SettingsPage } from './problem';
import type { ToneEvent } from './tone';
import { copyPlainAnswer } from './clipboard';


export class TauriSource implements OverlaySource {
  #un: UnlistenFn[] = [];
  #tick: ReturnType<typeof setInterval> | undefined;
  #t0 = 0;
  #store: OverlayStore | undefined;
  #locale = 'en';
  #gen = 0;

  #failure(error: unknown): void {
    const store = this.#store;
    if (!store) return;
    const app = error as Partial<AppError> | null;
    const key = `error.${app?.code ?? 'unknown'}` as Parameters<typeof et>[0];
    const message = et(key, store.lang);
    const fallback = et('error.unknown', store.lang);
    store.say((message === key ? fallback : message).replace(/\{(\w+)\}/g, (match, name: string) => app?.params?.[name] ?? match), true);
  }

  #action(p: Promise<unknown>): void {
    void p.then((result) => {
      if (result && typeof result === 'object' && 'status' in result && result.status === 'error' && 'error' in result) this.#failure(result.error);
    }).catch((error) => this.#failure(error));
  }

  start(store: OverlayStore): void {
    this.stop();
    const gen = ++this.#gen;
    this.#store = store;
    store.pillWindow = location.hash === '#pill';
    if (!store.pillWindow) {
      store.onCode = (lines) => this.#action(commands.overlayCodeFollow(lines));
      store.onSubtitlesBack = (ms) => void commands.overlaySubtitlesHidden(ms).catch(() => {});
    }
    const add = (p: Promise<UnlistenFn>) =>
      void p.then((u) => {
        if (gen === this.#gen) this.#un.push(u);
        else u();
      });
    add(on<SttEvent>(EVENTS.sttSegment, (e) => store.applyStt(e)));
    add(on<{ loading: boolean }>(EVENTS.sttLoading, (e) => (store.sttLoading = e.loading)));
    add(on<{ seconds: number; dropped: boolean }>(EVENTS.sttBehind, (e) => { store.sttBehind = e.seconds; store.sttDropped = e.dropped; }));
    add(on<{ code: string }>(EVENTS.appNotice, (e) => (store.notice = e.code)));
    add(on<{ issue: AiIssue | null; service: string | null }>(EVENTS.aiHealth, (e) => { store.aiIssue = e.issue; store.aiService = e.service; }));
    add(on<SttError>(EVENTS.sttError, (e) => store.applySttError(e)));
    add(on<{ stream: SttError['stream'] }>(EVENTS.sttRecovered, (e) => store.applySttRecovered(e.stream)));
    for (const n of ['start', 'sources', 'meta', 'delta', 'done', 'error'] as const) {
      add(on<Omit<LlmEvent, 'type'>>(`llm://${n}`, (e) => store.applyLlm({ ...e, type: n } as LlmEvent)));
    }
    add(on<{ mode: OverlayMode } | OverlayMode>(EVENTS.overlayMode, (e) => store.setMode(typeof e === 'string' ? e : e.mode)));
    add(on<ToneEvent>(EVENTS.overlayTone, (e) => store.applyTone(e)));
    add(on<boolean>(EVENTS.stealthCapture, (v) => this.#captureVisible(v === true)));
    add(on<OverlayLayout>(EVENTS.overlayLayout, (e) => (store.layout = e)));
    add(on<number | null>(EVENTS.codeLine, (n) => store.setCodeLine(n)));
    add(on<QueueState>(EVENTS.queueChanged, (e) => store.setQueue(e.shots, e.thumbs)));
    const holdOff = (r: BindReport) => (store.holdDegraded = r.entries.some((e) => (e.action === 'move_hold' || e.action === 'click_hold') && e.status.state !== 'active'));
    add(on<BindReport>('binds://report', holdOff));
    add(on<{ id: string }>('overlay://template', (e) => store.selectTemplate(e.id)));
    add(on('session://moment-marked', () => store.say(ot('overlay.moment', store.lang, { time: formatElapsed(store.elapsedMs) }))));
    add(on('session://moment-pinned', () => store.say(ot('overlay.pinned', store.lang))));
    add(on('binds://copy-answer', () => this.copyAnswer()));
    void commands.bindsGet().then((b) => holdOff(b.report)).catch(() => {});
    add(on<{ perm: string }>('binds://failed', (e) => {
      const ru = store.lang === 'ru';
      const names: Record<string, [string, string]> = { screen_recording: ['Запись экрана', 'Screen Recording'], input_monitoring: ['Мониторинг ввода', 'Input Monitoring'], accessibility: ['Универсальный доступ', 'Accessibility'], microphone: ['Микрофон', 'Microphone'], system_audio: ['Системный звук', 'System Audio'] };
      const n = names[e.perm]?.[ru ? 0 : 1] ?? e.perm;
      store.say(ot('overlay.needsPerm', store.lang, { name: n }), true, 'permissions');
    }));
    add(on<boolean>('overlay://sentinel', (on_) => (store.sentinel = on_)));
    add(on<Settings>(EVENTS.settingsChanged, (s) => this.#applySettings(s)));
    add(on<SessionState>(EVENTS.sessionState, (e) => this.#session(e)));
    this.#tick = setInterval(() => {
      if (store.phase === 'recording') store.elapsedMs = Date.now() - this.#t0;
    }, 1000);
    void commands.localeGet().then((l) => (this.#locale = l)).catch(() => {});
    void commands.settingsGet().then((s) => this.#applySettings(s)).catch(() => {});
    void commands.stealthCaptureApplied().then((v) => (store.captureVisible = v)).catch(() => {});
    void commands.overlayTone().then((r) => r.status === 'ok' && store.applyTone(r.data)).catch(() => {});
    void this.#layout(commands.overlayLayout());
    void commands.sessionState().then((s) => this.#session(s)).catch(() => {});
  }

  #captureVisible(v: boolean): void {
    const store = this.#store!;
    const was = store.captureVisible;
    store.captureVisible = v;
    if (was !== v && store.phase !== 'idle') store.say(ot(v ? 'overlay.captureVisible.on' : 'overlay.captureVisible.off', store.lang), v, v ? null : 'show');
  }

  async #layout(p: ReturnType<typeof commands.overlayLayout>): Promise<void> {
    try {
      const r = await p;
      if (r.status === 'ok' && this.#store) this.#store.layout = r.data;
    } catch {
    }
  }

  #session(e: SessionState): void {
    const store = this.#store!;
    const newCall = store.phase === 'idle' && e.phase !== 'idle';
    if (newCall || (store.phase === 'starting' && e.phase === 'recording')) {
      this.#t0 = Date.now();
      store.elapsedMs = 0;
    }
    if (e.phase === 'idle') { store.sttLoading = false; store.sttBehind = 0; store.sttDropped = false; store.notice = null; store.aiIssue = null; }
    if (newCall) {
      store.scenario = null;
      store.reset();
      this.#action(commands.queueClear());
      store.micIssue = null;
      store.notice = null;
      store.draft = '';
      if (store.captureVisible) store.say(ot('overlay.captureVisible.on', store.lang), true);
    }
    store.setScenario(e.scenario ?? null);
    store.phase = e.phase;
    store.audioLost = e.audio_lost ?? false;
    store.cloudCut = e.cloud_cut ?? false;
    store.systemIssue = e.system_issue ?? null;
    store.micOn = e.mic_on ?? true;
    const issue = store.micOn ? (e.mic_issue ?? null) : null;
    if (issue !== store.micIssue) {
      store.micIssue = issue;
      if (store.phase !== 'idle') store.micWarning();
    }
    store.micAuto = e.mic_mode === 'auto' && !e.mic_auto_unsupported;
  }

  #applySettings(s: Settings): void {
    const store = this.#store!;
    store.stopAfterLostMin = s.audio?.stop_after_lost_min ?? store.stopAfterLostMin;
    store.transparency = s.overlay?.opacity ?? store.transparency;
    store.fontPx = s.overlay?.font_px ?? store.fontPx;
    store.visibility = s.overlay?.visibility ?? store.visibility;
    store.pillEdge = s.overlay?.pill_edge ?? store.pillEdge;
    if (s.binds) {
      const os = store.isMac ? 'macos' : 'windows';
      const names = { middle: 'M3', back: 'Back', forward: 'Fwd', other: (n: number) => `M${n}` };
      const lab = (a: ActionId) => {
        const b = bindFor(s.binds, a);
        return b ? triggerText(b.trigger, os, names) : '';
      };
      store.keysOverride = { ask: lab('ask_brief') || lab('ask'), complement: lab('ask_complement'), shot: lab('screenshot'), move: lab('move_hold'), click: lab('click_hold'), interactive: lab('toggle_interactive'), record: lab('toggle_record'), mark: lab('mark_moment'), pin: lab('pin_moment'), recap: lab('ask_recap') };
    }
    if (s.templates?.length) {
      store.templates = s.templates.filter((t) => t.id !== 'summary');
      if (!store.templates.some((t) => t.id === store.templateId)) {
        const want = s.llm?.default_template;
        const id = (store.templates.find((t) => t.id === want) ?? store.templates.find((t) => t.id === 'brief') ?? store.templates[0]!).id;
        store.templateId = id;
      }
    }
    store.lang = resolveOverlayLang(s.ui?.language ?? 'auto', this.#locale);
  }

  stop(): void {
    this.#gen++;
    this.#un.forEach((u) => u());
    this.#un = [];
    clearInterval(this.#tick);
  }

  ask = () => this.#action(commands.llmAsk(null));
  copyAnswer = () => {
    const store = this.#store;
    if (!store?.hasAnswered || !store.answer) return;
    void copyPlainAnswer(store.answer).then(() => store.markCopied()).catch(() => store.say(ot('overlay.answer.copyFailed', store.lang), true));
  };
  cancelAnswer = () => this.#action(commands.llmCancel());
  screenshot = () => {
    void commands.captureScreenshot().then((r) => {
      if (r.status === 'error') this.#store?.say(ot('overlay.shotFailed', this.#store.lang), true, 'permissions');
    }).catch((error) => this.#failure(error));
  };
  openSource = (s: SourceRef) => this.#action(commands.sourceOpen(s));
  openSettings = (page: SettingsPage = 'providers') => this.#action(commands.settingsOpen(page));
  showToOthers = (on: boolean) => this.#action(commands.overlayCaptureVisible(on));
  fit = (height: number, above: number) => this.#layout(commands.overlayFit(height, above));
  resizeReset = () => this.#action(commands.overlayResizeReset());
  codeAt = (line: number) => this.#action(commands.overlayCodeAt(line));
  clearQueue = () => this.#action(commands.queueClear());
  submitText = (text: string) =>
    commands.overlayInputSubmit(text).then(
      (r) => r.status === 'ok' || (this.#failure(r.error), false),
      (error) => (this.#failure(error), false),
    );
  setTemplate = (id: string) => this.#action(commands.llmSetTemplate(id));
  toggleRecord = () => {
    const recording = this.#store?.phase === 'recording' || this.#store?.phase === 'paused';
    this.#action(recording ? commands.sessionStop() : commands.sessionStart({ title: null, folder: null, system: null, mic: null, demo: false }));
  };
  stopRecording = () => this.#action(commands.sessionStop());
  setMic = (on: boolean) => {
    const previous = this.#store?.micOn;
    if (this.#store) this.#store.micOn = on;
    const failed = (error: unknown) => { if (this.#store && previous !== undefined) this.#store.micOn = previous; this.#failure(error); };
    void commands.sessionSetMic(on).then((r) => { if (r.status === 'ok' && this.#store) this.#store.micOn = r.data.mic_on ?? true; else if (r.status === 'error') failed(r.error); }).catch(failed);
  };
  escape = () => this.#action(commands.overlayEscape());
  dragStart = () => this.#action(commands.overlayDragStart());
  dragTo = () => this.#action(commands.overlayDragTo());
  dragEnd = () => this.#action(commands.overlayDragEnd());
  resizeStart = (height: number) => this.#layout(commands.overlayResizeStart(height));
  resizeTo = (dw: number, dh: number) => this.#layout(commands.overlayResizeTo(dw, dh));
  resizeEnd = () => this.#action(commands.overlayResizeEnd());
  pillDragStart = () => this.#action(commands.pillDragStart());
  pillDragTo = () => this.#action(commands.pillDragTo());
  pillDragEnd = () => this.#action(commands.pillDragEnd());
}
