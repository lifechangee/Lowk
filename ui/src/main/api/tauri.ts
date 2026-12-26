import { invoke } from '@tauri-apps/api/core';
import { commands, EVENTS, on } from '../../lib/ipc';
import type { AboutInfo, KeyCheck, AiIssue, AppError, BindReport, DataDirInfo, DiagnosticsSaved, DocPatch, Document, EmbedderInfo, EngineDescriptor, EngineInfo, EngineProgress, FolderMeta, HwInfo, ImportSummary, IndexStatus, IngestProgress, LlmProviderStatus, LocalServer, MicMode, MicPreset, NetworkCheck, NetworkStatus, NewFolder, Os, PermKind, PermState, PinnedUsage, StuckOutcome, RecoveredCall, ReindexScope, RetxEvent, RetxPreset, RetxStatus, SearchQuery, SearchResults, SelfTestReport, SessionState, Settings, SourceInfo, Template, StartOpts, StealthStatus, SttDiagnostics, SttEvent, SummaryEvent, TrashedFolder, UpdateStatus } from '../../lib/ipc';
import { CommandError, detectOs, folderKey, folderRef, type Backend, type EngineNeeded, type NavRoute, type CallDetail, type FolderDetail, type FolderKey, type LibrarySnapshot, type LiveLine, type PickedFile, type SecretProvider } from './types';

export { CommandError };

type Res<T> = { status: 'ok'; data: T } | { status: 'error'; error: AppError };
function ok<T>(r: Res<T>): T {
  if (r.status === 'error') {
    if (typeof r.error === 'string') {
      console.error('[lowk] command rejected:', r.error);
      throw new CommandError({ code: 'unknown', params: {}, detail: r.error } as unknown as AppError);
    }
    throw new CommandError(r.error);
  }
  return r.data;
}

const PERMS: PermKind[] = ['microphone', 'system_audio', 'screen_recording', 'input_monitoring', 'accessibility'];

export class TauriBackend implements Backend {
  readonly isMock: boolean = false;
  platform(): Os { return detectOs(); }
  #vaultOpen = false;
  #vaultOpening: Promise<void> | null = null;

  async localeGet(): Promise<string> { return commands.localeGet(); }
  async settingsGet(): Promise<Settings> { return commands.settingsGet(); }
  async navTake(): Promise<NavRoute | null> { return (await commands.navTake()) as NavRoute | null; }
  async onNav(cb: () => void): Promise<void> {
    const { listen } = await import('@tauri-apps/api/event');
    await Promise.all(['nav://source', 'nav://settings'].map((name) => listen(name, () => cb())));
  }
  async stuckEdit(title: string | null): Promise<void> { await commands.stuckEdit(title); }
  async stuckEditSaved(ticket: number, ok: boolean): Promise<void> { await commands.stuckEditSaved(ticket, ok); }
  async stuckRestart(): Promise<void> { await commands.stuckPress('restart'); }
  onStuckSave(cb: (ticket: number) => void): () => void { return TauriBackend.#listen('stuck://save', cb); }
  async stuckOutcomeTake(): Promise<StuckOutcome | null> { return commands.stuckOutcomeTake(); }
  onStuckOutcome(cb: () => void): () => void { return TauriBackend.#listen('stuck://outcome', cb); }
  async settingsWarning(): Promise<boolean> { return commands.settingsWarning(); }
  async settingsWarningDismiss(): Promise<void> { await commands.settingsWarningDismiss(); }
  async templateDefaults(): Promise<Template[]> { return commands.templateDefaults(); }
  async settingsPatch(patch: unknown): Promise<Settings> { return ok(await commands.settingsPatch(patch)); }

  async updateStatus(): Promise<UpdateStatus> { return commands.updateStatus(); }
  async updateCheck(manual: boolean): Promise<UpdateStatus> { return ok(await commands.updateCheck(manual)); }
  async updateInstall(): Promise<UpdateStatus> { return commands.updateInstall(); }
  async updateRestart(): Promise<UpdateStatus> { return commands.updateRestart(); }
  async updateSkip(version: string): Promise<UpdateStatus> { return ok(await commands.updateSkip(version)); }

  async #ensureVault(): Promise<void> {
    if (this.#vaultOpen) return;
    if (!this.#vaultOpening) {
      const opening = (async () => {
        ok(await commands.vaultOpen(null));
        this.#vaultOpen = true;
      })();
      this.#vaultOpening = opening;
      void opening.catch(() => {
        if (this.#vaultOpening === opening) this.#vaultOpening = null;
      });
    }
    return this.#vaultOpening;
  }

  async libraryList(): Promise<LibrarySnapshot> {
    await this.#ensureVault();
    const [folders, calls, summarized] = await Promise.all([commands.folderList(), commands.callList(null, true), commands.callSummarized()]);
    return { folders: ok(folders).filter((f) => f.id.kind === 'user'), calls: ok(calls), summarized: ok(summarized) };
  }
  async folderGet(key: FolderKey): Promise<FolderDetail | null> {
    const ref = folderRef(key);
    if (ref.kind !== 'user') return null;
    try {
      const d = ok(await commands.folderGet(ref));
      return { meta: d.meta, instructions: d.instructions };
    } catch { return null; }
  }
  async folderCardUnreadable(key: FolderKey): Promise<boolean> {
    try { ok(await commands.folderGet(folderRef(key))); return false; } catch (e) { return e instanceof CommandError && e.app.code === 'not_found'; }
  }
  async callGet(id: string): Promise<CallDetail | null> {
    try { return ok(await commands.callGet(id)) as CallDetail; } catch (e) {
      if (e instanceof CommandError && e.app.code === 'not_found') return null;
      throw e;
    }
  }
  async callImage(id: string, relPath: string): Promise<string> { return ok(await commands.callImage(id, relPath)); }
  async recoveredTake(): Promise<RecoveredCall[]> { return commands.recoveredTake(); }
  async folderCreate(input: NewFolder): Promise<FolderMeta> { return ok(await commands.folderCreate(input)); }
  async folderUpdate(id: string, patch: { title?: string; instructions?: string; allow_cloud?: boolean; mic?: MicPreset; retx?: RetxPreset }): Promise<void> {
    ok(await commands.folderUpdate(id, { title: patch.title ?? null, allow_cloud: patch.allow_cloud ?? null, default_template: null, mic: patch.mic ?? null, retx: patch.retx ?? null, instructions: patch.instructions ?? null }));
  }
  async callTrash(id: string): Promise<void> { ok(await commands.callDelete(id)); }
  async folderDelete(id: string): Promise<void> { ok(await commands.folderDelete(id)); }
  async folderRestore(id: string): Promise<void> { ok(await commands.folderRestore(id)); }
  async trashFolders(): Promise<TrashedFolder[]> { return ok(await commands.trashFolders()); }
  async callRestore(id: string): Promise<void> { ok(await commands.callRestore(id)); }
  async callMove(id: string, folder: FolderKey): Promise<void> { ok(await commands.callMove(id, folderRef(folder))); }
  async callRename(id: string, title: string): Promise<void> { ok(await commands.callRename(id, title)); }
  async trashEmpty(): Promise<void> { ok(await commands.trashEmpty()); }
  async exportMarkdown(id: string): Promise<string> { return ok(await commands.callGetMd(id)); }
  async revealPath(path: string): Promise<void> { ok(await commands.pathReveal(path)); }
  async logsReveal(): Promise<void> { ok(await commands.logsReveal()); }
  async dataDirInfo(): Promise<DataDirInfo> { return ok(await commands.dataDirInfo()); }
  async dataDirMove(path: string | null): Promise<void> { ok(await commands.dataDirMove(path)); }
  async appAbout(): Promise<AboutInfo> { return commands.appAbout(); }
  async licensesText(): Promise<string> { return commands.licensesText(); }
  async networkStatus(): Promise<NetworkStatus> { return commands.networkStatus(); }
  async networkCheck(proxy: string): Promise<NetworkCheck> { return ok(await commands.networkCheck(proxy)); }
  async diagnosticsSave(dest: string): Promise<DiagnosticsSaved> { return ok(await commands.diagnosticsSave(dest)); }
  async sourceList(): Promise<SourceInfo[]> { return ok(await commands.sourceList()); }
  async sourceListInstalled(): Promise<SourceInfo[]> { return ok(await commands.sourceListInstalled()); }
  async engines(): Promise<EngineDescriptor[]> { return commands.engineList(); }
  async engineStatus(): Promise<EngineInfo[]> { return commands.engineStatus(); }
  async sttDiagnostics(): Promise<SttDiagnostics | null> { return commands.sttDiagnostics(); }
  async engineInstall(id: string): Promise<void> { ok(await commands.engineInstall(id)); }
  async engineInstallCancel(): Promise<void> { await commands.engineInstallCancel(); }
  onEngineProgress(cb: (p: EngineProgress) => void): () => void {
    let off: (() => void) | undefined;
    let dead = false;
    void on<EngineProgress>(EVENTS.engineProgress, cb).then((u) => (dead ? u() : (off = u)));
    return () => { dead = true; off?.(); };
  }
  async hwProbe(): Promise<HwInfo> { return ok(await commands.hwProbe()).report.info; }
  async permStatus(): Promise<Record<PermKind, PermState>> {
    const s = await commands.permStatus();
    return Object.fromEntries(PERMS.map((k) => [k, s[k] ?? 'unknown'])) as Record<PermKind, PermState>;
  }
  async stealthStatus(): Promise<StealthStatus> { return commands.stealthStatus(); }
  async stealthMainRefused(): Promise<boolean> { return commands.stealthMainRefused(); }
  async stealthSelftest(): Promise<SelfTestReport> { return ok(await commands.stealthSelftest()); }
  onStealthStatus(cb: (s: StealthStatus) => void): () => void { return TauriBackend.#listen(EVENTS.stealthStatus, cb); }
  async permRequest(kind: PermKind): Promise<PermState> { return ok(await commands.permRequest(kind)); }
  async permOpenSettings(kind: PermKind): Promise<void> { await commands.permOpenSettings(kind); }
  async appRelaunch(): Promise<void> { await commands.appRelaunch(); }
  onEngineNeeded(cb: (e: EngineNeeded) => void): () => void {
    let off: (() => void) | undefined;
    let dead = false;
    void on<EngineNeeded>('engine://needed', cb).then((u) => (dead ? u() : (off = u)));
    return () => { dead = true; off?.(); };
  }
  onBindReport(cb: (r: BindReport) => void): () => void {
    let off: (() => void) | undefined;
    let dead = false;
    void on<BindReport>('binds://report', cb).then((u) => (dead ? u() : (off = u)));
    return () => { dead = true; off?.(); };
  }
  async secretStatus(p: SecretProvider): Promise<boolean> { return ok(await commands.secretStatus(p)); }
  async llmModels(): Promise<string[]> { return ok(await commands.llmModels()); }
  async secretSet(p: SecretProvider, value: string): Promise<void> { ok(await commands.secretSet(p, value)); }
  async secretDelete(p: SecretProvider): Promise<void> { ok(await commands.secretDelete(p)); }
  async secretCheck(p: SecretProvider): Promise<{ ok: boolean; check?: KeyCheck; error?: AppError }> {
    try { return { ok: true, check: await this.llmKeyTest(p) }; } catch (e) { return { ok: false, error: e instanceof CommandError ? e.app : { code: 'unknown' } }; }
  }
  async pickVaultDir(): Promise<string | null> {
    const r = await invoke<string | string[] | null>('plugin:dialog|open', { options: { multiple: false, directory: true } });
    return Array.isArray(r) ? (r[0] ?? null) : r;
  }
  async bindReport(): Promise<BindReport> { return (await commands.bindsGet()).report; }

  async sessionStart(opts: StartOpts): Promise<SessionState> { return ok(await commands.sessionStart(opts)); }
  async sessionStop(): Promise<void> { ok(await commands.sessionStop()); }
  async sessionState(): Promise<SessionState> { return commands.sessionState(); }
  async sessionSetMic(on: boolean): Promise<SessionState> { return ok(await commands.sessionSetMic(on)); }
  async sessionSetMicMode(mode: MicMode): Promise<SessionState> { return ok(await commands.sessionSetMicMode(mode)); }
  onLiveLine(cb: (line: LiveLine) => void): () => void {
    let off: (() => void) | undefined;
    let dead = false;
    void on<SttEvent>(EVENTS.sttSegment, (e) => { if (e.kind === 'final' && e.text.trim()) cb({ speaker: e.stream, text: e.text.trim(), utt: e.utt }); }).then((u) => (dead ? u() : (off = u)));
    return () => { dead = true; off?.(); };
  }

  static #listen<T>(name: string, cb: (p: T) => void): () => void {
    let off: (() => void) | undefined;
    let dead = false;
    void on<T>(name, cb).then((u) => (dead ? u() : (off = u)));
    return () => { dead = true; off?.(); };
  }
  async docList(folder: FolderKey): Promise<Document[]> { return ok(await commands.docList(folderRef(folder))); }
  async docGet(id: string): Promise<Document | null> { try { return ok(await commands.docGet(id)); } catch { return null; } }
  async #sized(paths: string[]): Promise<PickedFile[]> {
    const sizes = await commands.fileSizes(paths).catch((): number[] => []);
    return paths.map((path, i) => ({ path, name: path.split(/[\\/]/).pop() ?? path, size_bytes: sizes[i] ?? 0 }));
  }
  async pickDocuments(): Promise<PickedFile[] | null> {
    const r = await invoke<string[] | string | null>('plugin:dialog|open', { options: { multiple: true, directory: false, filters: [{ name: 'Documents', extensions: ['pdf', 'docx', 'pptx', 'key', 'xlsx', 'csv', 'tsv', 'txt', 'md', 'png', 'jpg', 'jpeg', 'heic', 'webp', 'tif', 'tiff'] }] } });
    if (!r) return null;
    return this.#sized(Array.isArray(r) ? r : [r]);
  }
  onFileDrop(cb: (files: PickedFile[]) => void): () => void {
    let off: (() => void) | undefined;
    let dead = false;
    void import('@tauri-apps/api/webview').then(({ getCurrentWebview }) => getCurrentWebview().onDragDropEvent((e) => {
      if (e.payload.type === 'drop') void this.#sized(e.payload.paths).then(cb);
    })).then((u) => (dead ? u() : (off = u))).catch(() => undefined);
    return () => { dead = true; off?.(); };
  }
  async docImport(folder: FolderKey, files: PickedFile[], opts?: { pin?: boolean; onDuplicate?: 'copy' | 'replace' }): Promise<Document[]> {
    return ok(await commands.docImport(files.map((f) => ({ folder: folderRef(folder), source_path: f.path, title: null, pin: !!opts?.pin, on_duplicate: opts?.onDuplicate ?? 'reject' }))));
  }
  async docFindDuplicates(folder: FolderKey, files: PickedFile[]): Promise<Array<{ index: number; existing: Document }>> {
    return ok(await commands.docFindDuplicates(files.map((f) => ({ folder: folderRef(folder), source_path: f.path, title: null, pin: false, on_duplicate: 'reject' as const }))));
  }
  async docGetMd(id: string): Promise<string> { return ok(await commands.docGetMd(id)); }
  async docSaveMd(id: string, md: string): Promise<Document> { return ok(await commands.docSaveMd(id, md)); }
  async docPatch(id: string, patch: DocPatch): Promise<Document> { return ok(await commands.docPatch(id, patch)); }
  async docDelete(id: string): Promise<void> { ok(await commands.docDelete(id)); }
  async docRestore(id: string): Promise<Document> { return ok(await commands.docRestore(id)); }
  async docRetry(id: string): Promise<Document> { return ok(await commands.docRetry(id)); }
  async docCancel(id: string): Promise<void> { ok(await commands.docCancel(id)); }
  async docsPinnedUsage(folder: FolderKey): Promise<PinnedUsage> { return ok(await commands.docsPinnedUsage(folderRef(folder))); }
  onDocProgress(cb: (p: IngestProgress) => void): () => void { return TauriBackend.#listen('doc://progress', cb); }

  async searchQuery(q: SearchQuery): Promise<SearchResults> { return ok(await commands.searchQuery(q)); }
  async indexStatus(): Promise<IndexStatus> { return ok(await commands.indexStatus()); }
  async indexRebuild(scope: ReindexScope): Promise<void> { ok(await commands.indexRebuild(scope)); }
  onIndexStatus(cb: (s: IndexStatus) => void): () => void { return TauriBackend.#listen('index://status', cb); }
  onAiHealth(cb: (issue: AiIssue | null) => void): () => void { return TauriBackend.#listen<{ issue: AiIssue | null }>(EVENTS.aiHealth, (e) => cb(e.issue)); }
  async embedderInfo(): Promise<EmbedderInfo> { return ok(await commands.embedderInfo()); }
  async embedderInstall(): Promise<void> { ok(await commands.embedderInstall()); }
  async embedderInstallCancel(): Promise<void> { ok(await commands.embedderInstallCancel()); }

  async llmReadableTextCancel(call: string): Promise<void> { ok(await commands.llmReadableTextCancel(call)); }
  async llmTidyInstructions(folder: string, notes: string): Promise<string> { return ok(await commands.llmTidyInstructions(folder, notes)); }
  async llmReadableText(call: string): Promise<string> { return ok(await commands.llmReadableText(call)); }
  async llmSummarize(call: string): Promise<void> { ok(await commands.llmSummarize(call)); }
  async llmSummarizeCancel(call: string): Promise<void> { ok(await commands.llmSummarizeCancel(call)); }
  onSummaryEvent(cb: (e: SummaryEvent) => void): () => void { return TauriBackend.#listen('summary://event', cb); }
  async llmProviderStatus(): Promise<LlmProviderStatus> { return ok(await commands.llmProviderStatus()); }
  async llmKeyTest(providerId: string): Promise<KeyCheck> { return ok(await commands.llmKeyTest(providerId)); }
  async llmDetectLocal(): Promise<LocalServer[]> { return ok(await commands.llmDetectLocal()); }

  async retxStatus(call: string): Promise<RetxStatus> { return ok(await commands.retxStatus(call)); }
  async retxStart(call: string): Promise<void> { ok(await commands.retxStart(call)); }
  async retxCancel(call: string): Promise<void> { ok(await commands.retxCancel(call)); }
  async retxRestore(call: string, rev: number): Promise<void> { ok(await commands.retxRestore(call, rev)); }
  onRetxEvent(cb: (e: RetxEvent) => void): () => void { return TauriBackend.#listen('retx://event', cb); }

  async pickSavePath(defaultName: string): Promise<string | null> {
    const extension = defaultName.split('.').pop() ?? '';
    return invoke<string | null>('plugin:dialog|save', { options: { defaultPath: defaultName.replace(/[\\/:*?"<>|]/g, '-'), filters: [{ name: extension, extensions: [extension] }] } });
  }
  async pickOpenPath(extension: string): Promise<string | null> {
    const r = await invoke<string | string[] | null>('plugin:dialog|open', { options: { multiple: false, directory: false, filters: [{ name: extension, extensions: [extension] }] } });
    return Array.isArray(r) ? (r[0] ?? null) : r;
  }
  async callExport(id: string, dest: string): Promise<void> { ok(await commands.callExport(id, dest)); }
  async folderExport(folder: string, dest: string): Promise<number> { return ok(await commands.folderExport(folder, dest)); }
  async folderImport(src: string): Promise<ImportSummary> { return ok(await commands.folderImport(src)); }
  async exportVault(dest: string): Promise<number> { return ok(await commands.exportVault(dest, false)); }
  async importVault(src: string): Promise<ImportSummary> { return ok(await commands.importVault(src)); }
}
