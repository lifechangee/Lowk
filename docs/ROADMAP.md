# Lowk roadmap

## Available now (pre-alpha)
1. Live transcription (Me / the app you pick), kept in the call's languages
2. Scenarios at call start: I'm listening / I need help / I'm leading a meeting, switchable during the call
3. Context: folders, calls as `.md`, documents, hybrid search, summary; rename and move, trash with restore, crash recovery
4. AI answers on a hotkey (OpenRouter, DeepSeek directly, Ollama, LM Studio), one scrolling message with `[n]` citations and sources, copy and cancel, "My answer" and "Complement", screenshots saved to the call
5. Per-scenario results: summary with marked moments and "What did I miss?" (listening), question review (help), meeting summary with pinned items and "Copy for chat" (meeting); readable transcript text
6. Stealth overlay with adaptive colour, resizable, shown only during a call, optional visibility on recordings; tray / menu-bar icon
7. Onboarding, RU/EN, a notice about recording laws, system proxy support
8. Microphone on/off: manual toggle (button, `toggle_mic` bind, per-folder preset) and an "auto" mode that records the mic only while the call app holds it open (needs a live check on macOS and Windows). Muting inside Zoom or another call app is invisible to the OS, so following it is only a silence heuristic.

## Next
- A post-call result screen after Stop (design in progress)
- Answer speed: a first-token timeout with fallback, pre-sending the conversation in parts during long calls (not lectures) so the model's cache is warm when you ask, not re-sending screenshots in the chat history (see [research/answer-latency-2026-12.md](research/answer-latency-2026-12.md))
- A Windows build from the current main

## Later
- Detect the start of a call and offer to record
- Speaker diarization instead of only Me / System
- Slide and screen-share capture
- Looped virtual camera
- Chat with the model about a finished call (today: summary only)
- Call rating at the end of a recording
- Vault encryption with a password
- Sync between devices
- Per-application audio capture on Windows 10
- Process disguise (name and icon)
- Subscription or tokens on top of bring-your-own-key
- Re-transcription of a finished call (more accurate Whisper pass)
- Privacy layer for AI requests: mask personal data and secrets before they reach a model and restore them in the answer

---

# Роадмап

## Сейчас (пре-альфа)
1. Транскрипция в реальном времени (я / система-приложение), на языках созвона
2. Сценарии при старте созвона: «Я слушаю» / «Мне нужна помощь» / «Я веду встречу», переключаются по ходу
3. Контекст: папки, созвоны в `.md`, документы, гибридный поиск, саммари; переименование и перенос, корзина с восстановлением, восстановление после сбоя
4. Ответ нейронки по биндам (OpenRouter, DeepSeek напрямую, Ollama, LM Studio): одно прокручиваемое сообщение со ссылками `[n]` и источниками, копирование и отмена, «Мой ответ» и «Дополни», скриншоты сохраняются в созвон
5. Итоги по сценарию: саммари с отмеченными моментами и «Что я пропустил?» (слушаю), разбор вопросов (помощь), итоги встречи с зафиксированным и «Копировать для чата» (встреча); читаемый текст транскрипта
6. Стелс-оверлей с адаптивным цветом, меняет размер, показывается только во время созвона, по желанию виден на записи; значок в трее / строке меню
7. Онбординг, RU/EN, предупреждение о законности записи, поддержка системного прокси
8. Микрофон вкл/выкл: ручной переключатель (кнопка, бинд `toggle_mic`, пресет на папку) и режим «авто» (микрофон пишется, только пока приложение созвона держит его открытым; нужна живая проверка на macOS и Windows). Кнопку mute внутри Zoom или другого приложения ОС не видит, поэтому синхронизация с ней — только эвристика по тишине.

## Дальше
- Экран итогов после «Стоп» (дизайн в работе)
- Скорость ответов: тайм-аут первого токена с запасным вариантом, отправка разговора частями во время длинных созвонов (не лекций), чтобы к вопросу кэш нейронки был «прогрет», не пересылать скриншоты повторно в истории (см. [research/answer-latency-2026-12.md](research/answer-latency-2026-12.md))
- Сборка для Windows из актуальной ветки

## Позже
- Автоопределение начала созвона и предложение записать
- Диаризация собеседников, а не только «я/система»
- Слайды и снимки трансляции
- Зацикленная виртуальная камера
- Диалог с нейронкой по итогам созвона (сейчас — только саммари)
- Оценка созвона в конце записи
- Шифрование хранилища паролем
- Синхронизация между устройствами
- Захват отдельного приложения на Windows 10
- Маскировка процесса (имя и иконка)
- Подписка или токены поверх BYOK
- Перетранскрибирование созвона после окончания (Whisper, точнее)
- Приватность данных для ИИ: маскирование персональных данных и секретов перед отправкой в нейронку и возврат их в ответе
