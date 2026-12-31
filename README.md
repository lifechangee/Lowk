<p align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/design/logo/final/lowk-lockup-dark.svg"><img src="docs/design/logo/final/lowk-lockup-light.svg" alt="Lowk" width="300"></picture></p>

<p align="center">Lowk is a desktop app for calls: it writes down what is said and answers your questions with AI when you press a key.</p>

<p align="center"><a href="https://github.com/lifechangee/Lowk/releases/latest">Download</a> · <a href="docs/user-guide/en.md">User guide</a> · <a href="README.ru.md">Русская версия</a> · <a href="CHANGELOG.md">Changelog</a></p>

<p align="center"><a href="https://github.com/lifechangee/Lowk/releases/latest"><img src="https://img.shields.io/github/v/release/lifechangee/Lowk" alt="Latest release"></a> <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0--or--later-blue" alt="Licence: AGPL-3.0-or-later"></a> <img src="https://img.shields.io/badge/platforms-macOS%20%7C%20Windows-lightgrey" alt="Platforms: macOS and Windows"></p>

<p align="center"><img src="docs/images/en-overlay.png" alt="The Lowk overlay during a call: a question about why the margin dropped, and a short AI answer with two numbered sources from the user's files" width="90%"></p>

Lowk is for people who take part in lectures, interviews and work meetings. During a call, a small window on top of your screen (the overlay) shows subtitles for you and for the other side. When you need help, you press a key and the answer appears in the same window.

## How it works

1. Start a call and say what you are doing: listening, answering questions or leading a meeting.
2. Lowk writes down your microphone and the sound of the call.
3. Press ⌘↵ (Ctrl+Enter on Windows) to get an answer to what was just said.
4. Press Stop. The call is saved, and you can ask for a summary of it.

## Features

- Speech is recognised on your computer by default. Cloud recognition (Deepgram, Soniox) is optional.
- Answers can use your own documents and earlier calls, and show which ones they used.
- The overlay is hidden from screen sharing where the system allows it.
- While you read an answer aloud, Lowk marks where you are. In live coding it marks the next line.
- After a call you can get a summary, a review of the questions or the meeting outcome, depending on the call type.
- Calls and documents are plain Markdown files that also open in Obsidian.
- The interface is in English and Russian. There is no account and no telemetry.

<p align="center"><img src="docs/images/en-home.png" alt="Main window: recent calls and folders" width="49%"> <img src="docs/images/en-call-transcript.png" alt="Main window: the transcript of a call" width="49%"></p>

## Install

macOS 14.4 or newer on Apple Silicon, or Windows 11 (x64).

For AI answers you need your own OpenRouter or DeepSeek key, or a local model in Ollama or LM Studio. Speech and search models take up to about 1.7 GB of disk space.

### macOS

1. Download `Lowk-<version>-macos-arm64.dmg` from [Releases](https://github.com/lifechangee/Lowk/releases/latest) and drag Lowk to Applications.
2. Apple has not checked Lowk, so the first launch is blocked. Click *Done*, open **System Settings > Privacy & Security**, scroll to the message about Lowk and click **Open Anyway**.
3. If there is no such button, run `xattr -dr com.apple.quarantine /Applications/Lowk.app` in Terminal and open Lowk again.

### Windows

1. Download `Lowk_<version>_x64-setup.exe` from [Releases](https://github.com/lifechangee/Lowk/releases/latest) and run it.
2. The installer is not code-signed, so Windows shows "Windows protected your PC". Click **More info**, then **Run anyway**.

## Privacy

Audio, transcripts and documents stay on your computer unless you use a cloud feature. Text or sound then goes to the service you chose, with your key. If you add a cloud AI key, the transcript also goes to that service every couple of minutes during a call, before you ask. You can turn this off. Lowk checks GitHub once a day for a new version, and you can turn that off. The full list of what is sent and when is in [docs/privacy.md](docs/privacy.md).

## Limitations

- Lowk is early software (0.1.x).
- Invisibility to screen sharing is not guaranteed, so test it with your own meeting app. See [stealth limits](docs/user-guide/en.md#stealth-limits).
- You are responsible for getting consent to record and for following the rules of your country, employer or school.
- Lowk does not tell the other speakers apart.
- Your notes are not encrypted.
- On Windows 10 Lowk records the whole system sound, not a single app.

## Build from source

You need Rust, Node 22, pnpm 10, `just`, the Tauri CLI and [a few other tools](CONTRIBUTING.md#dev-setup).

```sh
just setup   # install frontend dependencies
just dev     # run with hot reload
just build   # build Lowk.app (macOS)
```

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md), the [roadmap](docs/ROADMAP.md) and, for security problems, [SECURITY.md](SECURITY.md).

## License

AGPL-3.0-or-later. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
