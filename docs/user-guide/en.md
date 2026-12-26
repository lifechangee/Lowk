# Lowk user guide

[Русская версия](ru.md) · [Back to README](../../README.md)

Lowk is **pre-alpha**. This guide describes what is built on macOS. Windows release builds are experimental ([docs/release.md](../release.md)). Anything marked "planned" does not exist yet.

## Contents

1. [Install and the unsigned-app warning](#install)
2. [Permissions and why each is needed](#permissions)
3. [Your first call](#first-call)
4. [Scenarios](#scenarios)
5. [Overlay and answers](#overlay-and-answers)
6. [Hotkeys, including hold keys](#hotkeys)
7. [Languages](#languages)
8. [Folders, documents, search, results](#vault)
9. [Local-only folders](#local-only)
10. [Stealth limits](#stealth-limits)
11. [Recording consent: your responsibility](#consent)

## Install

Test builds (macOS `.dmg`/`.app.zip`, and experimental Windows installers) are produced by GitHub Actions: see [docs/release.md](../release.md), which also describes the Windows SmartScreen warning. Otherwise build the app yourself (`just build`, see the [README](../../README.md)); it produces `target/release/bundle/macos/Lowk.app`. Copy it to Applications. Requirements: Apple Silicon, macOS 14 or newer.

Lowk is not notarized by Apple (it is signed ad hoc or with a self-signed certificate). The first launch will be blocked by Gatekeeper:

1. Double-click `Lowk.app`. macOS says it cannot verify the app. Close the dialog.
2. Open System Settings, Privacy & Security, scroll to the message about Lowk and click **Open Anyway**, then confirm. (Alternatively right-click the app, choose Open, then Open.)

A rebuilt app can look "new" to macOS, which may reset the permissions below. Re-grant them if transcription or hotkeys stop working after an update.

Keys and data: your OpenRouter, DeepSeek or cloud-transcription key is stored in the macOS Keychain. Your vault is plain Markdown in `~/Documents/Lowk` unless you choose another folder (an Obsidian vault works).

## Permissions

The onboarding asks for everything up front, with a skip button. You can grant or change each later in Settings, Permissions, and in System Settings, Privacy & Security.

| Permission | Why | If you refuse |
|---|---|---|
| Microphone | Transcribe your own voice (labelled "Me") | No "Me" lines |
| System audio | Transcribe the call app you choose (labelled "System") | No other-side transcript |
| Screen recording | Screenshots you request, and the overlay adapting its colors to what is behind it. Lowk's own windows are excluded from the capture | No screenshots, no adaptive overlay |
| Input monitoring | Hold keys (hold ⌥ to move, hold ⌃ for mouse) and mouse side buttons as hotkeys. Lowk looks only at the keys you bound. The one exception is live coding: while such an answer is on screen, typed keys are compared in memory with its code lines. Typing is never saved, logged or sent | Hold keys do not work; ⌥ move falls back to a press-to-start, press-to-stop toggle |
| Accessibility (optional) | Only to swallow a bound mouse button so the browser does not also get "Back" | Bound mouse buttons are still seen but also reach other apps |

If macOS keeps asking again, remove Lowk from the list in System Settings and add it back, then restart Lowk.

## First call

1. Launch Lowk and finish the onboarding. Pick the default audio source (a specific call app is best, so a YouTube tab does not leak in) and your call languages.
2. Local speech models are downloaded on demand. Install them from the prompt Lowk shows; there is a progress bar, cancel and resume. Without models Lowk cannot transcribe locally and tells you so; it does not fake output.
3. For AI answers, open Settings, Providers and paste your OpenRouter or DeepSeek key (or connect Ollama or LM Studio). Without a provider the answer hotkey shows a notice instead of an answer.
4. Click **New call** (or press ⌘⇧R), choose a scenario (see [Scenarios](#scenarios)), a folder and the audio source, and start. The overlay appears on your main display with live subtitles: "Me" and "System".
5. When a question comes up, press ⌘↵. The text so far (including the unfinished sentence) is sent at once and the answer streams into the overlay. ⌘⇧↵ asks the model to add to what you already said.
6. Stop the recording. The call is saved as a Markdown file in its folder; the file name uses your local time. The result on the call page depends on the scenario: **Summary** (key points, decisions and tasks), **Question review** or **Meeting summary**. If the app closed because of a crash, the call is recovered from its journal and the next launch tells you once and offers to open it.

By default only text is stored. Saving audio is a per-call toggle and is off by default.

Behind a VPN or proxy: Settings, Network lets Lowk use the system proxy or a manual `http://` / `socks5://` address for answers, summaries, speech recognition, model downloads and updates, with a connection check; local servers always connect directly.

## Scenarios

**New call** first asks what you are doing: **I’m listening** (lecture, webinar), **I need help** (interview, exam: you are asked questions) or **I’m leading a meeting** (standup, 1:1: you own the outcome). A call started with a hotkey or the pill takes the scenario of the previous call (“I need help” the first time): its answers and its result after the call follow that scenario. The chosen scenario is saved in the call file and decides the answer template and the post-call result.

| Scenario | During the call | After the call |
|---|---|---|
| I’m listening | **Mark moment** (⌘⇧B) drops a marker in the recording; **What did I miss?** recaps only the last 5 minutes and does not move the normal Ask position | Summary; marked moments come first in it |
| I need help | Hints for the other side's questions; what you say is saved next to each question | A **Question review** tab replaces Summary: every question with its origin (other side, my speech, typed, screenshot), the AI hint and your answer from the recording, plus 3–5 main points |
| I’m leading a meeting | **Pin moment** saves the last minute of the conversation as a pinned item; unbound by default, assign it in Settings | A **Meeting summary** tab: decisions, tasks, open questions and pinned items; **Copy for chat** |

## Overlay and answers

- **The AI answer** is one scrolling message. Sources (grouped per document, pages merged) sit at its end. `[n]` markers in the text are clickable pills matching the numbered source chips. Copied and stored answers carry no markers.
- **Copy and cancel.** An answer has a Copy button and a "Copy answer" bind. While it streams you can cancel it with the button or the "Cancel answer" bind; the part already received stays and is marked. If an answer takes longer than 6 seconds the overlay says so and offers to cancel and ask again. Both binds are unbound by default.
- **Add to my answer.** ⌘⇧↵ asks the AI to add what you left out. It works with the current answer; if there is none, the overlay says so.
- **Reading aloud.** While you read an answer aloud, the sentences you have said dim and the next one is marked. After the second sentence a long answer shrinks to the part you are reading; **Whole answer** opens it again.
- **Live coding.** The **Live coding** style gives two or three sentences to say, then the solution in steps. As you type the code in your own editor, typed lines dim and the next one is marked. If the mark is in the wrong place, hold ⌃ and click the right line. Typed keys are compared on your computer only while that answer is on screen and are never saved or sent.
- **Size and place.** The window is as tall as its content: at the top of the screen it grows down, at the bottom it grows up. Drag the lower edge to set your own height; a double click on it returns the automatic one.
- **Hidden by hand.** After ⌘\ hides the overlay, only three hotkeys keep working: show the overlay, start or stop recording and mark a moment. The rest are free for other apps until it is shown again.
- **During a call only.** Outside a call there is no overlay and the show hotkey does nothing. Outside calls Lowk has a tray icon (Windows; hidden during calls) or a menu-bar icon (macOS) with Open Lowk and Quit.
- **Visibility on recordings.** By default the overlay is hidden from recording and screen sharing. The setting "Show the overlay in screen recordings" (General) and an optional "Overlay visibility for capture" bind make it visible; while it is, an amber **Visible to all** button shows in its header; hold ⌃ and click it to hide the overlay again. It turns off by itself after every call.

## Hotkeys

Defaults on macOS (Windows: Ctrl instead of ⌘, Alt instead of ⌥). All are changeable in Settings, Hotkeys, including mouse side buttons.

| Action | Default |
|---|---|
| Ask AI (the template chosen now; each call mode starts with its own) | ⌘↵ |
| Ask AI (template "Add to my answer") | ⌘⇧↵ |
| Screenshot (all displays) | ⌘⇧S |
| Screenshot of a region | ⌘⇧A |
| Interactive mode (typing in the overlay) | ⌘⇧I |
| Show or hide the overlay | ⌘\ |
| Start or stop recording | ⌘⇧R |
| Mark a moment | ⌘⇧B |
| Copy answer, cancel answer, pin moment, overlay visibility for capture, mic on/off and others | unbound, assign them in Settings |
| **Hold ⌥**: move the overlay | hold |
| **Hold ⌃**: mouse becomes active over the overlay | hold |

Hold keys:

So that typing shortcuts (Ctrl+C, Shift+Alt) do not trigger them, holds fire after a short delay: Settings, Hotkeys, "Delay for single keys" (immediately, 0.25, 0.5, 1, 1.5 or 2 s; default 0.25 s).

- **Hold ⌥.** The overlay snaps to the cursor and follows it while you hold, with no click and no cursor change; release to drop it. Works in any mode. Needs Input Monitoring; without it use the toggle fallback.
- **Hold ⌃.** While held, the mouse is active over the overlay (click buttons, pick a template, drag the header). Release and clicks pass through to the app below again, so the overlay never steals focus from your call.

You can bind other templates, including your own, to keys.

## Languages

The interface follows the system language (Russian or English) and can be switched in Settings. Separately, you choose the **call languages** (default Russian plus English, or your system language) in Settings and before each call. Recognition and the filter for stray characters are limited to the selected languages, and mixed speech ("what does EBITDA mean?") is supported. Only languages the engine supports are listed.

## Vault

The vault is a folder of Markdown files, openable in Obsidian as is: **Folder** (a project or client) contains **calls** (`.md`) and **documents**. System folders: Unsorted (calls without a folder) and Trash (deleted items are restored from here and kept until you empty it). **Delete folder** (the folder's ⋯ menu in the sidebar or on its page) asks for confirmation with the counts and moves the folder with all its calls and documents to the Trash; Restore there brings everything back, Empty trash removes it for good with the saved audio. A folder with a recording in progress cannot be deleted. **Move to trash** is also in the ⋯ menu of every call row, with Undo. Older files may still carry `tags:` in their front matter: Lowk keeps them untouched but no longer shows, writes or suggests tags.

Main window: one sidebar with New call, Home, Search, the folder tree, Unsorted, Trash and Settings. A folder has tabs **Calls / Documents / Instructions**; a call has **Transcript / Readable text / Summary (or Question review, Meeting summary) / Questions to AI / Screenshots / Sources** (in the "I need help" scenario there is no Questions to AI tab: Question review replaces it).

**Managing the library.** Calls, folders and documents can be renamed: click the title on the page or press F2, or use Rename in the list and sidebar menus; an empty name is refused. Renaming a call during recording shows at once and renames the file after Stop; a folder cannot be renamed while a recording is running in it. A document can be moved to another folder from its menu. Deleted documents are listed in Trash with Restore. When you create or edit a folder there is a Local only option. Leaving a document with unsaved edits asks whether to save, discard or stay.

**Readable text.** The Readable text tab (its label is currently shown in Russian in both interface languages) turns the transcript into continuous text on request: punctuation and paragraphs are added and filler words removed; nothing is summarised or translated. Long recordings are processed in parts with "part i of n" progress and a Stop button, one run per call. The result is saved in the call file under `## Readable text`; the raw transcript is untouched.

**Screenshots.** Screenshots are saved to the call at the moment of capture (an Ask uses the same file); the Screenshots tab shows thumbnails with a preview. The transcript stays in the languages chosen for the call. A short tour runs on first launch and can be repeated from Settings.

![Documents tab](../images/en-folder-docs.png)

Documents. Supported: PDF (text and scanned), DOCX, PPTX, XLSX, CSV, TXT, MD and images (OCR); Keynote is handled on macOS only (the bundle QA covered PDF, XLSX, DOCX, PPTX, CSV, MD and a scanned PDF). Drag files into the folder or use Add document. The original is kept next to a converted `.md`. If a file cannot be converted you see an error on it, never an empty document.

- **Pin** a document with the star to always include it in AI requests (up to a token budget shown in the UI).
- **Instructions** is a short text (about 500 tokens) always sent with requests for that folder.
- **Search** (⌘K, and a full results page): one line over calls, documents and screenshot text; filters by folder and date; a hit opens the call at the minute or the document at the page. Semantic search uses a local embedding model (about 310 MB, downloaded on demand). While it is missing or building, results say "keyword" mode.
- **Summary** (button after a call): the model works out what kind of recording it was and writes the sections that fit it: main points, decisions and tasks for a meeting; questions to you and your answers for an interview; topics, key ideas, terms, what was asked and what to learn for a lecture; just the gist for a broadcast or a casual talk. Empty sections are left out. Text in the folder's Instructions that asks for a structure overrides the automatic choice. It runs on a cloud model (DeepSeek via OpenRouter, or DeepSeek directly) with your key. The "I need help" scenario gets Question review instead, and "I’m leading a meeting" gets Meeting summary (see [Scenarios](#scenarios)).
- **Export and import** the whole vault or one folder as a zip. Import never overwrites.

![Search](../images/en-search.png)

**Ask uses your context.** When you press the answer hotkey, Lowk adds the folder's instructions, pinned documents, relevant chunks of its documents and relevant parts of earlier calls in the same folder (not the current call, which is sent as the live delta). The sources appear as chips under the answer in the overlay and on the call's Sources tab; click one to open it. Screenshots in this guide use sample data from the UI test suite.

Caveats: this is pre-alpha. The embedding-model comparison and Windows timing are unfinished.

## Local-only folders

Mark a folder **local only** and Lowk will never send its content to a cloud model: no answers, summaries or cloud embeddings. If you connected a local LLM (Settings, providers: a local base URL and model for Ollama or LM Studio) it is used instead; otherwise the cloud route is refused and those buttons are disabled with an explanation. The block is enforced in the backend for answers, summaries, retrieval and the cloud embedder. While a call is recording, Lowk also sends the transcript to the AI provider in parts every couple of minutes, even without a question, so the first answer comes faster (Settings, providers: "Prepare the AI in advance"). Switch it off to send text only when you ask. Local-only folders are never sent, with this switch on or off. A call in a local-only folder is transcribed by a speech model on this computer, even if a cloud transcription engine is selected. Without such a model the call does not start, and local only cannot be switched on for a folder (it can always be switched off).

## Stealth limits

The overlay is excluded from screen capture using OS window flags, and is hidden from the Dock, app switcher and tray. It does not appear in screenshots Lowk itself takes. Be aware:

- This relies on the sharing app respecting the OS flag. Many do; some capture paths (certain recording tools, capture cards, a phone filming the screen, remote-desktop or proxy setups, future OS changes) may still show it. **Test with your own meeting app and a second screen before you depend on it.**
- Lowk's process is visible in Activity Monitor or Task Manager. Hiding or disguising the process is not done (a rename and icon change is planned).
- The mouse cursor is visible on a shared screen. That is why moving the overlay uses a hold key and does not change the cursor.
- The main window is not stealth. Only the overlay is.
- Audio capture sounds nothing to the other side, but participants may be notified by the call platform that someone is recording, depending on its own rules.

## Consent

Recording or transcribing a call, and using an AI assistant during interviews or exams, may be regulated or forbidden by law, by your employer, a school or the meeting's rules. In many places all participants must consent. **You are responsible for knowing and following these rules.** The authors provide Lowk as is, without warranty, under AGPL-3.0-or-later, and are not liable for how you use it.

## Uninstall

On Windows, uninstall Lowk from Settings, Apps. The uninstaller keeps your settings, downloaded models and logs by default, so a reinstall picks up where you left off. To remove them too, tick **Also delete Lowk settings, downloaded models and logs** on the uninstall page (it is unchecked by default). That deletes `%APPDATA%\Lowk` and the saved API keys in Windows Credential Manager. Your vault (the notes in `Documents\Lowk` or the folder you chose) is never deleted.
