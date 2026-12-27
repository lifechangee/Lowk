# Lowk architecture

A short overview of how Lowk is put together. Vocabulary: **Me** = microphone stream, **System** = captured app/system audio stream, **Call** = one recording stored as one `.md` file, **Vault** = the user's folder of Markdown.

## Shell and frontend

- Tauri 2 (Rust core + system WebView) with two permanent windows: `overlay` (stealth, created at startup, never destroyed) and `main` (normal window).
- Frontend: Svelte 5 + Vite + TypeScript, plain CSS with design tokens, RU/EN i18n. Two HTML entries (overlay, main) share `ui/src/lib`. Rarely used main-window screens (settings, call page and so on) are lazy-loaded chunks (`ui/src/main/lazy.ts`); `pnpm size` (part of `just ci`) checks a gzip budget for everything the main entry loads on first start (`ui/scripts/check-main-size.mjs`). IPC types are generated from Rust (`just bindings` writes `ui/src/lib/ipc/bindings.ts`).
- Each window has its own capability file; the frontend has no permission to change window or stealth flags.

## Crates

`crates/lowk-types` is the contract at the bottom (ids, events, settings schema, error codes, traits). Feature crates depend on it, never on each other; wiring happens in `lowk-session` and `lowk-app`. `cargo xtask check-deps` enforces this (part of `just lint`), and `cargo-deny` enforces licenses.

| Crate | Responsibility |
|---|---|
| `lowk-types` | Types that cross a crate or IPC boundary, settings schema, trait definitions |
| `lowk-platform` | Hardware probe, permissions, OS keychain, app directories, locale |
| `lowk-audio` | Per-OS capture (Core Audio process taps on macOS, WASAPI loopback on Windows), rings, resampling, echo cancellation |
| `lowk-stt` | Speech engine trait, VAD, post-processing, sidecar host, model manifests |
| `lowk-store` | Vault, `.md` codecs, live-call journal, `settings.toml`, prompt templates |
| `lowk-index` | SQLite index (FTS5 over stemmed RU+EN text, vectors), hybrid search, retrieval |
| `lowk-ingest` | PDF, DOCX, PPTX, XLSX, CSV, TXT, MD and images (OCR) to Markdown |
| `lowk-capture` | Screenshots (display or area) and region grabs |
| `lowk-llm` | OpenAI-compatible streaming client (OpenRouter, DeepSeek directly, local servers), provider profiles, append-only chat ledger, prompts, summaries; one structured timing record per request |
| `lowk-stealth` | Window policy, capture exclusion, overlay mode machine, adaptive tone, panic hide |
| `lowk-input` | Bind model and hotkey, hold-key and mouse-button backends |
| `lowk-session` | Session state machine, scenarios (listen / assist / run), event bus, transcript buffer, Ask flow, "My answer" state, Q&A links |
| `lowk-app` | The Tauri shell: windows, capabilities, command and event glue, tray / menu-bar icon, updater, one `ask timing` log line per answer (sizes and timings only, no text) |

Out-of-process engines live in `workers/`: `lowk-stt-worker` (local speech recognition) and `lowk-embed-worker` (local embeddings). They speak a small stdio protocol (JSON control lines, binary PCM frames), so a crash or hang in native inference cannot take the app down. Models are never part of the installer; they are downloaded on demand and checked against pinned SHA-256 sums.

## Data flow

```
 audio threads (Core Audio / WASAPI)  ->  ring buffer  ->  per-stream worker: resample to 16 kHz, echo cancel on Me
   -> per-stream STT (local sidecar or cloud socket)  ->  Partial / Final events
   -> lowk-session event bus  ->  transcript buffer, call writer (journal + atomic .md), UI emitter (overlay + main)
 hotkey / mouse (lowk-input thread)  ->  bind event  ->  session / overlay
 Ask: transcript since the last answer + folder instructions + retrieved chunks (+ screenshot) -> lowk-llm -> streamed answer
```

The scenario chosen at call start (`listen`, `assist`, `run`) lives in the session; `scenario:` is saved in the call front matter and passed to the summary as its kind hint, and it selects the answer template ("My answer" is collected only in Assist).

Rules: real-time callbacks only copy into rings (no allocation, no locks); all window-affecting native calls run on the main thread; the bus carries low-rate events only; a lagging subscriber resyncs from a session snapshot.

## Storage

- The vault of `.md` files is the source of truth (Obsidian-compatible: frontmatter, speaker lines, callouts). `.lowk/index.db` is a rebuildable cache.
- Live calls are journaled to JSONL (finals are appended at once, with a sync at most every ~2 s and a heartbeat that keeps the real length through silence) and materialized to `.md` atomically, so a crash loses at most a few seconds; a call finished after a crash is announced once on the next start. New call file names use local time.
- Settings are `settings.toml` in the app data directory (macOS `~/Library/Application Support/Lowk`, Windows `%APPDATA%\Lowk`), with defaults for every key and schema migration. Large data (models, engines, logs) lives in the data root: on Windows `%LOCALAPPDATA%\Lowk` (an existing pointer in `data-root.txt` is kept; if its folder has vanished the app uses the default meanwhile and warns in Settings → Storage); on macOS the app data directory (`crates/lowk-platform/src/dirs.rs`). Network access honours a system or manual proxy (`lowk-platform`, Settings, Network).

## Platform backends

| | macOS 14.4+ (Apple Silicon) | Windows 10 2004+ / 11 |
|---|---|---|
| System audio | Core Audio process tap | WASAPI process loopback |
| Capture exclusion | `NSWindow.sharingType = .none` | `WDA_EXCLUDEFROMCAPTURE` |
| Overlay window | non-activating `NSPanel`, screen-saver level, all spaces | topmost tool window, no-activate |
| Plain hotkeys | global shortcut (no permission) | global shortcut |
| Hold keys, mouse buttons | `CGEventTap` (Input Monitoring) | low-level keyboard and mouse hooks |
| OCR | Apple Vision | Windows OCR |

## Security and privacy model

- No telemetry and no account. Without a click, Lowk contacts only GitHub (daily update check, switchable off) and the services the user set up: the AI provider probe and connection warm-up (no call data), pre-send during calls (on by default), and, when enabled, re-transcription after recording and background cloud embedding.
- API keys live in the OS keychain only: never in settings files, the vault, logs or the WebView, and never returned to JavaScript.
- Cloud features (answers, summaries, readable text, cloud transcription, cloud embeddings) send data when you use them or have them switched on. Folders marked local-only never reach a cloud model.
- Stealth is fail-closed: apply the exclusion flags, read them back, and only then show the overlay; on a mismatch the overlay hides. It reduces visibility in many screen-share paths but is not a guarantee; see the user guide.
- One owner of what is on screen (`lowk-app/visibility.rs`): everything else only changes the `Want` (call phase, setting, hand hide, panic), and one reconcile on the main thread shows and hides the overlay and the pill.
- Demo and fake data exist only behind the `qa` cargo feature, which cannot compile in release builds (a `compile_error!` plus a CI guard).

## Testing

See [testing.md](testing.md). Licensing: the project is AGPL-3.0-or-later; dependency licenses are checked by `cargo-deny` and a frontend license check in CI.

## Design notes

Invariants and OS limits that shape the code.

### lowk-types

- The local UTC offset is measured once at the start of `main`, before any thread exists (macOS and Linux only report it correctly while the process is single-threaded); later readers use the stored value (`clock.rs`).
- `langpolicy.rs` is included by the STT worker through `#[path]`, so the language policy cannot drift between the app and the worker.
- Text that is shortened or stored goes through `text.rs`, so a cut never splits a grapheme and a replacement character from a half-decoded token never reaches a call file.
- On Windows `canonicalize` returns verbatim `\\?\` paths that many tools reject; `paths.rs` strips them.

### lowk-platform

- Downloads (`download.rs`): a stream that delivers nothing for `stall` is abandoned and resumed from the last byte on disk; a `206` answer is accepted only when its `Content-Range` starts exactly at the bytes already on disk (a `200` answer to a resume request once appended the whole file to a partial one); one destination is downloaded by one installer at a time (two writers corrupt the `.part` file); the body is read on its own thread so a silent connection can be abandoned.
- Moving the data root (`migrate.rs`) is copy, verify, delete: old files are removed only after every file was copied and compared, so a failure or cancel leaves the previous location intact.
- The uninstall purge is generated from the same path list as the app's writes (`dirs.rs` `Layout`), so it cannot forget a location. The vault is never deleted; a default vault folder is removed only when empty.
- macOS system audio recording has no public status or request API. The verdict comes from a probe of the real tap: audio means granted, a failed tap means denied, digital silence means unknown (`perm/mod.rs`).
- Every child process goes through `process.rs`: on Windows each child needs `CREATE_NO_WINDOW`, otherwise a console window flashes. `tests/no_raw_command.rs` forbids `Command::new` elsewhere.
- Secrets (`secrets.rs`): a saved value is read back through the backend and a store that accepts a write but cannot return it fails the save; values never appear in logs, and `get` is Rust-only.
- Proxy order: manual override (Settings, Network), environment (`HTTP_PROXY`, `ALL_PROXY`, `NO_PROXY`), then OS settings. Loopback always bypasses the proxy; an invalid value is ignored so a typo cannot break all traffic. OS settings are re-read on every call, so toggling a VPN takes effect without a restart.

### lowk-capture

- The tone grid (12 x 8) maps cell (col, row) to the same fractional box of the overlay window, so the grab keeps that proportion: when the window hangs over a display edge only the visible part is captured, and off-screen cells repeat the nearest on-screen pixels (never black). The grid size must equal `lowk-stealth::tone::GRID_COLS/ROWS` (asserted in `lowk-app`).
- After the overlay moves or resizes, frames still in flight were rendered for the old geometry and have the right aspect, so only time tells them apart: frames are dropped for a short hold after every geometry change (`frames.rs`).
- ScreenCaptureKit is asked for a pixel size large enough that the answer is at least the output grid, without black bars (the bug that once made the bottom row 0.56 of the truth); the polled one-shot grab is the fallback of the continuous stream.
- macOS excludes every window of the process from capture through `sharingType`; on Windows the capture flips display affinity of the app's own windows for the grab and restores it afterwards.

### lowk-input

- Binds match by physical key (macOS kVK, Windows VK, W3C `code` names in `keys.rs`), never by the character the active layout prints. Hooks never log key content.
- A lost key-up (hook timeout, secure desktop, a focus change at the wrong moment) leaves a key "down" in the matcher; a stuck non-modifier key silences every modifier-only bind. Stuck keys are released after two consecutive looks (at once after a mode change) by comparing with the OS key state (`confirm_stale`). A regression test pins the case where one lost key-up stopped Ctrl/Option alone from ever firing.
- macOS: an event tap can stop delivering without notice (after sleep and wake, a session change, a slow callback). The tap thread drives its run loop in one-second slices so every slice is a health check (`health.rs`: pure recovery state machine over the `TapOs` trait); the time asleep is the difference of `mach_continuous_time` and `mach_absolute_time`. A panic in the health check is treated as a lost tap, and a panic never unwinds through the C frame.
- The run loop is retained twice: one reference for the tap thread, one for the stop closure, which releases it after joining.
- Windows: a low-level hook whose callback exceeds the OS timeout is dropped silently; every poll interval the tracked modifiers are compared with the OS state and the hooks are re-installed on a mismatch, only while nothing is held (a key event lost between unhook and install would be a lost key-up), every 30 s and rate-limited on request.
- The `ComboBackend` adapter lets the app shell register plain combos through Tauri without `lowk-input` depending on it; combos that need hold semantics go through the low-level hook.

### lowk-audio

- Real-time callbacks only copy into an SPSC ring (stack scratch, no allocation, no locks); one worker thread per stream (`audio-me`, `audio-sys`) resamples, re-frames to 20 ms and re-anchors frame times when they drift more than 30 ms. A frame can never end in the future and the sequence stays strictly increasing.
- macOS tap: the aggregate device is tap-only, without the output device as a sub-device. With the sub-device the process opened IO on the speakers whenever anything played, and macOS treated it as a play-and-record session while the mic was open; capture must never be a playback client. The tap is private and unmuted so capture never changes what the user hears.
- The rate the IOProc delivers is the aggregate device clock, not the tap format; trusting the tap format played everything at 2x speed when a Bluetooth headset switched profile. The supervisor restarts the mic when the device rate changes after start.
- The HAL lag (`deliver - capture`) is trusted only up to `MAX_HAL_LAG_NS`; a stale `host_time` (device start, aggregate re-clock) once pushed every frame to about 0.
- A Bluetooth default input is replaced by the built-in mic, so recording never forces the headset into the call profile.
- The supervisor rebuilds the tap on a default-output change, a rate change, a target process-set change, and through a silent-tap watchdog (at least 2 s of exact zeros while the target is running output). A missing target is polled, never fatal. Our own helper processes (webview audio) stay excluded.
- macOS has no public API for the System Audio Recording permission. The probe plays a quiet tone and taps it: creating the tap makes macOS show the real prompt, non-silent samples mean granted, all-zero buffers mean denied.
- Windows: an app target uses process loopback on the root of the app's process tree (walk parents while the executable name matches); the whole system uses process loopback excluding our own PID (Windows 11 / Win10 20348+), older systems use endpoint loopback. Loopback delivers nothing while the app is silent, so the capture loop zero-fills loopback streams by the wall clock, 100 ms behind it so that a late packet is not counted twice; microphones are never filled. Every wake-up reads all waiting packets, and a microphone left on "default" is reopened when the Windows default changes.
- Whether a call app holds the microphone is read from Core Audio process objects (macOS) or WASAPI capture sessions (Windows); our own stream never counts, so it cannot keep itself open.

### lowk-stt

- The local engine runs as a sidecar worker process; a crashed or hung worker is restarted without touching the session, audio not yet turned into text (up to 120 s per stream) is sent again to the new worker and given up only if the worker stops at the same place twice; three restarts in ten minutes are allowed, and a missing instruction set or a model that never loads is not retried (it does not heal by restarting). The sidecar runs at low I/O priority so the correction worker never competes with live streams. A worker that has not finished when Stop's grace ends is killed and reported as `SttBacklog`, so the transcript says its end is missing. A token boundary inside a multi-byte letter never reaches the transcript as a replacement character.
- The in-repo worker fallback is compiled only with `debug_assertions` and can be turned off with `LOWK_NO_DEV_WORKER=1` (QA proves the bundled lookup that way). Dev API keys are honoured only in debug builds or with `LOWK_DEV_KEYS=1`.
- Whisper correction (`corrector.rs`) never blocks the live stream: jobs are skipped when the queue is full, and a corrected text replaces the live one only when it is not damaged (letters outside the call's languages, empty or truncated text); otherwise the live text stays.
- Re-transcription cuts audio with an energy VAD (regions bridged over short pauses, packed up to about 22 s and never beyond Whisper's 30 s window) and returns pieces the caller merges into a new transcript revision. A local-only folder refuses a manual cloud run; the automatic run after a recording uses the local engine instead. API keys travel only in the `Authorization` header and are never logged or put in an error.

### lowk-index

- The index is a rebuildable projection of the vault: it never reads the vault, the app feeds it `IndexItem`s. An unknown (newer or corrupt) schema is dropped and rebuilt.
- Local-only policy: chunks of folders with `allow_cloud = false` are never embedded by a cloud embedder, and retrieval for such a folder never sends its query to one. The embedder id is stored with every vector; a change drops the vectors and re-embeds in the background while full-text search keeps working.
- Chunks never cross a `lowk-image` / `lowk-qa` callout (those become their own chunks). The current call is excluded from retrieval (it is the live delta), and `qa` chunks are down-weighted.
- The local embedder runs `llama-server --embedding` on a free loopback port and never goes through a proxy; its stderr tail goes to the log, never into the error shown to the user. Loading the model from a cold disk can take long, so the readiness wait is generous.

### lowk-ingest

- No silent fallbacks: a file either converts or fails with a typed `AppError`; findings that do not fail the file are warnings (`PagesSkipped`, `SheetTruncated`). Malformed input never panics: every converter runs behind `catch_unwind` as a last line of defence, and zip and XML readers are bounded.
- OCR is a trait: Apple Vision on macOS, `Windows.Media.Ocr` on Windows (engine per installed language pack), a stub in tests; elsewhere image and scanned inputs fail with a typed error instead of empty text. The Windows OCR path is verified by compilation only.
- Keynote has no open parser, so on macOS Keynote itself exports the deck; when it is missing or refuses, the file fails with `DocUnsupported` and an `export_to=pdf|pptx` hint, never an empty document. Password-protected OOXML files and legacy Office files are OLE containers and are rejected with a typed error.
- Text files: encoding is detected (UTF-8/16 BOM, valid UTF-8, otherwise a statistical guess so Russian windows-1251 / KOI8-R / cp866 files read correctly). Markdown text from documents is escaped so it cannot forge a page marker or smuggle HTML comments.
- Spreadsheets keep column names attached to rows so the chunker never separates data from its headers; row and column caps produce `SheetTruncated`.

### lowk-llm

- The client is an OpenAI-compatible streaming client (OpenRouter, Ollama, LM Studio, llama-server): a reader thread pumps the body into a channel, the calling thread parses SSE, enforces timeouts and polls `should_continue`; cancel drops the connection. Retries happen only before the first content token. A hard cap on one HTTP call is a safety net for threads stuck in a read.
- A 401 is a bad or missing key; a 403 is a network or region block ("Access denied by security policy"), so the key itself is fine, unless its message says the key limit is exceeded: that one, like a 402, means there is no money left. The fallback model is used on transient failures and on 400, 402 and 404.
- Prompt-cache friendliness: the chat ledger stores message bytes that go on the wire unchanged, so the prefix of request n+1 is byte-identical to request n. Templates, «Мой ответ» and the folder context live in the user turn, never in the system prompt, so switching templates never rewrites the prefix. The instruction repeated after every template sits last before the context because models obey the nearest instruction. When the ledger outgrows its budget the oldest exchanges are replaced by one summary; messages 0 and 1 are never compacted.
- Summaries: long notes are reduced level by level; headings invented by the model are accepted only when short, one line of plain words (a prompt-injected transcript cannot smuggle a section in); data cannot close the wrapper tags; pinned excerpts always survive as bullets.
- The OpenRouter provider pin (`provider.order`) is chosen by a latency probe and is a preference: requests allow fallbacks to another provider of the same model, and only the probe sends `allow_fallbacks: false`. The offline stub (`lowk-llm-stub`) and the mock server serve `just qa-bundle` only; nothing in the app constructs them.

### lowk-store

- Everything is plain files so the vault opens in Obsidian. Unknown frontmatter keys, unknown lines and block types are normalised (spacing) but preserved verbatim, never lost. Deleting never hard-deletes: files move to `.lowk/trash` together with the original and assets. A file name is made safe for every OS (Windows rules are the strictest), and the vault root has no `\\?\` prefix so it can be shown, revealed in Explorer and compared with plain paths.
- Re-transcription revisions are never deleted by Lowk: `restore` sets an old version back as a new revision, and the previous file is set aside as revision `cur` without overwriting an existing one.
- Audio files: the sample index of a file is the call time (`sample / 16000` seconds after the clock start); a file left by a crash has a header with size 0, so readers use the file length. A disk-full style error stops saving that stream, never the call.
- Journal replay skips a torn trailing line (crash mid-write); a journal without an `End` line is a crash or force quit and is finished on the next start; the on-disk `.md` written at the start is stale until materialised. External edits are detected by comparing the file with the last write.
- A recording in a folder must finish before the folder is moved or trashed (its writer holds files inside the directory). Importing a vault or folder never overwrites; ids are reassigned on a clash with different content.
- `settings.toml` lives in the app config dir, never in the vault; a corrupt file is backed up and the defaults are written; migrations add missing default binds without touching customised ones and are idempotent. An empty conversion result is refused: documents are never empty.

### lowk-session

- A forgotten recording ends itself: while the captured app is lost (`SessionState.audio_lost`) and neither stream produces transcript text for `audio.stop_after_lost_min` minutes (0 = never), the session does the normal stop and sets `auto_stop`, which keeps the main window from being raised and lets a window opened later say what happened.
- The session wires feature crates only. The bus publishes after the core lock is released and a slow consumer never blocks the producer (it resyncs from `Session::snapshot`); a subscriber must not block or call back into the session.
- Transcript lines keep the `seq` assigned when an utterance is first seen. A late partial cannot reopen a final; a same-revision final is stale, a strictly newer one revises. Every engine (and the demo feed) goes through one choke point that removes replacement characters and control characters. An Ask includes the utterance still being spoken, never waits for a final, and sends everything since the last successful Ask.
- Echo suppression drops System-stream words that match what the microphone just said (fuzzily for longer words), so the echo never reaches the transcript, the journal or «Мой ответ»; real double-talk survives, and a single word is never judged.
- Stopping a call is two phases: the `Stopping` phase hides the overlay at once, and the slow engine flush happens afterwards (a regression test pins the macOS case where the overlay hung 5-10 s after finishing). Screenshots queued during a call never leak into the next one. A half-spoken Me utterance is closed with a clean final when the mic is turned off.
- An Ask with nothing typed and nothing said since the last Ask still records its Q&A (the callout is never an empty question). A failed Ask forgets its link so a hint-less record never reaches the journal. Only the user's own finals count for «Мой ответ»; System speech never closes a link.
- Background correction (second engine) is for local engines only and never required; a correction that takes seconds must not delay the Ask.

### lowk-stealth

- Fail closed: every window-affecting native call runs on the main thread (the guard marshals through the injected `MainThread`; the watchdog thread only decides and posts a verify job). Switching a window back to "hidden" must never leave a visible window that is not excluded. A window that cannot be excluded is hidden. The machine lock is never held across native calls.
- The crate takes `raw-window-handle` handles, never `tauri::Window`. The handle is dereferenced only on the main thread, where windows are permanent (the overlay is never destroyed).
- Interaction modes are separate from stealth: stealth flags never depend on the mode, and a mode flip (including `Moving`) never hides, re-shows or re-orders the window. Losing focus never ends interactive mode (an old blur exit switched it off silently when Windows moved the foreground and the binds stopped working); it stays on until the user toggles it or presses Escape. Hold-Ctrl click-through takes mouse events only: it never becomes key and never activates the app below.
- macOS: the panel is swapped at runtime to an `NSPanel` subclass (`LowkPanel`) so `.nonactivatingPanel` can be set; the activation-prevention SPI is used for that runtime conversion only. A regression test exercises the SPI dispatch against an NSObject double because the style-mask readback alone cannot test it.
- Windows: `WDA_EXCLUDEFROMCAPTURE` is the only accepted affinity (`WDA_MONITOR`, which shows a black window, reads as the opposite of the request and the guard errors, never a fallback). Topmost is re-asserted on foreground changes because other topmost windows (a Zoom toolbar) reorder. A layered window stays invisible until its attributes are set.
- The adaptive-scrim tone sampler uses a continuous capture stream and follows the overlay; only on stream failure or without support does it poll every `tone::POLL_MS`, and it excludes our own windows. While a sentinel is shown the overlay UI paints magenta (`r>170, b>170, g<100`) for the capture self-test.

### lowk-app

- Boot order matters: the local UTC offset is measured while the process is still single-threaded (macOS and Linux refuse later); the data root is decided first thing in `run()` (a migration of existing models runs on a background thread and the old place stays the root until it finishes); the previous run's log is kept next to the new one because a bug report needs both. A panic hook writes the message and backtrace to `lowk.log`, since a bundle has no terminal.
- Fail closed at startup: no stealth object means the overlay can never be shown. The tray is optional (the app must start without it). The updater plugin exists only with a real signing key; without one the app never contacts the update server. The QA control channel and the scripted demo exist only behind the `qa` feature or a debug build with `LOWK_DEMO=1` (`demo_allowed()`); a shipped build never fakes a call.
- Engine choice: a stored engine id that is not a registered engine means auto, never nothing (otherwise every call silently had no engine). The recommended local engine is warmed shortly after launch at background priority so the first Record starts in under a second instead of up to about 15 s. An install shows one progress figure for everything it downloads (live model, VAD and, with the corrector, Whisper), cumulative and never going down.
- Event delivery: the UI emitter sends each event in one call (a past bug looped `emit_to` over targets and delivered to every listener once per call); the latest unsent partial per utterance is held under a lock so a stale partial can never overtake the final of the same utterance; `overlay://*` never reaches the main window.
- While the overlay is hidden by hand, every bind except show, record and mark moment is released, so other apps get those keys back. "Visible to others" is switched off after each call and at start-up.
- Bind actions run on one thread; a blocked dispatch stalls every following bind, so slow ones are logged by name. The Ctrl hold must last long enough before the overlay turns clickable (a Ctrl+C is not a hold). A selection nobody finishes closes itself. The area-selection window eats key-ups, so ending it releases any modifier hold. The area window uses physical pixels on Windows (a logical size would use the DPI of the monitor the window was on before) and the system cursor stays a plain arrow because any shape change is composited into screen shares.
- Diagnostics export holds what a bug report needs and nothing personal: logs, versions, OS and hardware, with the home directory and absolute paths in settings replaced, key-like strings scrubbed and the vault never read. The zip is written through a temp file so a failure never leaves a half-written archive.
- Windows: `explorer.exe /select,"..."` is passed as one raw argument so Cyrillic and spaces survive. Relaunch after granting a macOS permission waits for the old process to exit (the single-instance guard would otherwise hand off to the dying one).

### UI

- First paint never waits for the backend: the overlay starts from the last known look (a stored snapshot, best effort) and the bridge fills in; the very first adaptive-scrim grid paint does not fade in from the global tone. Rarely used main-window screens are lazy chunks; a loading state shows only after 150 ms so fast loads never flash a spinner.
- Overlay events: a repeated `start` for the request already streaming must not wipe the text; a correction of an older utterance never replaces the line being spoken now; a newer utterance of the same stream closes the earlier unfinished one (its final may never come). Listener setup is idempotent (HMR or remount must not stack a second set). Answer text goes through a small bold splitter and never through `{@html}`.
- WebKit on macOS turns Ctrl+click into a context menu and dispatches no `click`; during the Ctrl hold the overlay fires the click itself and never shows the menu. On Windows the mouse side buttons must not navigate history (WebView2 does that by default). A drag of a few pixels on the pill is a drag and does not start a recording.
- The overlay panel is as tall as its content. The UI measures, the backend moves the panel once per change (`overlay_fit`) and answers with the layout; the panel's own CSS transition does the visible movement, so the window itself never animates. The window is twice as tall as the display and stays where it is; the page places the panel at `inset` from the window's edge. Clicks beside the panel pass through: on Windows the window's region (`SetWindowRgn`) follows the panel, on macOS `ignoresMouseEvents` follows the cursor. The reason: a window that moves its top edge shows one old frame in the wrong place. A drop across the middle of the screen changes only `inset`.
- Live coding: while an answer of the `livecode` template is on screen, `lowk-input` passes typed keys to `follow_code.rs`, which matches them against the answer's lines in memory and emits only the line index (`overlay://code-line`). Keys never cross IPC, are never logged or stored, and are dropped while the overlay is hidden or typed into.
- The overlay never uses native popups; the main window's `Select` is a styled native select. The area-selection window draws its own crosshair because the OS cursor stays a plain arrow (any shape change is composited into screen shares).
- Sources are `app:<id>` or `system`; ids are bundle ids (macOS) or exe names (Windows) and are never typed by the user. A new recording uses an explicit choice in the popover, else the whole system, never a remembered app. Install progress is tracked monotonically (bytes over every file of the set, total known up front); a download that is already running is shown, never offered again.
- Search states "keyword only" out loud when the semantic half is off, missing or still building; the question list of «Разбор вопросов» comes from the saved Q&A, never from the model; import never overwrites.
- If the editor chunk cannot load, a plain textarea takes over so editing never silently disappears. macOS reads Screen Recording, Input Monitoring and Accessibility once per process, so a grant made while Lowk runs applies only after a relaunch.

### Additional notes

- Moving the data root (`lowk-platform` `migrate.rs`) moves `models` and `engines` only; logs stay because the live log file is open and the files are tiny. The free-space check keeps 5 % head-room for file-system overhead.
- After a speech worker restart, utterance ids continue from a new range (`UTTERANCE_IDS_PER_WORKER_RUN` apart) so ids of the new run never collide with the old one.
- The UI dev harness (`DevStage`, `vite dev` outside Tauri) takes query parameters for deterministic screenshots: `bg=dark|light|color|live`, `t=0..90`, `lang=ru|en`, `mode=passive|interactive|moving`, `menu=1`, `view=pill` and `still=1`.
