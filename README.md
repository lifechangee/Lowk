<p align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/design/logo/final/lowk-lockup-dark.svg"><img src="docs/design/logo/final/lowk-lockup-light.svg" alt="Lowk" width="300"></picture></p>

<p align="center"><b>A quiet meeting copilot: live transcription, a private notes vault, and AI answers on a hotkey.</b></p>

<p align="center"><a href="README.ru.md">Русская версия</a> · <a href="docs/user-guide/en.md">User guide</a> · <a href="CONTRIBUTING.md">Contributing</a> · <a href="SECURITY.md">Security</a></p>

## What Lowk is

Lowk is an open-source (AGPL-3.0-or-later) desktop copilot for calls and interviews, for macOS and Windows.

- **Live transcription** of your microphone ("Me") and of the call app you pick ("System"), local by default (Nemotron streaming, with a Whisper pass that corrects finished phrases). Cloud engines (Deepgram, Soniox) are optional.
- **Scenarios.** Every call starts as *I'm listening*, *I need help* or *I'm running the meeting*; the scenario decides which tools and which post-call result you get.
- **Stealth overlay** with subtitles and answers, excluded from screen sharing where the OS allows it (a setting can make it visible on recordings). It is resizable, exists only during a call, and has a tray / menu-bar icon outside calls.
- **AI answers on a hotkey**, not automatically: one scrolling message with numbered `[n]` citations that match the source chips, copy and cancel while it streams, "Complement" for what you already said, a mark that follows you while you read aloud, and a live coding style that follows the code you type. Cloud: DeepSeek through OpenRouter or DeepSeek directly (bring your own key). Local: Ollama or LM Studio.
- **A Markdown vault** (Obsidian-compatible): folders, calls as `.md` files, documents, hybrid search, post-call result that fits the scenario (summary, question review, meeting outcome), readable transcript text, marked moments, screenshots saved to the call, rename and move, trash with restore.
- English and Russian interface, no telemetry.

<p align="center"><img src="docs/images/en-home.png" alt="Library home" width="49%"> <img src="docs/images/en-folder-docs.png" alt="Folder documents tab" width="49%"></p>
<p align="center"><img src="docs/images/en-call-transcript.png" alt="Call page" width="49%"> <img src="docs/images/en-search.png" alt="Search" width="49%"></p>
<p align="center"><sub>Main window. Captured from the UI running on a mock backend with sample data (the repo's visual test suite), not from real recordings.</sub></p>

## Install

Download the latest build from [Releases](https://github.com/lifechangee/Lowk/releases).

**Requirements:** macOS 14.4 or newer on Apple Silicon, or Windows 11 (x64). Windows 10 works with whole-system audio only (no per-app capture). About 3 GB of free disk space for the local speech models, which are downloaded on first run.

**macOS**
1. Open `Lowk-<version>.dmg` and drag Lowk to Applications.
2. Lowk is not notarized, so the first launch is blocked. Click *Done* on the dialog, open **System Settings > Privacy & Security**, scroll down to the message about Lowk and click **Open Anyway**.
3. If that button does not appear, run `xattr -dr com.apple.quarantine /Applications/Lowk.app` in Terminal and open the app again.

**Windows**
1. Run `Lowk-<version>-setup.exe` (NSIS installer).
2. SmartScreen shows "Windows protected your PC": click **More info**, then **Run anyway**. The installer is not code-signed yet.

**First run.** A short setup walks through the interface language, a notice about recording laws (you confirm it once), the audio source, system permissions (macOS: microphone, system audio, screen recording, input monitoring, accessibility, with live status and buttons that open the right System Settings pane), the speech engine and model download, optional API keys (OpenRouter for answers, Deepgram or Soniox for cloud transcription; both can be skipped), the notes folder and hotkeys. Every step can be revisited later in Settings, and an interrupted setup resumes where it stopped. More in the [user guide](docs/user-guide/en.md).

## Status: pre-alpha

| Area | State |
|---|---|
| macOS (Apple Silicon, macOS 14.4+) | Primary target. Live transcription, overlay, hotkeys, vault and AI hints work and have been tested by hand on a MacBook Air M4. Rough edges are expected. |
| Windows 10/11 | Release builds exist but are **experimental**: see [docs/release.md](docs/release.md). Tested on Windows 11. |
| Documents, search, summary, Ask with context | Implemented. Documents (PDF, DOCX, PPTX, XLSX, CSV, TXT, MD, images with OCR), hybrid search, summary, folder instructions, pinned documents, and AI answers that use folder context with source chips under the answer. Known limits: the embedding-model comparison and timing on Windows are unfinished. |
| Builds | Unsigned or self-signed, not notarized; test builds come from GitHub Actions ([docs/release.md](docs/release.md)) or build from source. Updates: the app checks GitHub once a day and can be switched off in Settings. |

**Known limitations:** unsigned installers (see above); Windows 10 captures whole-system audio only; the overlay hides from common screen-share paths but this is not guaranteed; no speaker diarization; vault files are not encrypted.

Not implemented yet (see the [roadmap](docs/ROADMAP.md)): speaker diarization, slide capture, virtual camera, vault encryption, sync, process disguise.

## Privacy

Lowk has no telemetry and no account. On its own it contacts only GitHub, for a daily update check that you can switch off, and the services you set up yourself. To an AI service it also sends test requests and connection warm-ups that carry nothing from your calls or documents: at launch, after you save a key or change the model, and during a call. The table lists every case where your data leaves the computer.

**Stays on your computer by default:** audio, transcripts, call and document files (plain Markdown in `~/Documents/Lowk`, or a folder or Obsidian vault you choose), the search index, and local speech models. Audio is not saved unless you turn that on.

**Leaves your computer only when you use a cloud feature:**

| Feature | Sent to | When |
|---|---|---|
| AI answer | The AI service you chose: OpenRouter or DeepSeek (your key), or your own server address | When you press the answer hotkey or send a typed question: this call's conversation so far and the new transcript text, your question, folder instructions, pinned and relevant excerpts from documents and earlier calls in the folder, optionally a screenshot. With "Prepare the AI in advance" on (the default), also every couple of minutes during a call: the new transcript text, together with what this call has already sent |
| Tidy up folder instructions | The same AI service | When you press **Tidy up** on the Instructions tab (not for local-only folders): your notes |
| Summary, question review, meeting outcome, readable text | The same AI service | When you start it on a finished call |
| Cloud transcription | Deepgram or Soniox (your key) | Live sound, only if you select a cloud engine. The saved audio of a finished call goes to Deepgram only with **Re-transcribe with Deepgram** on (off by default): when you start re-transcription, or by itself if re-transcription after recording is set |
| Cloud embeddings | The embedding provider | Only if you set embeddings to cloud (default is local): the text of documents and calls, in the background, and your search and answer queries. Local-only folders are not sent |
| Model downloads | Model hosts | When you install local speech or search models |
| Update check | GitHub | Daily, can be disabled |

Folders marked **local only** never use any cloud model (answers, summaries, embeddings); they use a local LLM if you connected one, otherwise those buttons are disabled. API keys are stored in the OS keychain. Vault encryption is planned, not implemented: files are plain Markdown.

## Responsible use

Recording or transcribing a conversation may require the consent of other participants, depending on where you and they are. Following those laws and your employer's or school's rules is your responsibility. The stealth overlay hides Lowk from many screen-share paths but is not a guarantee. See the [user guide](docs/user-guide/en.md#stealth-limits).

## Build

Requirements: Rust (version pinned in `rust-toolchain.toml`), Node 22 and pnpm 10, [`just`](https://github.com/casey/just), the Tauri CLI (`cargo install tauri-cli --version "^2" --locked`), `cargo-deny`. macOS: Xcode command line tools and CMake (for the speech worker). Windows: MSVC build tools and WebView2.

```sh
just setup      # frontend dependencies
just dev        # Tauri + Vite with hot reload
just build      # bundled Lowk.app (macOS), includes the speech worker
just bindings   # regenerate ui/src/lib/ipc/bindings.ts from Rust types
just ci         # fmt, clippy, dependency rules, licenses, tests, UI checks, first-load size budget, cross-target lint
```

Build output: on macOS the Cargo target directory is `target.noindex` and `target` is a symlink to it (created by `tools/mark-no-index.sh`), so Spotlight never indexes built apps; the bundle is at `target/release/bundle/macos/Lowk.app`. To clean, empty `target.noindex`; do not delete the `target` symlink. After a Playwright update run `pnpm --dir ui exec playwright install chromium webkit`.

Layout: `crates/` (Rust crates, `lowk-types` at the bottom), `ui/` (Svelte 5 + Vite), `workers/` (speech worker), `tools/`, `docs/`. Architecture: [docs/architecture.md](docs/architecture.md); testing: [docs/testing.md](docs/testing.md).

## Roadmap

Available now: scenarios, live transcription and overlay, AI answers with citations, live coding, marked moments and screenshots, documents, search, post-call results, library management. Next: a post-call result screen after Stop, faster answers, a Windows build from current main. Later: diarization, slide capture, virtual camera, encryption, sync, per-app audio capture on Windows 10. Details: [docs/ROADMAP.md](docs/ROADMAP.md).

## License and contributing

AGPL-3.0-or-later. See [LICENSE](LICENSE) and [NOTICE](NOTICE). Contributions need a DCO sign-off (`git commit -s`); see [CONTRIBUTING.md](CONTRIBUTING.md). Report vulnerabilities as described in [SECURITY.md](SECURITY.md).
