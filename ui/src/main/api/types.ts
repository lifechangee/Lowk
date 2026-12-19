// View-model types for the main window. DTOs that already exist in the generated
// bindings are reused as-is; the rest are the shapes the backend provides.
import type {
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
  RecoveredCall,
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
  StealthStatus,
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

/** Router/UI key of a folder: ULID for user folders, reserved ids for the system ones. */
export type FolderKey = string;

export function folderKey(ref: FolderRef): FolderKey {
  return ref.kind === 'user' ? ref.id : ref.kind === 'unsorted' ? SYS_UNSORTED : SYS_TRASH;
}
export function folderRef(key: FolderKey): FolderRef {
  return key === SYS_UNSORTED ? { kind: 'unsorted' } : key === SYS_TRASH ? { kind: 'trash' } : { kind: 'user', id: key };
}
export const isSystemKey = (key: FolderKey): boolean => key === SYS_UNSORTED || key === SYS_TRASH;

export type Utterance = { at_s: number; speaker: Stream; text: string; marker?: boolean };

/** One «Вопрос → Подсказка ИИ → Мой ответ» chain (`lowk-qa` callout). */
export type QaItem = {
  id: string;
  at_s: number;
  question: string;
  question_stream: Stream;
  answer: string;
  /** Display name of the prompt template that produced the answer. */
  template: string;
  my_answer: string | null;
  my_answer_at_s: number | null;
  /** Where the question came from (system speech / my speech / typed / screenshot); absent in calls saved before it was recorded. */
  origin?: QaOrigin | null;
  /** What the answer was grounded on (`llm://sources`): documents, previous calls, instructions. */
  sources?: SourceRef[];
  /** Chunks withheld because the folder is local-only (`allow_cloud = false`). */
  withheld?: number;
};

export type ShotItem = {
  id: string;
  at_s: number;
  /** Relative path inside the call's `.assets/`; the mock renders `title` as a placeholder. */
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
  /** Scenario active when the call ended; Assist calls get «Разбор вопросов» as their result tab. */
  scenario?: Scenario | null;
  keep_audio: boolean;
  /** Answering model shown in the properties pane. */
  model: string;
  /** Union of the sources of every AI answer in the call (Sources tab). */
  sources?: SourceRef[];
};

export type FolderDetail = { meta: FolderMeta; instructions: string };

/** `summarized`: ids of calls that already have a `## Summary` (will become a `CallMeta` field). */
export type LibrarySnapshot = { folders: FolderMeta[]; calls: CallMeta[]; summarized: string[] };

/** A file chosen in the file dialog or dropped on the window (`NewDocument.source_path`). */
export type PickedFile = { name: string; path: string; /** 0 = unknown (native drop: the backend warns with `large_file`). */ size_bytes: number };

/** `AppError` thrown by a failed command (tauri.ts) or a mock failure. */
export class CommandError extends Error {
  constructor(readonly app: AppError) {
    super(app.code);
  }
}

export type SecretProvider = 'openrouter' | 'deepseek' | 'stt-cloud';

/** `utt` identifies the utterance within its stream: a corrected re-emit replaces the shown line. */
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
  /** `null` = no such call (deleted outside the app, vault moved); other failures throw. */
  callGet(id: string): Promise<CallDetail | null>;
  callImage(id: string, relPath: string): Promise<string>;
  /** Calls a crash left unfinished and this launch finished; returned once. */
  recoveredTake(): Promise<RecoveredCall[]>;
  folderCreate(input: NewFolder): Promise<FolderMeta>;
  folderUpdate(id: string, patch: { title?: string; instructions?: string; allow_cloud?: boolean; mic?: MicPreset; retx?: RetxPreset }): Promise<void>;
  callTrash(id: string): Promise<void>;
  /** Moves the folder with ALL its calls and documents to the Trash (restorable). Rejects with `session_busy` while a call is recording in it. */
  folderDelete(id: string): Promise<void>;
  /** Brings a trashed folder back with its calls and documents. */
  folderRestore(id: string): Promise<void>;
  /** Folders sitting in the Trash with what they hold. */
  trashFolders(): Promise<TrashedFolder[]>;
  callRestore(id: string): Promise<void>;
  callMove(id: string, folder: FolderKey): Promise<void>;
  callRename(id: string, title: string): Promise<void>;
  trashEmpty(): Promise<void>;
  exportMarkdown(id: string): Promise<string>;

  // ---- documents ----
  docList(folder: FolderKey): Promise<Document[]>;
  docGet(id: string): Promise<Document | null>;
  /** The file dialog. `null` = cancelled. Rejects with `not_implemented` where the shell has no dialog yet. */
  pickDocuments(): Promise<PickedFile[] | null>;
  /** Files dropped on the window (native drop gives paths; a plain browser uses the HTML5 drop in the component). */
  onFileDrop(cb: (files: PickedFile[]) => void): () => void;
  /** `onDuplicate` applies to files whose content is already in the folder; without it such a file is refused (`doc_duplicate`). */
  docImport(folder: FolderKey, files: PickedFile[], opts?: { pin?: boolean; onDuplicate?: 'copy' | 'replace' }): Promise<Document[]>;
  /** Files of the batch whose content is already in the folder, with the existing document. */
  docFindDuplicates(folder: FolderKey, files: PickedFile[]): Promise<Array<{ index: number; existing: Document }>>;
  docGetMd(id: string): Promise<string>;
  docSaveMd(id: string, md: string): Promise<Document>;
  docPatch(id: string, patch: DocPatch): Promise<Document>;
  docDelete(id: string): Promise<void>;
  docRestore(id: string): Promise<Document>;
  docRetry(id: string): Promise<Document>;
  docCancel(id: string): Promise<void>;
  docsPinnedUsage(folder: FolderKey): Promise<PinnedUsage>;
  /** `doc://progress` */
  onDocProgress(cb: (p: IngestProgress) => void): () => void;

  // ---- search and embedder ----
  searchQuery(q: SearchQuery): Promise<SearchResults>;
  indexStatus(): Promise<IndexStatus>;
  indexRebuild(scope: ReindexScope): Promise<void>;
  /** `index://status` */
  onIndexStatus(cb: (s: IndexStatus) => void): () => void;
  embedderInfo(): Promise<EmbedderInfo>;
  /** Resolves when installed; progress arrives through `onEngineProgress` with `engine === 'embedder'`. */
  embedderInstall(): Promise<void>;
  embedderInstallCancel(): Promise<void>;

  // ---- summary, provider ----
  /** Starts the stream; the events arrive through `onSummaryEvent`. */
  llmReadableText(call: string): Promise<string>;
  llmReadableTextCancel(call: string): Promise<void>;
  llmSummarize(call: string): Promise<void>;
  llmSummarizeCancel(call: string): Promise<void>;
  /** `summary://event` */
  onSummaryEvent(cb: (e: SummaryEvent) => void): () => void;
  llmProviderStatus(): Promise<LlmProviderStatus>;
  /** Probes 127.0.0.1:11434 / :1234 / :8080 (<= 300 ms, no prompts); empty = nothing running. */
  llmDetectLocal(): Promise<LocalServer[]>;
  /** Rejects with the backend error (`api_key_missing`, `network`, `llm_provider`, ...). */
  llmKeyTest(): Promise<void>;
  llmModels(): Promise<string[]>;

  // ---- M3: re-transcription of a saved recording ----
  /** Saved audio present?, a pass running / paused, progress, transcript revisions. */
  retxStatus(call: string): Promise<RetxStatus>;
  /** Starts the background pass; progress arrives through `onRetxEvent`. Rejects with `not_found` (no audio), `local_only_blocked`, `engine_not_ready`, `api_key_missing`, `session_busy`. */
  retxStart(call: string): Promise<void>;
  retxCancel(call: string): Promise<void>;
  /** Sets an older revision (the live transcript) back as the call text. */
  retxRestore(call: string, rev: number): Promise<void>;
  /** `retx://event` */
  onRetxEvent(cb: (e: RetxEvent) => void): () => void;

  // ---- export / import ----
  pickSavePath(defaultName: string): Promise<string | null>;
  pickOpenPath(extension: string): Promise<string | null>;
  folderExport(folder: string, dest: string): Promise<number>;
  folderImport(src: string): Promise<ImportSummary>;
  exportVault(dest: string): Promise<number>;
  importVault(src: string): Promise<ImportSummary>;

  /** Running apps that produce audio right now (G3). */
  sourceList(): Promise<SourceInfo[]>;
  /** Installed apps for “Other…” (G3). */
  sourceListInstalled(): Promise<SourceInfo[]>;
  engines(): Promise<EngineDescriptor[]>;
  /** Fitness / installed / licence per engine (model download card). */
  engineStatus(): Promise<EngineInfo[]>;
  /** STT health incl. the compute backend of the local worker (`cpu_fallback` = running on the CPU). */
  sttDiagnostics(): Promise<SttDiagnostics | null>;
  /** Downloads the engine's models (resumable, SHA-256 checked); resolves when ready, rejects when failed or cancelled. */
  engineInstall(id: string): Promise<void>;
  engineInstallCancel(): Promise<void>;
  onEngineProgress(cb: (p: EngineProgress) => void): () => void;
  hwProbe(): Promise<HwInfo>;
  permStatus(): Promise<Record<PermKind, PermState>>;
  /** Cheap flag state of the overlay protection; changes arrive through `onStealthStatus`. */
  stealthStatus(): Promise<StealthStatus>;
  /** Paints the sentinel and grabs the screen like a capturer would (needs Screen Recording on macOS). */
  stealthSelftest(): Promise<SelfTestReport>;
  /** `stealth://status` */
  onStealthStatus(cb: (s: StealthStatus) => void): () => void;
  permRequest(kind: PermKind): Promise<PermState>;
  permOpenSettings(kind: PermKind): Promise<void>;
  /** Quit and start Lowk again (macOS applies some grants only to a fresh process). */
  appRelaunch(): Promise<void>;
  onEngineNeeded(cb: (e: EngineNeeded) => void): () => void;
  /** `binds://report`: live status of every bind (degraded = a permission is missing). */
  onBindReport(cb: (r: BindReport) => void): () => void;
  secretStatus(provider: SecretProvider): Promise<boolean>;
  secretSet(provider: SecretProvider, value: string): Promise<void>;
  secretDelete(provider: SecretProvider): Promise<void>;
  secretCheck(provider: SecretProvider): Promise<{ ok: boolean; balance?: string; error?: AppError }>;
  pickVaultDir(): Promise<string | null>;
  revealPath(path: string): Promise<void>;
  /** Opens the folder with lowk.log (support). */
  logsReveal(): Promise<void>;
  /** Settings -> Storage: the data root (models, engines, logs) and the state of a running move. */
  dataDirInfo(): Promise<DataDirInfo>;
  /** Moves models and engines (copy, verify, delete old) to `path`; `null` = the default folder. Poll `dataDirInfo`. */
  dataDirMove(path: string | null): Promise<void>;
  /** Settings -> About: version, commit, build date, licence, source link. */
  appAbout(): Promise<AboutInfo>;
  /** The bundled THIRD_PARTY.md. */
  licensesText(): Promise<string>;
  /** Settings -> Network: the proxy found in the environment / OS settings. */
  networkStatus(): Promise<NetworkStatus>;
  /** GET to the provider through `proxy` (empty = the effective system / saved proxy): status and latency. */
  networkCheck(proxy: string): Promise<NetworkCheck>;
  /** Writes the redacted diagnostics zip to `dest`; returns where and how big. */
  diagnosticsSave(dest: string): Promise<DiagnosticsSaved>;
  bindReport(): Promise<BindReport>;

  sessionStart(opts: StartOpts): Promise<SessionState>;
  sessionStop(): Promise<void>;
  /** The running session as the backend sees it (a window opened mid-call hydrates from it). */
  sessionState(): Promise<SessionState>;
  /** Microphone on/off during a recording (the recording and the system audio keep going). */
  sessionSetMic(on: boolean): Promise<SessionState>;
  /** Microphone mode during a recording: on, off or auto (only while the call app holds the microphone). */
  sessionSetMicMode(mode: MicMode): Promise<SessionState>;
  /** Live transcript feed for the call page while recording. Returns an unsubscribe fn. */
  onLiveLine(cb: (line: LiveLine) => void): () => void;
}

/** `engine://needed`: a real call cannot start; what the prompt should offer. */
export type EngineNeeded = { engine: string; kind: 'local' | 'cloud' | 'none'; size_mb: number; /** this engine's download is already running: show its progress, never «download the model». */ downloading?: boolean };

export function detectOs(): Os {
  const ua = typeof navigator === 'undefined' ? '' : navigator.userAgent;
  return /Windows/i.test(ua) ? 'windows' : /Linux/i.test(ua) && !/Android/i.test(ua) ? 'linux' : 'macos';
}
