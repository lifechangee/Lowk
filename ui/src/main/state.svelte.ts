// View state for the main window. No business logic: everything goes through `api`.
import { locale } from '../lib/i18n/locale.svelte';
import type { Key, LangSetting } from '../lib/i18n';
import type { CallMeta, Document, FolderMeta, IndexStatus, MicMode, Settings, SourceInfo, Target, TrashedFolder } from '../lib/ipc';
import { api, CommandError, folderKey, folderRef, hasTauri, SYS_TRASH, SYS_UNSORTED, type EngineNeeded, type FolderKey, type LiveLine } from './api';
import { EVENTS, on } from '../lib/ipc';
import type { SessionState, Scenario } from '../lib/ipc';
import { mergePatch } from './api/mock';
import { hrefs, router } from './router.svelte';
import { errText } from './errors';
import { installs } from './installs.svelte';
import { tm } from './i18n';
import { ALL_LANGS, resolve as resolveLangs, supportedBy } from './langs';

/** One entry per call id (a list assembled from two scans could carry a call twice); the trashed copy wins. */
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
  /** Folders sitting in the Trash (restorable together with their calls and documents). */
  trashedFolders = $state<TrashedFolder[]>([]);
  /** Documents sitting in the Trash on their own (those of a trashed folder come back with it). */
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
  /** Calls in the Trash that are listed on their own (those inside a trashed folder show under it). */
  trashedAlone = $derived.by(() => {
    const inFolders = new Set(this.trashedFolders.flatMap((f) => f.call_ids));
    return this.trashed.filter((c) => !inFolders.has(c.id));
  });
  /** Trash badge: lone calls, lone documents and trashed folders. */
  trashCount = $derived(this.trashedAlone.length + this.trashedDocs.length + this.trashedFolders.length);
  callsIn(key: FolderKey): CallMeta[] {
    if (key === SYS_TRASH) return this.trashedAlone;
    return this.active.filter((c) => folderKey(c.folder) === key).sort((a, b) => b.started.localeCompare(a.started));
  }
  call(id: string): CallMeta | undefined { return this.calls.find((c) => c.id === id); }
  folder(key: FolderKey): FolderMeta | undefined { return this.folders.find((f) => folderKey(f.id) === key); }
  lastActivity(key: FolderKey): string | null { return this.callsIn(key)[0]?.started ?? null; }

  /** F9: move a call into a folder (drag & drop and the «Переместить в…» menu both end here). */
  async move(id: string, to: FolderKey): Promise<boolean> {
    const c = this.call(id);
    if (!c || c.deleted || folderKey(c.folder) === to) return false;
    await api.callMove(id, to);
    await this.reload();
    ui.notify(tm('m.movedTo', { folder: to === SYS_UNSORTED ? tm('main.unsorted') : (this.folder(to)?.title ?? '') }));
    return true;
  }

  /** «В корзину» from a list: moves the call to the Trash and offers «Отменить». */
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

  /** A recording is running in this folder (the backend refuses the delete as well). */
  recordingIn(key: FolderKey): boolean {
    return this.calls.some((c) => !c.deleted && c.ended === null && folderKey(c.folder) === key);
  }

  /** Moves the folder with all its calls and documents to the Trash; «Отменить» restores it. */
  async deleteFolder(key: FolderKey): Promise<boolean> {
    const f = this.folder(key);
    if (!f) return false;
    if (this.recordingIn(key)) { ui.notify(tm('m.folderDelete.recording')); return false; }
    try {
      await api.folderDelete(key);
      await this.reload();
      ui.notify(tm('m.folderDeleted', { title: f.title }), { label: tm('m.undo'), run: () => void this.restoreFolder(key, false) });
      return true;
    } catch (e) {
      ui.notify(e instanceof CommandError && e.app.code === 'session_busy' ? tm('m.folderDelete.recording') : errText(e));
      return false;
    }
  }

  /** «Переименовать» a call or a folder: trimmed, never empty; the lists and open pages follow at once. */
  async rename(kind: 'call' | 'folder', key: string, title: string): Promise<boolean> {
    const t = title.trim();
    if (!t) { ui.notify(tm('m.rename.empty')); return false; }
    try {
      if (kind === 'call') await api.callRename(key, t);
      else await api.folderUpdate(key, { title: t });
      await this.reload();
      return true;
    } catch (e) {
      ui.notify(e instanceof CommandError && e.app.code === 'session_busy' ? tm('m.rename.folderRecording') : errText(e));
      return false;
    }
  }

  /** Brings a document back from the Trash. */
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

  async load(): Promise<void> {
    this.value = await api.settingsGet();
    this.loaded = true;
    locale.setSetting((this.value.ui?.language ?? 'auto') as LangSetting);
  }
  /** Optimistic JSON-merge-patch update. */
  async patch(patch: unknown): Promise<void> {
    this.value = mergePatch(this.value, patch);
    if ((patch as Settings).ui?.language) locale.setSetting((patch as Settings).ui!.language as LangSetting);
    try { this.value = await api.settingsPatch(patch); } catch { /* keep optimistic value; backend reports via toast */ }
  }
}
export const prefs = new Prefs();

/** Call languages: what the engine supports, the default set and the last pick (per-call selector). */
class CallLangs {
  supported = $state<string[]>([...ALL_LANGS]);
  /** Settings «Языки созвона». */
  default = $derived(resolveLangs(prefs.value.stt?.languages, ['ru', 'en'], this.supported));
  /** What the per-call selector starts with: the last pick, else the default. */
  initial = $derived(resolveLangs(prefs.value.stt?.last_languages?.length ? prefs.value.stt.last_languages : prefs.value.stt?.languages, ['ru', 'en'], this.supported));

  async load(): Promise<void> {
    try { this.supported = supportedBy(await api.engineStatus(), prefs.value.stt?.engine); } catch { /* keep the full list */ }
  }
}
export const callLangs = new CallLangs();

/** G3: running apps that produce audio + (lazily) the installed apps behind «Другое…». */
class Sources {
  running = $state<SourceInfo[]>([]);
  installed = $state<SourceInfo[] | null>(null);
  loaded = $state(false);
  /** Apps picked from the installed list, so their name/icon survive when they are not running. */
  picked = $state<Record<string, SourceInfo>>({});

  async refresh(): Promise<void> {
    try { this.running = await api.sourceList(); } catch { /* keep the previous list */ }
    this.loaded = true;
  }
  async loadInstalled(): Promise<void> {
    if (this.installed) return;
    try { this.installed = await api.sourceListInstalled(); } catch { this.installed = []; }
  }
  remember(s: SourceInfo): void { this.picked = { ...this.picked, [s.id]: s }; }
  /** Everything we can resolve an id against (running first: it has the live pid/icon). */
  pool = $derived([...this.running, ...Object.values(this.picked), ...(this.installed ?? [])]);
  find(id: string): SourceInfo | undefined { return this.pool.find((s) => s.id === id); }
}
export const sources = new Sources();

class Session {
  phase = $state<'idle' | 'recording'>('idle');
  startedAt = $state(0);
  now = $state(Date.now());
  folder = $state<FolderKey | null>(null);
  sourceLabel = $state('');
  callId = $state<string | null>(null);
  lines = $state<(LiveLine & { at_s: number })[]>([]);
  /** The local speech model is still loading (`stt://loading`). */
  sttLoading = $state(false);
  /** The microphone is recorded (false = muted for this call; the system audio keeps recording). */
  micOn = $state(true);
  /** What was chosen for this call (`SessionState.mic_mode`): on, off or auto (only while the call app holds the microphone). */
  micMode = $state<MicMode>('on');
  /** Auto was chosen but cannot be detected (whole-system source / no OS support): it records like «on». */
  micAutoUnsupported = $state(false);
  elapsed = $derived(this.phase === 'recording' ? Math.max(0, Math.floor((this.now - this.startedAt) / 1000)) : 0);
  #tick: ReturnType<typeof setInterval> | null = null;
  #off: (() => void) | null = null;
  #pendingStart: { folder: FolderKey | null; target: Target | null; sourceLabel: string; languages: string[] | null; scenario: Scenario | null } | null = null;

  async start(folder: FolderKey | null, target: Target | null, sourceLabel: string, languages: string[] | null = null, scenario: Scenario | null = null): Promise<void> {
    if (this.phase === 'recording') return;
    languages = languages ? [...languages] : null; // plain array, not a reactive proxy (it crosses IPC)
    let st: SessionState;
    try {
      st = await api.sessionStart({ title: null, folder: folder && folder !== SYS_UNSORTED ? folderRef(folder) : null, system: target, mic: null, demo: false, languages, scenario });
    } catch (e) {
      // No engine: the backend already raised the «download the model» prompt (engine://needed); nothing started.
      if (e instanceof CommandError && e.app.code === 'engine_not_ready') {
        this.#pendingStart = { folder, target, sourceLabel, languages, scenario };
        return;
      }
      throw e;
    }
    this.#pendingStart = null;
    // The backend remembers the pick as `stt.last_languages`; mirror it so the selector keeps it without a reload.
    if (languages?.length) prefs.value = mergePatch(prefs.value, { stt: { last_languages: languages } });
    this.#mirrorMic(st);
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
    this.phase = 'recording';
    this.callId = call;
    this.folder = folder;
    this.sourceLabel = sourceLabel;
    this.startedAt = Date.now();
    this.now = this.startedAt;
    this.lines = [];
    this.#tick = setInterval(() => (this.now = Date.now()), 1000);
    void this.#checkBackend();
    this.#off = api.onLiveLine((l) => {
      // A background correction re-emits an already shown utterance: replace it in place.
      const i = l.utt === undefined ? -1 : this.lines.findIndex((x) => x.utt === l.utt && x.speaker === l.speaker);
      if (i >= 0) this.lines[i] = { ...this.lines[i]!, text: l.text };
      else this.lines.push({ ...l, at_s: this.elapsed });
    });
  }
  /** Once per app run: tell the user when the local worker landed on the CPU (the worker reports its backend a few seconds after start). */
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
  /** Follow a session started or stopped elsewhere (record bind, overlay, demo end). */
  sync(s: SessionState): void {
    this.#mirrorMic(s);
    if (s.phase === 'recording' && this.phase === 'idle') this.#begin(s.call, SYS_UNSORTED, '');
    else if (s.phase === 'idle' && this.phase === 'recording') {
      const done = this.callId;
      this.#off?.();
      if (this.#tick) clearInterval(this.#tick);
      this.phase = 'idle';
      void this.#finished(done);
    }
  }
  /** A main window opened (or reopened after being closed) while a call is being recorded: take the running state. */
  async hydrate(): Promise<void> {
    if (this.phase !== 'idle') return;
    const s = await api.sessionState().catch(() => null);
    if (!s || s.phase !== 'recording' || this.phase !== 'idle') return;
    this.sync(s);
    const c = s.call ? library.call(s.call) : undefined;
    if (!c) return;
    this.folder = folderKey(c.folder);
    const t = Date.parse(c.started);
    if (Number.isFinite(t)) { this.startedAt = t; this.now = Date.now(); }
  }
  /** F8: a recording ended (stop button, bind, overlay): library home, window in front, new call on top. */
  async #finished(call: string | null): Promise<void> {
    await library.reload().catch(() => undefined);
    ui.justFinished = call;
    router.go(hrefs.home);
    void focusMainWindow();
    setTimeout(() => { if (ui.justFinished === call) ui.justFinished = null; }, 6000);
  }
  #mirrorMic(s: SessionState): void {
    this.micOn = s.mic_on ?? true;
    this.micMode = s.mic_mode ?? 'on';
    this.micAutoUnsupported = s.mic_auto_unsupported ?? false;
  }
  /** Live mic mode (on / off / auto); the backend writes the transcript markers on every switch. */
  async setMicMode(mode: MicMode): Promise<void> {
    if (this.phase !== 'recording') return;
    this.#mirrorMic(await api.sessionSetMicMode(mode));
  }
  /** Live mic switch (button in the recording bar); the backend writes the transcript marker. */
  async setMic(on: boolean): Promise<void> {
    if (this.phase !== 'recording') return;
    const prev = this.micOn;
    this.micOn = on;
    try { this.#mirrorMic(await api.sessionSetMic(on)); } catch (e) { this.micOn = prev; throw e; }
  }
  async stop(): Promise<void> {
    if (this.phase !== 'recording') return;
    this.#off?.();
    if (this.#tick) clearInterval(this.#tick);
    this.phase = 'idle';
    const done = this.callId;
    await api.sessionStop();
    await this.#finished(done);
  }
}
export const session = new Session();

class Ui {
  paletteOpen = $state(false);
  /** Briefly highlights the «Новый созвон» card after a jump from another screen. */
  flashNew = $state(false);
  /** The call that just stopped recording: highlighted at the top of Recent for a few seconds. */
  justFinished = $state<string | null>(null);
  /** Open «Переместить в…» menu (context menu or the ⋯ button). */
  moveMenu = $state<{ id: string; x: number; y: number; doc?: { folder: string } } | null>(null);
  openMove(id: string, x: number, y: number): void { this.moveMenu = { id, x, y }; }
  /** The same menu for a document (G8); `folder` is where it is now. */
  openMoveDoc(id: string, folder: string, x: number, y: number): void { this.moveMenu = { id, x, y, doc: { folder } }; }
  /** «Переименовать» from a list or the sidebar: the small dialog (pages rename inline). */
  renameTarget = $state<{ kind: 'call' | 'folder' | 'doc'; id: string; title: string } | null>(null);
  /** Bumped when a document changed (renamed, moved, restored) so open lists and pages reload. */
  docsRev = $state(0);

  callTab = $state<'transcript' | 'readable' | 'summary' | 'qa' | 'shots' | 'sources' | 'md'>('transcript');
  /** G5: the header «Новый созвон» popover (never shown on the library home). */
  newCallOpen = $state(false);
  /** Folder the popover starts with when opened from a folder's empty state («Новый созвон здесь»). */
  newCallFolder = $state<string | null>(null);
  /** The «Новая папка» dialog (sidebar «+», empty states). */
  newFolderOpen = $state(false);
  /** Folder whose «Удалить папку» confirmation is open. */
  deleteFolderKey = $state<string | null>(null);
  /** A real call cannot start: the prompt to download the model / pick a cloud engine (`engine://needed`). */
  engineNeeded = $state<EngineNeeded | null>(null);
  toast = $state<string | null>(null);
  /** An action shown inside the toast (e.g. «Отменить» after moving a document to the trash). */
  toastAction = $state<{ label: string; run: () => void; dismissLabel?: string } | null>(null);
  #timer: ReturnType<typeof setTimeout> | null = null;
  notify(msg: string, action: { label: string; run: () => void; dismissLabel?: string } | null = null, ms?: number): void {
    this.toast = msg;
    this.toastAction = action;
    if (this.#timer) clearTimeout(this.#timer);
    this.#timer = setTimeout(() => { this.toast = null; this.toastAction = null; }, ms ?? (action ? 6000 : 3200));
  }
}
export const ui = new Ui();
let cpuToastShown = false;

/** Search index status (`index://status`): drives the «keyword only» notice and the embedder card. */
class Index {
  status = $state<IndexStatus | null>(null);
  async refresh(): Promise<void> {
    try { this.status = await api.indexStatus(); } catch { this.status = null; }
  }
  /** The semantic half is not available: results are keyword-only until it is built. */
  keywordOnly = $derived(this.status !== null && this.status.semantic.state !== 'ready');
}
export const index = new Index();

/** Bring the main window to the front (the backend also does this; plain browsers have no window). */
export async function focusMainWindow(): Promise<void> {
  if (!hasTauri) return;
  try {
    const { getCurrentWindow } = await import('@tauri-apps/api/window');
    const w = getCurrentWindow();
    await w.show();
    await w.unminimize();
    await w.setFocus();
  } catch { /* no core:window permission for this webview: the backend raises the window itself */ }
}

/** Backend events that change main-window state (no-op in a plain browser). */
export function attachEvents(): void {
  installs.ensure(); // follow model downloads from the start, also with no card open
  api.onEngineNeeded((e) => { ui.engineNeeded = e; });
  if (!hasTauri) return;
  let t: ReturnType<typeof setTimeout> | undefined;
  void on(EVENTS.storeChanged, () => { clearTimeout(t); t = setTimeout(() => void library.reload(), 300); });
  void on<Settings>(EVENTS.settingsChanged, (s) => { prefs.value = s; locale.setSetting((s.ui?.language ?? 'auto') as LangSetting); });
  void on<SessionState>(EVENTS.sessionState, (s) => { if (s.phase === 'idle') session.sttLoading = false; session.sync(s); });
  void on<{ action: string; shots?: number }>('binds://fired', (e) => ui.notify(tm('m.bindShot', { n: e.shots ?? 1 })));
  void on<{ perm: string }>('binds://failed', (e) => ui.notify(tm('m.bindFailedPerm', { perm: tm(`m.perm.${e.perm}` as Key) })));
  // A worker that cannot start (unsupported CPU, model never ready) ends the «loading» state with a named cause.
  void on<{ recoverable: boolean; code?: string | null }>(EVENTS.sttError, (e) => {
    if (e.recoverable) return;
    session.sttLoading = false;
    const code = e.code ?? 'stt_engine';
    ui.notify(tm(`error.${code}` as Key));
  });
  void on<{ code: string }>(EVENTS.appNotice, (e) => ui.notify(tm(`error.${e.code}` as Key)));
  void on<{ loading: boolean }>(EVENTS.sttLoading, (e) => (session.sttLoading = e.loading));
  // go home even when the library reload fails (e.g. the vault is busy writing the just-ended call)
  void on<{ route?: string }>(EVENTS.sessionEnded, () => { void library.reload().catch(() => undefined).then(() => { router.go(hrefs.home); }); });
}
