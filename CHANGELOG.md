# Changelog

All notable changes to Lowk are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.3]

### Added
- A new overlay: it is as tall as its content, grows down at the top of the screen and up at the bottom, shrinks smoothly when it is no longer needed, and no longer shows the model name above an answer.
- Reading aloud: the sentences you have said dim, the next one is marked, and a long answer shrinks to the part you are reading.
- Live coding: a new answer style with a few sentences to say and the solution in steps. The overlay marks the next line while you type the code in your editor. Typed keys are compared only on your computer, only while such an answer is on screen, and are never saved or sent. Any keyboard layout works.
- The overlay says that the microphone was not found or is not allowed, and the call goes on with the call's sound.
- When a cloud service has no money left, the overlay says so from the first refusal and names the service, for the transcript and for the AI answers. A rejected transcript key has its own line.
- Tables in answers: up to four columns are shown as a table, wider ones as short paragraphs.
- When a second display is unplugged, the overlay moves to the same corner of the remaining one and returns when the display is back.
- "Visible to all" in the overlay header while others can see it; hold Ctrl (⌃ on Mac) and click it to hide the overlay from them. It turns off by itself after every call.
- The folder's Instructions tab turns rough notes, typed or dictated in any order, into clear instructions for the AI with one button, which replaces "Insert example". Your original text can be restored.
- When saving a call hangs after Stop, a small window (hidden from screen sharing) says so, offers to restart Lowk and saves an unsaved document edit first. After the restart it says whether the call was recovered. The tray icon gets a dot, and the main window shows the same line with a Restart button.
- Lowk now says when the other side is not being recorded, and when settings cannot be saved or read.
- Pause and resume a recording with a hotkey. It has no default key: assign "Pause" in Settings, Hotkeys.

### Changed
- Privacy: the exported diagnostics file contains settings only from a fixed safe list, and no names of your apps, audio devices, documents or folders, and no proxy address.
- Privacy: when some settings cannot be read, Lowk falls back to private values for them, for example the AI on this computer and the microphone off.
- A problem no longer removes the answer you are reading: the old answer stays until the first word of the new one, and the problem gets its own line with one button.
- While the overlay is hidden by hand, only the hotkeys for showing it, recording and marking a moment work; the rest are free for other apps.
- The transparency slider works along its whole length, and text stays readable at any value. The same number now looks different: if you moved the slider before, check it in Settings, Appearance.
- A new call records the whole system unless you chose an app. A lecture starts with the microphone off unless its folder says otherwise.
- A recording started with a hotkey or the pill now uses the scenario of your last call ("I need help" the first time). Its answers and its result after the call follow that scenario.
- After Stop the main window no longer opens by itself.
- The "My answer" block and the scenario menu left the overlay. You choose the scenario when a call starts and can no longer switch it during the call. In "I need help", what you say is still saved next to each question.
- General questions (a term, a theory, common practice) are answered from general knowledge; facts about your own project still come only from your files. A folder instruction that says "only the documents" is respected.
- An answer that cites none of your files says so beside the text, and remarks about missing materials no longer appear inside an answer you may be reading aloud.
- Settings: "Make default" for answer templates is gone, it had no effect on calls. The ask key uses the template selected now, and each call mode starts with its own.
- DeepSeek direct: old or unsupported model names are replaced with `deepseek-flash`. Each AI provider now keeps its own model names when you switch.
- The pulsing record dot uses less of the processor during a call.

### Fixed
- Subtitles no longer stop following the newest words during a long call.
- The word `[transcript]` no longer appears in AI answers or in copied text.
- Privacy: a folder that was just created or imported could, in rare cases, lose its "local only" setting and instructions, or fail with "created folder not found".
- Privacy: a call in a "local only" folder no longer sends live sound to a cloud speech engine. It uses the local model, or does not start when none is installed. Without that model a folder cannot be switched to local only, and Lowk says why. Switching the folder to local only during a cloud call asks first, then stops sound going to the cloud; the transcript of that call stops there.
- Privacy: a summary, readable text or cloud re-transcription that is already running sends nothing more, retries included, once the folder turns local only, the call is moved into such a folder or to the trash, or the folder card cannot be read. The earlier text stays.
- Privacy: importing a "local only" folder into the same folder that allows the cloud now makes it local only, before any call is copied.
- Privacy: with hand-edited settings, cloud search no longer sends the OpenRouter key to an address answers would never send it to.
- Privacy: an Ollama model that runs in Ollama's cloud (its name ends in "cloud") is now treated as cloud, so a "local only" folder never sends to it.
- The small pill shown between calls now takes clicks and can be dragged; before, clicks went to the window behind it.
- Holding the move key (Alt, Option on Mac), for example for Alt+Tab, no longer makes the overlay or the pill jump to the other display until you move the mouse.
- On Mac the first area screenshot after each launch captured a place lower on the screen than the one selected, and the bottom of the screen could not be selected.
- “Restarting the transcript…” in the overlay goes away once speech recognition works again, even if nobody is speaking.
- In a small window the new call menu no longer hides its Start button below the edge; the lists inside it scroll.
- The key hint on the sidebar's new call button no longer sticks out of the button; a long one is shortened with “…”.
- The home page of the main window scrolls to the end on Mac again.
- The overlay no longer keeps resizing after the mouse button is released.
- On Mac the overlay comes back by itself when the system leaves it out of a full-screen app's desktop.
- Asking again after the transcript was corrected sends the corrected wording.
- Answers no longer assume that your files are about a project: a résumé or a contract is called what it is.
- The overlay can no longer be dragged partly off the screen.
- Browser shortcuts such as Ctrl+J no longer open browser windows from the overlay on Windows.
- A call that could not start no longer leaves an empty record in the library.
- When the system refuses to hide the overlay from screen sharing, the main window and the tray icon say that the overlay was removed and why.
- A folder renamed or moved during a call no longer leaves two copies of the call, one of them cut short.
- Copying an answer leaves code exactly as written: brackets such as `nums[0]` and `**kwargs` are no longer removed.
- The overlay no longer appears by itself (for example from the typing-mode hotkey outside a call), and after Stop the small pill is never shown to others.
- An answer that breaks off (network or provider error, Cancel, a new question) is kept in the saved call as far as it was written and marked as cut off; so is an answer that hit the model's length limit.
- What you say while an answer is still being written is no longer lost from the saved question and answer when you ask again or mark it done.
- Lowk no longer deletes and rebuilds the whole search index just because it was busy for a moment.
- Switching the library folder can no longer be undone by something that needed search at the same moment.
- When the search in your files fails or cannot run, the overlay says so under that answer instead of silently answering without them.
- The file search now uses the whole question when it was said in several lines, not only the last one, so a follow-up such as "and what about its price?" finds the file.
- If search, documents and summaries fail to start once, Lowk tries again when they are next needed instead of staying without them until a restart, and shows the real reason.
- Settings: the switch that shows the overlay in screen recordings is greyed out outside a call instead of turning itself off without a word.
- If you repeat the other person's question aloud, your words are no longer removed as speaker echo. A line of yours that turns out to be an echo disappears instead of holding up the call.
- Dialogs take the keyboard focus: Tab stays inside, and the focus goes back where it was after closing.
- Code in a saved answer on the call page keeps its indentation; long lines scroll.
- Re-transcription with Deepgram no longer starts while Soniox is the chosen cloud speech service; Lowk asks for a Deepgram key instead.
- If a recording cannot start, the previous call is no longer sent for transcription a second time.
- Pause closes the sentence being spoken, so it is saved at once and words said after Resume do not join it.
- When speech recognition stops for good during a call, the saved call now says that the end is not in the transcript.
- Hotkeys pressed while a call is being saved no longer block the record and panic keys when saving hangs.
- The panic key now also cancels the screen area selection, instead of bringing it back at the next press.
- Cloud speech: silence and recognition that has stopped for good are no longer shown as a delay of the transcript.
- Cloud speech: Stop waits up to 15 seconds for the last words while audio is still on its way, and the saved call says so when the end was still lost.
- Cloud speech keeps reconnecting after the network drops until you press Stop (unless the service refuses your key or payment), and sends unconfirmed sound again; before, it gave up after a few tries. After a long break some sound can still be missing.
- Quitting from the tray or with Cmd+Q saves an unsaved document edit first; if it cannot be saved, Lowk stays open and says so. If the window no longer responds at all, the next Quit leaves. Closing the main window keeps the edit.
- On Mac, quitting with Cmd+Q or from the app menu during a call now saves the call before closing.
- Escape in the "Other…" app list opened from the new-call menu closes only the list; the menu keeps your choices.
- After the "Other…" app list closes, the keyboard focus returns to the source control.
- Settings, AI provider: where a local model is chosen, a hint says that documents need a context of at least 16 thousand tokens.
- On Windows, a file that another program (such as an antivirus or a search indexer) holds open for a moment can no longer make its folder or item look changed or missing.
- Recovering a call after a crash no longer overwrites its file when the file cannot be read; the file stays as it is and the call can be recovered later.
- A key the AI provider rejects is no longer reported as a key that is not set.
- A summary cut off by the model's length limit is no longer saved as if it were complete.
- An update no longer restarts Lowk while a summary, a re-transcription, an import or a data move is running.
- After an update from an old settings file, new default hotkeys could appear only on the second start.

## [0.1.2]

### Added
- When the call app's audio is gone, the overlay and the main window say so, and a forgotten recording stops and saves itself after an hour of silence. The time is adjustable in Settings, General, and the stop can be turned off.
- When AI requests keep failing during a call, the overlay and the main window say that AI is not answering and why.
- The folder's Documents tab says when search by meaning is not installed and offers the download there.
- App icons in the audio source list on Windows.

### Changed
- An answer in the overlay stays at its first line while it is being written instead of scrolling along; scroll down or press "more" to follow it.
- An early send that keeps failing is repeated less and less often instead of every two minutes.
- The stealth badge says what it actually hides: when only the overlay is hidden, it says that the main window is visible.
- The Readable text tab is fully translated.

### Fixed
- Stopping a recording while an answer is still being written no longer waits for the whole answer.
- Local speech recognition and search by meaning work on a Windows PC without the Visual C++ runtime; before, their helpers could not start there.
- Export in the call menu asks where to save and writes the file; before, nothing happened on macOS.

## [0.1.1]

### Fixed
- A pinned OpenRouter provider that no longer serves the model no longer breaks early sending or switches answers to the fallback model: the pin is now a preference, and OpenRouter picks another provider for the same model. The data-collection setting still applies.
- Answers in the overlay keep their line breaks, so lists and paragraphs no longer run together.
- Answers take every attached document into account, not only the one found last, and keep facts from similar documents apart.
- The helper process for search by meaning ends together with the app; it used to stay in memory after quitting and could get in the way of an update on Windows.
- The audio source list in the New call window stays inside the window.
- The log records the HTTP status of a failed AI request.

## [0.1.0]

First public release (macOS 14.4+ on Apple Silicon, Windows 11; Windows 10 with whole-system audio only).

### Added
- Live transcription of your microphone ("Me") and a call app or the whole system ("System"), local by default (Nemotron streaming with a Whisper pass that corrects finished phrases) or through Deepgram and Soniox with your own key. Per-call languages.
- Overlay with subtitles and answers that is excluded from screen sharing where the OS allows it, an edge pill when idle, an adaptive scrim that keeps text legible on any background, and a badge in the main window that reports whether the overlay is hidden from screen sharing, with a self-test.
- Ask on a hotkey with prompt templates, full-screen or area screenshots as context, and "My answer" to log what you said next to the AI hint. Cloud answers through OpenRouter (your key); local answers through Ollama or LM Studio.
- Summaries after a call, including long lectures, and re-transcription of a saved recording with a stronger pass.
- A Markdown vault compatible with Obsidian: folders with instructions, calls as `.md` files, documents (PDF, DOCX, PPTX, XLSX, CSV, TXT, MD, images with OCR), pinned documents, hybrid keyword and semantic search, trash, folders that never use cloud models.
- Microphone modes (on, off, auto) per call and per folder.
- First-run setup: language, recording-law notice, audio source, permissions with live status, hardware check with model download, optional API keys, notes folder, hotkeys. A Permissions page in Settings shows the same status afterwards.
- Windows support: NSIS installer, whole-system and per-app audio capture (Windows 11), native stealth flags.
- Russian and English interface. No telemetry; the only automatic request is a daily update check that can be turned off.
- Delete folder (sidebar ⋯ menu and folder page): the folder with all its calls and documents goes to the Trash after a confirmation with counts, and Restore brings everything back. Refused while a recording is running in it; Unsorted and Trash cannot be deleted.
- Move to trash in the ⋯ menu of call rows (folder list and Home), with Undo.
- Proxy support: every outbound connection (OpenRouter, cloud embeddings, Deepgram and Soniox streaming, model downloads, updates, key checks) now follows the system proxy (Windows Internet Settings, macOS network proxies) or the `HTTPS_PROXY` / `HTTP_PROXY` / `ALL_PROXY` / `NO_PROXY` variables, over HTTP CONNECT or SOCKS5. Settings → Network shows the detected proxy, lets you set one manually and checks the connection. PAC scripts are not supported. Localhost always connects directly.

### Changed since the test builds
- Summaries fit the call: the model recognises a meeting, interview, lecture, broadcast or casual talk and writes the sections that suit it (for a lecture: topics, key ideas, terms and definitions, what was asked, what to learn) instead of always four fixed ones. Empty sections are dropped; tasks and questions to you keep their format; the folder's instructions override the automatic choice. Long recordings are condensed the same way.
- Log lines carry local time with the UTC offset (`2026-10-25T23:25:15.898+03:00`) instead of UTC.
- Interactive mode (typing in the overlay) now stays on until you toggle it or press Esc; losing focus to another app no longer switches it off.
- Faster answers: the connection to the AI provider is kept warm during a call, a failed request gives up sooner, and the transcript is sent ahead in parts every two minutes (can be turned off in Settings → Providers) so the first answer in a long call starts sooner. A screenshot taken before the question is prepared for sending right away.

### Fixed since the test builds
- Model download: the «download the model» prompt of a call that could not start no longer appears while that model is already downloading (it shows the running download instead), and a second click can no longer start a second download of the same files. The progress shows one total for the whole set that never goes down. A stalled or dropped connection is detected and resumed automatically; a file that fails its checksum is downloaded again by itself, and only repeated failures show an error with a working Retry.
- Hold binds (click-hold, move-hold) could stay dead after the interactive mode was toggled, when a key release was lost. Lost key and mouse-button releases are now detected and repaired, and the Windows keyboard and mouse hooks are re-registered periodically and after a mode switch.
- A corrected phrase could appear twice in the call file when it had been merged into the previous turn.

### Removed since the test builds
- Tags: chips, the add-tag control, tag filter in search, AI tag suggestions and the related commands. Existing `tags:` in Markdown front matter are still read and never rewritten or stripped.

### Known limitations
- Installers are not signed or notarized (see the README for the Gatekeeper and SmartScreen steps).
- No speaker diarization, vault encryption or sync.

[Unreleased]: https://github.com/lifechangee/Lowk/compare/v0.1.3...HEAD
[0.1.3]: https://github.com/lifechangee/Lowk/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/lifechangee/Lowk/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/lifechangee/Lowk/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/lifechangee/Lowk/releases/tag/v0.1.0
