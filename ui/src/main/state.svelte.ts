import { locale } from '../lib/i18n/locale.svelte';
import type { Key, LangSetting } from '../lib/i18n';
import type { AiIssue, CallMeta, Document, FolderMeta, IndexStatus, MicMode, Settings, SourceInfo, Target, TrashedFolder } from '../lib/ipc';
import { api, CommandError, folderKey, folderRef, hasTauri, SYS_TRASH, SYS_UNSORTED, type EngineNeeded, type FolderKey, type LiveLine } from './api';
import { EVENTS, on } from '../lib/ipc';
import type { SessionState, Scenario } from '../lib/ipc';
import { mergePatch } from './merge';
import { hrefs, router } from './router.svelte';
import { errCode, errText } from './errors';
import { installs } from './installs.svelte';
import { tm } from './i18n';
import { ALL_LANGS, resolve as resolveLangs, supportedBy } from './langs';

export function dedupe(calls: CallMeta[]): CallMeta[] {
  const m = new Map<string, CallMeta>();
  for (const c of calls) {
    const o = m.get(c.id);
    if (!o || (c.deleted && !o.deleted)) m.set(c.id, c);
  }
  return [...m.values()];
}

class Library {
  folders = $state<FolderMeta[]>([]);
  calls = $state<CallMeta[]>([]);
  summarized = $state<string[]>([]);
  trashedFolders = $state<TrashedFolder[]>([]);
  trashedDocs = $state<Document[]>([]);
  loaded = $state(false);

  async reload(): Promise<void> {
    const [s, tf, td] = await Promise.all([
      api.libraryList(),
      api.trashFolders().catch(() => [] as TrashedFolder[]),
      api.docList(SYS_TRASH).catch(() => [] as Document[]),
    ]);
    this.trashedDocs = td;
    this.folders = s.folders;
    this.calls = dedupe(s.calls);
    this.summarized = s.summarized;
    this.trashedFolders = tf;
    this.loaded = true;
  }
  live = $derived(this.calls.find((c) => c.ended === null && !c.deleted) ?? null);
  active = $derived(this.calls.filter((c) => !c.deleted));
  trashed = $derived(this.calls.filter((c) => c.deleted === true));
  recent = $derived([...this.active].sort((a, b) => b.started.localeCompare(a.started)));
  unsorted = $derived(this.active.filter((c) => c.folder.kind === 'unsorted'));
  trashedAlone = $derived.by(() => {
    const inFolders = new Set(this.trashedFolders.flatMap((f) => f.call_ids));
    return this.trashed.filter((c) => !inFolders.has(c.id));
  });
  trashCount = $derived(this.trashedAlone.length + this.trashedDocs.length + this.trashedFolders.length);
  callsIn(key: FolderKey): CallMeta[] {
    if (key === SYS_TRASH) return this.trashedAlone;
    return this.active.filter((c) => folderKey(c.folder) === key).sort((a, b) => b.started.localeCompare(a.started));
  }
  call(id: string): CallMeta | undefined { return this.calls.find((c) => c.id === id); }
  folder(key: FolderKey): FolderMeta | undefined { return this.folders.find((f) => folderKey(f.id) === key); }
  lastActivity(key: FolderKey): string | null { return this.callsIn(key)[0]?.started ?? null; }

  async move(id: string, to: FolderKey): Promise<boolean> {
    const c = this.call(id);
    if (!c || c.deleted || folderKey(c.folder) === to) return false;
    await api.callMove(id, to);
    await this.reload();
    ui.notify(tm('m.movedTo', { folder: to === SYS_UNSORTED ? tm('main.unsorted') : (this.folder(to)?.title ?? '') }));
    return true;
  }

  async trashCall(id: string): Promise<boolean> {
    const c = this.call(id);
    if (!c || c.deleted) return false;
    try {
      await api.callTrash(id);
      await this.reload();
      ui.notify(tm('m.movedToTrash'), { label: tm('m.undo'), run: () => void api.callRestore(id).then(() => this.reload()).catch((e) => ui.notify(errText(e))) });
      return true;
    } catch (e) { ui.notify(errText(e)); return false; }
  }

  recordingIn(key: FolderKey): boolean {
    return this.calls.some((c) => !c.deleted && c.ended === null && folderKey(c.folder) === key);
  }

  async deleteFolder(key: FolderKey): Promise<boolean> {
    const f = this.folder(key);
    if (!f) return false;
    if (this.recordingIn(key)) { ui.notify(tm(session.stuck ? 'm.stuckLine' : 'm.folderDelete.recording')); return false; }
    try {
      await api.folderDelete(key);
      await this.reload();
      ui.notify(tm('m.folderDeleted', { title: f.title }), { label: tm('m.undo'), run: () => void this.restoreFolder(key, false) });
      return true;
    } catch (e) {
      ui.notify(e instanceof CommandError && e.app.code === 'session_busy' ? tm(session.stuck ? 'm.stuckLine' : 'm.folderDelete.recording') : errText(e));
      return false;
    }
  }

  async rename(kind: 'call' | 'folder', key: string, title: string): Promise<boolean> {
    const t = title.trim();
    if (!t) { ui.notify(tm('m.rename.empty')); return false; }
    try {
      if (kind === 'call') await api.callRename(key, t);
      else await api.folderUpdate(key, { title: t });
      await this.reload();
      return true;
    } catch (e) {
      ui.notify(e instanceof CommandError && e.app.code === 'session_busy' ? tm(session.stuck ? 'm.stuckLine' : 'm.rename.folderRecording') : errText(e));
      return false;
    }
  }

  async emptyTrash(): Promise<void> {
    try { await api.trashEmpty(); } catch (e) { ui.notify(errText(e)); }
    await this.reload();
  }

  async restoreDoc(id: string): Promise<void> {
    try {
      await api.docRestore(id);
      await this.reload();
      ui.docsRev++;
      ui.notify(tm('m.restored'));
    } catch (e) { ui.notify(errText(e)); }
  }

  async restoreFolder(key: FolderKey, announce = true): Promise<void> {
    const t = this.trashedFolders.find((x) => x.id === key);
    try {
      await api.folderRestore(key);
      await this.reload();
      if (announce) ui.notify(tm('m.folderRestored', { title: t?.title ?? '' }));
    } catch (e) { ui.notify(errText(e)); }
  }
}
export const library = new Library();

class Prefs {
  value = $state<Settings>({});
  loaded = $state(false);
  unsaved = $state(false);
  reset = $state(false);

  dismissReset(): void {
    this.reset = false;
    void api.settingsWarningDismiss().catch(() => undefined);
  }
  async load(): Promise<void> {
    this.reset = await api.settingsWarning().catch(() => false);
    this.value = await api.settingsGet();
    this.loaded = true;
    locale.setSetting((this.value.ui?.language ?? 'auto') as LangSetting);
  }
  async patch(patch: unknown): Promise<boolean> {
    const before = this.value;
    this.value = mergePatch(this.value, patch);
    if ((patch as Settings).ui?.language) locale.setSetting((patch as Settings).ui!.language as LangSetting);
    try {
      this.value = await api.settingsPatch(patch);
      if (JSON.stringify(this.value) !== JSON.stringify(before)) this.unsaved = false;
      return true;
    } catch (e) {
      this.value = await api.settingsGet().catch(() => before);
      locale.setSetting((this.value.ui?.language ?? 'auto') as LangSetting);
      const code = errCode(e);
      const lost = code === 'io' || code === 'settings_invalid' || code === 'permission_denied';
      if (lost) this.unsaved = true;
      if (!lost || router.route.name === 'onboarding') ui.notify(errText(e));
      return false;
    }
  }
}
export const prefs = new Prefs();

class CallLangs {
  supported = $state<string[]>([...ALL_LANGS]);
  default = $derived(resolveLangs(prefs.value.stt?.languages, ['ru', 'en'], this.supported));
  initial = $derived(resolveLangs(prefs.value.stt?.last_languages?.length ? prefs.value.stt.last_languages : prefs.value.stt?.languages, ['ru', 'en'], this.supported));

  async load(): Promise<void> {
    try { this.supported = supportedBy(await api.engineStatus(), prefs.value.stt?.engine); } catch { }
  }
}
export const callLangs = new CallLangs();

class Sources {
  running = $state<SourceInfo[]>([]);
  installed = $state<SourceInfo[] | null>(null);
  loaded = $state(false);
  picked = $state<Record<string, SourceInfo>>({});

  async refresh(): Promise<void> {
    try { this.running = await api.sourceList(); } catch { }
    this.loaded = true;
  }
  async loadInstalled(): Promise<void> {
    if (this.installed) return;
    try { this.installed = await api.sourceListInstalled(); } catch { this.installed = []; }
  }
  remember(s: SourceInfo): void { this.picked = { ...this.picked, [s.id]: s }; }
  pool = $derived([...this.running, ...Object.values(this.picked), ...(this.installed ?? [])]);
  find(id: string): SourceInfo | undefined { return this.pool.find((s) => s.id === id); }
}
export const sources = new Sources();

const sourceAction = (code: string | null) => (code === 'no_audio_source' ? { label: tm('m.chooseSource'), run: () => { ui.newCallOpen = true; } } : null);
export const showNotice = (code: string) => ui.notify(tm(`error.${code}` as Key), sourceAction(code));

class Session {
  phase = $state<'idle' | 'recording' | 'stopping'>('idle');
  startedAt = $state(0);
  now = $state(Date.now());
  folder = $state<FolderKey | null>(null);
  sourceLabel = $state('');
  callId = $state<string | null>(null);
  lines = $state<(LiveLine & { at_s: number })[]>([]);
  sttLoading = $state(false);
  audioLost = $state(false);
  systemIssue = $state<SessionState['system_issue']>(null);
  cloudCut = $state(false);
  autoStop = $state<SessionState['auto_stop']>(null);
  aiIssue = $state<AiIssue | null>(null);
  micOn = $state(true);
  micMode = $state<MicMode>('on');
  micAutoUnsupported = $state(false);
  stuck = $state(false);
  elapsed = $derived(this.phase !== 'idle' ? Math.max(0, Math.floor((this.now - this.startedAt) / 1000)) : 0);
  #tick: ReturnType<typeof setInterval> | null = null;
  #off: (() => void) | null = null;
  #pendingStart: { folder: FolderKey | null; target: Target | null; sourceLabel: string; languages: string[] | null; scenario: Scenario | null } | null = null;

  #retry: { label: string; run: () => void } | null = null;

  async start(folder: FolderKey | null, target: Target | null, sourceLabel: string, languages: string[] | null = null, scenario: Scenario | null = null): Promise<void> {
    if (this.phase === 'recording') return;
    languages = languages ? [...languages] : null;
    let st: SessionState;
    try {
      st = await api.sessionStart({ title: null, folder: folder && folder !== SYS_UNSORTED ? folderRef(folder) : null, system: target, mic: null, demo: false, languages, scenario });
    } catch (e) {
      if (e instanceof CommandError && e.app.code === 'engine_not_ready') {
        this.#pendingStart = { folder, target, sourceLabel, languages, scenario };
        return;
      }
      this.#retry = sourceAction(errCode(e)) ?? { label: tm('common.retry'), run: () => void this.start(folder, target, sourceLabel, languages, scenario) };
      ui.notify(errText(e), this.#retry, 12000);
      return;
    }
    this.#pendingStart = null;
    if (languages?.length) prefs.value = mergePatch(prefs.value, { stt: { last_languages: languages } });
    this.#mirrorMic(st);
    this.#mirrorAudio(st);
    this.#begin(st.call, folder ?? SYS_UNSORTED, sourceLabel);
    await library.reload();
  }
  async retryAfterEngineReady(): Promise<void> {
    const pending = this.#pendingStart ?? { folder: null, target: { kind: 'whole_system' as const }, sourceLabel: tm('m.sourceSystemShort'), languages: null, scenario: null };
    this.#pendingStart = null;
    await this.start(pending.folder, pending.target, pending.sourceLabel, pending.languages, pending.scenario);
  }
  discardPendingStart(): void { this.#pendingStart = null; }
  #begin(call: string | null, folder: FolderKey, sourceLabel: string): void {
    const same = this.phase !== 'idle' && this.callId === call;
    this.folder = folder;
    this.sourceLabel = sourceLabel;
    if (same) return;
    if (this.#retry) ui.withdraw(this.#retry);
    this.#retry = null;
    this.#end();
    this.callId = call;
    this.phase = 'recording';
    this.startedAt = Date.now();
    this.now = this.startedAt;
    this.aiIssue = null;
    this.lines = [];
    this.#tick = setInterval(() => (this.now = Date.now()), 1000);
    void this.#checkBackend();
    this.#off = api.onLiveLine((l) => {
      const i = l.utt === undefined ? -1 : this.lines.findIndex((x) => x.utt === l.utt && x.speaker === l.speaker);
      if (i >= 0) this.lines[i] = { ...this.lines[i]!, text: l.text };
      else this.lines.push({ ...l, at_s: this.elapsed });
    });
  }
  async #checkBackend(): Promise<void> {
    for (const wait of [2500, 4000, 8000, 15000]) {
      await new Promise((r) => setTimeout(r, wait));
      if (this.phase !== 'recording') return;
      const d = await api.sttDiagnostics().catch(() => null);
      if (!d?.backend) continue;
      if (d.cpu_fallback && !cpuToastShown) { cpuToastShown = true; ui.notify(tm('m.engine.cpuToast'), null, 9000); }
      return;
    }
  }
  sync(s: SessionState): void {
    this.#mirrorMic(s);
    this.#mirrorAudio(s);
    this.stuck = !!s.stuck;
    if (s.phase === 'starting') return;
    if (s.phase !== 'idle') {
      if (this.phase === 'idle' || (s.call && s.call !== this.callId)) this.#begin(s.call, SYS_UNSORTED, '');
      this.phase = s.phase === 'stopping' ? 'stopping' : 'recording';
    } else void this.#close();
  }
  async #close(): Promise<void> {
    if (this.phase === 'idle') return;
    const done = this.callId;
    this.#end();
    await this.#finished(done);
  }
  #end(): void {
    this.#off?.();
    if (this.#tick) clearInterval(this.#tick);
    this.phase = 'idle';
  }
  async hydrate(): Promise<void> {
    if (this.phase !== 'idle') return;
    const s = await api.sessionState().catch(() => null);
    if (s) this.#mirrorAudio(s);
    if (!s || s.phase === 'idle' || s.phase === 'starting' || this.phase !== 'idle') return;
    this.sync(s);
    const c = s.call ? library.call(s.call) : undefined;
    if (!c) return;
    this.folder = folderKey(c.folder);
    const t = Date.parse(c.started);
    if (Number.isFinite(t)) { this.startedAt = t; this.now = Date.now(); }
  }
  async #finished(call: string | null): Promise<void> {
    await library.reload().catch(() => undefined);
    ui.justFinished = call;
    router.go(hrefs.home);
    if (!this.autoStop) void focusMainWindow();
    setTimeout(() => { if (ui.justFinished === call) ui.justFinished = null; }, 6000);
  }
  #mirrorAudio(s: SessionState): void {
    this.audioLost = s.audio_lost ?? false;
    this.systemIssue = s.system_issue ?? null;
    this.cloudCut = s.cloud_cut ?? false;
    this.autoStop = s.auto_stop ?? null;
  }
  #mirrorMic(s: SessionState): void {
    this.micOn = s.mic_on ?? true;
    this.micMode = s.mic_mode ?? 'on';
    this.micAutoUnsupported = s.mic_auto_unsupported ?? false;
  }
  async setMicMode(mode: MicMode): Promise<void> {
    if (this.phase !== 'recording') return;
    this.#mirrorMic(await api.sessionSetMicMode(mode));
  }
  async setMic(on: boolean): Promise<void> {
    if (this.phase !== 'recording') return;
    const prev = this.micOn;
    this.micOn = on;
    try { this.#mirrorMic(await api.sessionSetMic(on)); } catch (e) { this.micOn = prev; throw e; }
  }
  async stop(): Promise<void> {
    if (this.phase !== 'recording') return;
    const done = this.callId;
    this.phase = 'stopping';
    try {
      await api.sessionStop();
    } catch (e) {
      const code = errCode(e);
      if (code !== 'session_busy' && code !== 'session_idle') ui.notify(errText(e));
      const s = await api.sessionState().catch(() => null);
      if (this.callId !== done) return;
      if (s) this.sync(s);
      else if (this.phase === 'stopping') this.phase = 'recording';
      return;
    }
    if (this.callId !== done) return;
    this.audioLost = false;
    this.systemIssue = null;
    this.cloudCut = false;
    await this.#close();
  }
}
export const session = new Session();

class Ui {
  paletteOpen = $state(false);
  flashNew = $state(false);
  justFinished = $state<string | null>(null);
  moveMenu = $state<{ id: string; x: number; y: number; doc?: { folder: string } } | null>(null);
  openMove(id: string, x: number, y: number): void { this.moveMenu = { id, x, y }; }
  openMoveDoc(id: string, folder: string, x: number, y: number): void { this.moveMenu = { id, x, y, doc: { folder } }; }
  renameTarget = $state<{ kind: 'call' | 'folder' | 'doc'; id: string; title: string } | null>(null);
  docsRev = $state(0);

  callTab = $state<'transcript' | 'readable' | 'summary' | 'qa' | 'shots' | 'sources' | 'md'>('transcript');
  newCallOpen = $state(false);
  newCallFolder = $state<string | null>(null);
  newFolderOpen = $state(false);
  deleteFolderKey = $state<string | null>(null);
  engineNeeded = $state<EngineNeeded | null>(null);
  localOnlyAsk = $state<string | null>(null);
  toast = $state<string | null>(null);
  toastAction = $state<{ label: string; run: () => void; dismissLabel?: string } | null>(null);
  #timer: ReturnType<typeof setTimeout> | null = null;
  #held: { msg: string; action: { label: string; run: () => void; dismissLabel?: string } | null } | null = null;
  closeToast(): void {
    if (this.#timer) clearTimeout(this.#timer);
    if (this.#held?.msg === this.toast) this.#held = null;
    this.toast = this.#held?.msg ?? null;
    this.toastAction = this.#held?.action ?? null;
  }
  withdraw(action: { label: string; run: () => void }): void {
    if (this.toastAction?.run !== action.run) return;
    this.toast = null;
    this.toastAction = null;
  }
  notify(msg: string, action: { label: string; run: () => void; dismissLabel?: string } | null = null, ms?: number): void {
    this.toast = msg;
    this.toastAction = action;
    if (this.#timer) clearTimeout(this.#timer);
    if (ms === 0) this.#held = { msg, action };
    else this.#timer = setTimeout(() => this.closeToast(), ms ?? (action ? 6000 : 3200));
  }
}
export const ui = new Ui();
let cpuToastShown = false;

class Index {
  status = $state<IndexStatus | null>(null);
  async refresh(): Promise<void> {
    try { this.status = await api.indexStatus(); } catch { this.status = null; }
  }
  keywordOnly = $derived(this.status !== null && this.status.semantic.state !== 'ready');
}
export const index = new Index();

export async function focusMainWindow(): Promise<void> {
  if (!hasTauri) return;
  try {
    const { getCurrentWindow } = await import('@tauri-apps/api/window');
    const w = getCurrentWindow();
    await w.show();
    await w.unminimize();
    await w.setFocus();
  } catch { }
}

export function attachEvents(): void {
  installs.ensure();
  api.onEngineNeeded((e) => { ui.engineNeeded = e; });
  api.onAiHealth((issue) => { session.aiIssue = issue; });
  if (!hasTauri) return;
  let t: ReturnType<typeof setTimeout> | undefined;
  void on(EVENTS.storeChanged, () => { clearTimeout(t); t = setTimeout(() => void library.reload(), 300); });
  void on<Settings>(EVENTS.settingsChanged, (s) => { prefs.value = s; locale.setSetting((s.ui?.language ?? 'auto') as LangSetting); });
  void on<SessionState>(EVENTS.sessionState, (s) => { if (s.phase === 'idle') session.sttLoading = false; session.sync(s); });
  void on<{ action: string; shots?: number }>('binds://fired', (e) => ui.notify(tm('m.bindShot', { n: e.shots ?? 1 })));
  void on<{ perm: string }>('binds://failed', (e) => ui.notify(tm('m.bindFailedPerm', { perm: tm(`m.perm.${e.perm}` as Key) })));
  void on<{ recoverable: boolean; code?: string | null }>(EVENTS.sttError, (e) => {
    if (e.recoverable) return;
    session.sttLoading = false;
    const code = e.code ?? 'stt_engine';
    ui.notify(tm(`error.${code}` as Key));
  });
  void api.dataDirInfo().then((d) => { if (d.missing) ui.notify(tm('m.dataDirMissing', { path: d.missing })); }).catch(() => undefined);
  void on<{ code: string }>(EVENTS.appNotice, (e) => showNotice(e.code));
  void on<{ loading: boolean }>(EVENTS.sttLoading, (e) => (session.sttLoading = e.loading));
  void on<{ route?: string }>(EVENTS.sessionEnded, () => { void library.reload().catch(() => undefined).then(() => { router.go(hrefs.home); }); });
}
