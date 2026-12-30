# Privacy

[Русская версия](#приватность) · [Back to README](../README.md)

Lowk has no telemetry and no account. On its own it contacts only GitHub, for a daily update check that you can switch off, and the services you set up yourself. To an AI service it also sends test requests and connection warm-ups that carry nothing from your calls or documents: at launch, after you save a key or change the model, and during a call. The table lists every case where your data leaves the computer.

**Stays on your computer by default:** audio, transcripts, call and document files (plain Markdown in `~/Documents/Lowk`, or a folder or Obsidian vault you choose), the search index, and local speech models. Audio is not saved unless you turn that on.

**Leaves your computer only when you use a cloud feature:**

| Feature | Sent to | When |
|---|---|---|
| AI answer | The AI service you chose: OpenRouter or DeepSeek (your key), or your own server address | When you press the answer hotkey or send a typed question: this call's conversation so far and the new transcript text, your question, folder instructions, pinned and relevant excerpts from documents and earlier calls in the folder, optionally a screenshot. With "Prepare the AI in advance" on (the default), also every couple of minutes during a call: the new transcript text, together with what this call has already sent |
| Tidy up folder instructions | The same AI service | When you press **Tidy up** on the Instructions tab (not for local-only folders): your notes |
| Summary, question review, meeting outcome, readable text | The same AI service | When you start it on a finished call |
| Cloud transcription | Deepgram or Soniox (your key) | Live sound, only if you select a cloud engine. The saved audio of a finished call goes to Deepgram only with **Re-transcribe with Deepgram** on (off by default): when you start re-transcription, or by itself if re-transcription after recording is set |
| Cloud embeddings | OpenRouter (your key), or your own server address | Only if you set embeddings to cloud (default is local): the text of documents and calls, in the background, and your search and answer queries. Local-only folders are not sent |
| Model downloads | Model hosts | When you install local speech or search models |
| Update check | GitHub | Daily, can be disabled |

Folders marked **local only** never use any cloud model (answers, summaries, embeddings) or cloud speech recognition. Without a local speech model a call in such a folder does not start. For answers and summaries they use a local LLM if you connected one, otherwise those buttons are disabled. API keys are stored in the OS keychain. Vault encryption is planned, not implemented: files are plain Markdown.

# Приватность

[English version](#privacy) · [Назад к README](../README.ru.md)

В Lowk нет телеметрии и аккаунтов. Сам, без нажатия, он обращается только к GitHub (ежедневная проверка обновлений, её можно выключить) и к сервисам, которые вы подключили сами. Сервису ИИ он ещё отправляет проверочные запросы и прогревает соединение: при запуске, после сохранения ключа или смены модели и во время созвона. В этих запросах нет ничего из ваших созвонов и документов. В таблице перечислены все случаи, когда ваши данные уходят с компьютера.

**По умолчанию остаётся на вашем компьютере:** аудио, транскрипты, файлы созвонов и документов (обычный Markdown в `~/Documents/Lowk` или в выбранной вами папке или хранилище Obsidian), поисковый индекс, локальные модели. Аудио не сохраняется, пока вы не включите это.

**Уходит с компьютера только при использовании облачной функции:**

| Функция | Куда | Когда |
|---|---|---|
| Ответ ИИ | Выбранный вами сервис ИИ: OpenRouter или DeepSeek (ваш ключ) либо ваш адрес сервера | Когда вы нажимаете клавишу ответа или отправляете набранный вопрос: прежняя переписка этого созвона с ИИ и новый текст расшифровки, ваш вопрос, инструкции папки, закреплённые и релевантные куски документов и прошлых созвонов папки, при желании скриншот. Если включено «Готовить ИИ заранее» (по умолчанию да), то ещё раз в пару минут во время созвона: новый текст расшифровки вместе с тем, что этот созвон уже отправил |
| «Навести порядок» в инструкциях | Тот же сервис ИИ | При нажатии кнопки на вкладке «Инструкции» (не для папок «только локально»): ваши заметки |
| Саммари, разбор вопросов, итоги встречи, читаемый текст | Тот же сервис ИИ | Когда вы запускаете это на завершённом созвоне |
| Облачная транскрипция | Deepgram или Soniox (ваш ключ) | Звук во время созвона — только если выбран облачный движок. Сохранённое аудио завершённого созвона уходит в Deepgram только при включённом **«Перераспознавать через Deepgram»** (по умолчанию выключено): когда вы запускаете перераспознавание или само, если задано перераспознавать после записи |
| Облачные эмбеддинги | OpenRouter (ваш ключ) либо ваш адрес сервера | Только если выбрано «облако» (по умолчанию локально): текст документов и созвонов, в фоне, и ваши поисковые запросы и запросы при ответах. Папки «только локально» не отправляются |
| Загрузка моделей | Хостинги моделей | При установке локальных моделей речи и поиска |
| Проверка обновлений | GitHub | Раз в день, можно выключить |

Папки «только локально» никогда не используют облачные модели (ответы, саммари, эмбеддинги) и облачное распознавание речи. Без локальной модели распознавания созвон в такой папке не начнётся. Для ответов и саммари работает локальная LLM, если вы её подключили, иначе кнопки неактивны. API-ключи хранятся в связке ключей ОС. Шифрование хранилища запланировано, но не реализовано: файлы — обычный Markdown.
