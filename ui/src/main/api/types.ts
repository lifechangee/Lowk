import type {
  KeyCheck,
  AiIssue,
  AboutInfo,
  AppError,
  DiagnosticsSaved,
  BindReport,
  CallMeta,
  DocPatch,
  Document,
  EmbedderInfo,
  EngineDescriptor,
  EngineInfo,
  EngineProgress,
  FolderMeta,
  FolderRef,
  HwInfo,
  ImportSummary,
  IndexStatus,
  IngestProgress,
  LlmProviderStatus,
  LocalServer,
  MicMode,
  MicPreset,
  NetworkCheck,
  DataDirInfo,
  NetworkStatus,
  NewFolder,
  Os,
  PermKind,
  QaOrigin,
  Scenario,
  StuckOutcome, RecoveredCall,
  PermState,
  PinnedUsage,
  ReindexScope,
  RetxEvent,
  RetxPreset,
  RetxStatus,
  SearchQuery,
  SearchResults,
  SelfTestReport,
  SessionState,
  StealthStatus, Template,
  SttDiagnostics,
  UpdateStatus,
  Settings,
  SourceInfo,
  SourceRef,
  StartOpts,
  Stream,
  SummaryEvent,
  TrashedFolder,
} from '../../lib/ipc';

export type { RetxEvent, RetxPreset, RetxStatus, RetxRevision } from '../../lib/ipc';
export type { SearchResults, SearchHit, Document, IngestProgress, PinnedUsage, IndexStatus, EmbedderInfo, TrashedFolder, SummaryEvent, ImportSummary, SourceRef, LlmProviderStatus, LocalServer, LocalModel } from '../../lib/ipc';

export const SYS_UNSORTED = 'sys:unsorted';
export const SYS_TRASH = 'sys:trash';

export type FolderKey = string;

export function folderKey(ref: FolderRef): FolderKey {
  return ref.kind === 'user' ? ref.id : ref.kind === 'unsorted' ? SYS_UNSORTED : SYS_TRASH;
}
export function folderRef(key: FolderKey): FolderRef {
  return key === SYS_UNSORTED ? { kind: 'unsorted' } : key === SYS_TRASH ? { kind: 'trash' } : { kind: 'user', id: key };
}
export const isSystemKey = (key: FolderKey): boolean => key === SYS_UNSORTED || key === SYS_TRASH;

export type Utterance = { at_s: number; speaker: Stream; text: string; marker?: boolean };

export type QaItem = {
  id: string;
  at_s: number;
  question: string;
  question_stream: Stream;
  answer: string;
  template: string;
  my_answer: string | null;
  my_answer_at_s: number | null;
  origin?: QaOrigin | null;
  sources?: SourceRef[];
  withheld?: number;
};

export type ShotItem = {
  id: string;
  at_s: number;
  rel_path: string;
  title: string;
  caption: string;
  source: 'manual' | 'auto';
};

export type CallDetail = {
  meta: CallMeta;
  summary: string | null;
  readable_text?: string | null;
  transcript: Utterance[];
  qa: QaItem[];
  shots: ShotItem[];
  scenario?: Scenario | null;
  keep_audio: boolean;
  model: string;
  sources?: SourceRef[];
};

export type FolderDetail = { meta: FolderMeta; instructions: string };

export type LibrarySnapshot = { folders: FolderMeta[]; calls: CallMeta[]; summarized: string[] };

export type NavRoute = { kind: 'source'; source: SourceRef } | { kind: 'settings'; page: string } | { kind: 'notice'; code: string } | { kind: 'engine'; need: EngineNeeded };
export type PickedFile = { name: string; path: string; size_bytes: number };

export class CommandError extends Error {
  constructor(readonly app: AppError) {
    super(app.code);
  }
}

export type SecretProvider = 'openrouter' | 'deepseek' | 'stt-cloud';

export type LiveLine = { speaker: Stream; text: string; utt?: number };

export interface Backend {
  readonly isMock: boolean;
  platform(): Os;
  localeGet(): Promise<string>;
  settingsGet(): Promise<Settings>;
  settingsPatch(patch: unknown): Promise<Settings>;
  updateStatus(): Promise<UpdateStatus>;
  updateCheck(manual: boolean): Promise<UpdateStatus>;
  updateInstall(): Promise<UpdateStatus>;
  updateRestart(): Promise<UpdateStatus>;
  updateSkip(version: string): Promise<UpdateStatus>;

  libraryList(): Promise<LibrarySnapshot>;
  folderGet(key: FolderKey): Promise<FolderDetail | null>;
  callGet(id: string): Promise<CallDetail | null>;
  callImage(id: string, relPath: string): Promise<string>;
  recoveredTake(): Promise<RecoveredCall[]>;
  folderCreate(input: NewFolder): Promise<FolderMeta>;
  folderUpdate(id: string, patch: { title?: string; instructions?: string; allow_cloud?: boolean; mic?: MicPreset; retx?: RetxPreset }): Promise<void>;
  callTrash(id: string): Promise<void>;
  folderDelete(id: string): Promise<void>;
  folderRestore(id: string): Promise<void>;
  trashFolders(): Promise<TrashedFolder[]>;
  callRestore(id: string): Promise<void>;
  callMove(id: string, folder: FolderKey): Promise<void>;
  callRename(id: string, title: string): Promise<void>;
  trashEmpty(): Promise<void>;
  exportMarkdown(id: string): Promise<string>;

  docList(folder: FolderKey): Promise<Document[]>;
  docGet(id: string): Promise<Document | null>;
  pickDocuments(): Promise<PickedFile[] | null>;
  onFileDrop(cb: (files: PickedFile[]) => void): () => void;
  docImport(folder: FolderKey, files: PickedFile[], opts?: { pin?: boolean; onDuplicate?: 'copy' | 'replace' }): Promise<Document[]>;
  docFindDuplicates(folder: FolderKey, files: PickedFile[]): Promise<Array<{ index: number; existing: Document }>>;
  docGetMd(id: string): Promise<string>;
  docSaveMd(id: string, md: string): Promise<Document>;
  docPatch(id: string, patch: DocPatch): Promise<Document>;
  docDelete(id: string): Promise<void>;
  docRestore(id: string): Promise<Document>;
  docRetry(id: string): Promise<Document>;
  docCancel(id: string): Promise<void>;
  docsPinnedUsage(folder: FolderKey): Promise<PinnedUsage>;
  onDocProgress(cb: (p: IngestProgress) => void): () => void;

  searchQuery(q: SearchQuery): Promise<SearchResults>;
  indexStatus(): Promise<IndexStatus>;
  indexRebuild(scope: ReindexScope): Promise<void>;
  onIndexStatus(cb: (s: IndexStatus) => void): () => void;
  onAiHealth(cb: (issue: AiIssue | null) => void): () => void;
  embedderInfo(): Promise<EmbedderInfo>;
  embedderInstall(): Promise<void>;
  embedderInstallCancel(): Promise<void>;

  llmTidyInstructions(folder: string, notes: string): Promise<string>;
  llmReadableText(call: string): Promise<string>;
  llmReadableTextCancel(call: string): Promise<void>;
  llmSummarize(call: string): Promise<void>;
  llmSummarizeCancel(call: string): Promise<void>;
  onSummaryEvent(cb: (e: SummaryEvent) => void): () => void;
  llmProviderStatus(): Promise<LlmProviderStatus>;
  llmDetectLocal(): Promise<LocalServer[]>;
  llmKeyTest(providerId: string): Promise<KeyCheck>;
  llmModels(): Promise<string[]>;
  folderCardUnreadable(key: FolderKey): Promise<boolean>;
  settingsWarning(): Promise<boolean>;
  settingsWarningDismiss(): Promise<void>;
  navTake(): Promise<NavRoute | null>;
  onNav(cb: () => void): Promise<void>;
  stuckEdit(title: string | null): Promise<void>;
  stuckEditSaved(ticket: number, ok: boolean): Promise<void>;
  stuckRestart(): Promise<void>;
  onStuckSave(cb: (ticket: number) => void): () => void;
  stuckOutcomeTake(): Promise<StuckOutcome | null>;
  onStuckOutcome(cb: () => void): () => void;

  retxStatus(call: string): Promise<RetxStatus>;
  retxStart(call: string): Promise<void>;
  retxCancel(call: string): Promise<void>;
  retxRestore(call: string, rev: number): Promise<void>;
  onRetxEvent(cb: (e: RetxEvent) => void): () => void;

  pickSavePath(defaultName: string): Promise<string | null>;
  pickOpenPath(extension: string): Promise<string | null>;
  callExport(id: string, dest: string): Promise<void>;
  folderExport(folder: string, dest: string): Promise<number>;
  folderImport(src: string): Promise<ImportSummary>;
  exportVault(dest: string): Promise<number>;
  importVault(src: string): Promise<ImportSummary>;

  sourceList(): Promise<SourceInfo[]>;
  sourceListInstalled(): Promise<SourceInfo[]>;
  engines(): Promise<EngineDescriptor[]>;
  engineStatus(): Promise<EngineInfo[]>;
  sttDiagnostics(): Promise<SttDiagnostics | null>;
  engineInstall(id: string): Promise<void>;
  engineInstallCancel(): Promise<void>;
  onEngineProgress(cb: (p: EngineProgress) => void): () => void;
  hwProbe(): Promise<HwInfo>;
  permStatus(): Promise<Record<PermKind, PermState>>;
  stealthStatus(): Promise<StealthStatus>;
  stealthMainRefused(): Promise<boolean>;
  stealthSelftest(): Promise<SelfTestReport>;
  onStealthStatus(cb: (s: StealthStatus) => void): () => void;
  permRequest(kind: PermKind): Promise<PermState>;
  permOpenSettings(kind: PermKind): Promise<void>;
  appRelaunch(): Promise<void>;
  onEngineNeeded(cb: (e: EngineNeeded) => void): () => void;
  onBindReport(cb: (r: BindReport) => void): () => void;
  secretStatus(provider: SecretProvider): Promise<boolean>;
  secretSet(provider: SecretProvider, value: string): Promise<void>;
  secretDelete(provider: SecretProvider): Promise<void>;
  secretCheck(provider: SecretProvider): Promise<{ ok: boolean; check?: KeyCheck; balance?: string; error?: AppError }>;
  pickVaultDir(): Promise<string | null>;
  revealPath(path: string): Promise<void>;
  logsReveal(): Promise<void>;
  dataDirInfo(): Promise<DataDirInfo>;
  dataDirMove(path: string | null): Promise<void>;
  appAbout(): Promise<AboutInfo>;
  licensesText(): Promise<string>;
  networkStatus(): Promise<NetworkStatus>;
  networkCheck(proxy: string): Promise<NetworkCheck>;
  diagnosticsSave(dest: string): Promise<DiagnosticsSaved>;
  bindReport(): Promise<BindReport>;

  templateDefaults(): Promise<Template[]>;
  sessionStart(opts: StartOpts): Promise<SessionState>;
  sessionStop(): Promise<void>;
  sessionState(): Promise<SessionState>;
  sessionSetMic(on: boolean): Promise<SessionState>;
  sessionSetMicMode(mode: MicMode): Promise<SessionState>;
  onLiveLine(cb: (line: LiveLine) => void): () => void;
}

export type EngineNeeded = { engine: string; kind: 'local' | 'cloud' | 'none'; size_mb: number; downloading?: boolean };

export function detectOs(): Os {
  const ua = typeof navigator === 'undefined' ? '' : navigator.userAgent;
  return /Windows/i.test(ua) ? 'windows' : /Linux/i.test(ua) && !/Android/i.test(ua) ? 'linux' : 'macos';
}
