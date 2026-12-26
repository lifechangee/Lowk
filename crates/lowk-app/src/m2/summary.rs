use super::route::{self, Purpose};
use super::{folder_allows_cloud, Services};
use lowk_llm::{CloudLlm, ProbeOptions};
use lowk_store::call_codec::{self, Block, Speaker};
use lowk_types::*;
use std::collections::hash_map::Entry;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

type Runs = parking_lot::Mutex<std::collections::HashMap<CallId, Arc<AtomicBool>>>;

fn claim(runs: &Runs, id: CallId, busy: &str) -> Result<Arc<AtomicBool>> {
    match runs.lock().entry(id) {
        Entry::Occupied(_) => Err(AppError::new(ErrorCode::SessionBusy).with_detail(busy)),
        Entry::Vacant(free) => Ok(free.insert(Default::default()).clone()),
    }
}

fn readable_run(
    runs: &Runs,
    id: CallId,
    work: impl FnOnce(&AtomicBool) -> Result<String>,
    save: impl FnOnce(&str) -> Result<()>,
) -> Result<String> {
    let cancel = claim(runs, id, "readable text already running")?;
    let result = (|| {
        let text = work(&cancel)?;
        let _runs = runs.lock();
        if cancel.load(Ordering::SeqCst) {
            return Err(AppError::new(ErrorCode::LlmCancelled));
        }
        save(&text)?;
        Ok(text)
    })();
    runs.lock().remove(&id);
    result
}

fn key_probe(
    current: LlmSettings,
    provider: LlmProvider,
    key: Option<String>,
) -> Result<lowk_llm::LlmConfig> {
    let mut s = if current.provider == provider {
        current
    } else {
        LlmSettings {
            provider,
            data_collection_deny: current.data_collection_deny,
            ..LlmSettings::default()
        }
    };
    if provider == LlmProvider::Deepseek {
        if s.model.contains('/') {
            s.model = lowk_types::DEFAULT_DEEPSEEK_MODEL.into();
        }
        s.summary_model = s.model.clone();
    }
    let mut cfg = route::resolve(&s, false, key, &Purpose::Summary)?.cfg;
    cfg.fallback_model = None;
    Ok(cfg)
}

pub(crate) fn transcript_and_qa(doc: &call_codec::CallDoc) -> (String, Vec<QaDigest>, Vec<PinDigest>) {
    let name = |s: &Speaker| match s {
        Speaker::Me => doc.fm.speaker_me.clone(),
        Speaker::System => doc.fm.speaker_system.clone(),
        Speaker::Other(n) => n.clone(),
    };
    let mut transcript = String::new();
    let mut qa = vec![];
    let mut pins = vec![];
    for b in doc.blocks() {
        match b {
            Block::Turn { at_s, speaker, text } => {
                transcript.push_str(&format!(
                    "[{}] **{}:** {}\n",
                    fmt_offset(u64::from(*at_s)),
                    name(speaker),
                    text
                ));
            }
            Block::Marker { at_s, text } if text == "Важный момент" => {
                transcript.push_str(&format!(
                    "[{}] [MARKED MOMENT] {}\n",
                    fmt_offset(u64::from(*at_s)),
                    text
                ));
            }
            Block::Pin { at_s, text } => pins.push(PinDigest {
                at: fmt_offset(u64::from(*at_s)),
                text: text.clone(),
            }),
            Block::Qa(q) => qa.push(QaDigest {
                question: q.question.clone(),
                hint: q.answer.clone(),
                my_answer: q
                    .my_answer
                    .as_ref()
                    .map(|m| m.1.clone())
                    .filter(|t| !t.trim().is_empty()),
            }),
            _ => {}
        }
    }
    (transcript, qa, pins)
}

impl Services {
    pub fn deepseek_models(&self) -> Result<Vec<String>> {
        let s = self.settings().llm;
        if s.provider != LlmProvider::Deepseek {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let cfg = lowk_llm::LlmConfig::for_ask(&s, self.env.llm_key(LlmProvider::Deepseek), None);
        lowk_llm::OpenAiClient::new(cfg).models()
    }

    fn local_only_call(&self, meta: &CallMeta) -> bool {
        !folder_allows_cloud(&self.vault, &meta.folder)
    }

    fn summary_route(&self, meta: &CallMeta) -> Result<route::Route> {
        let mut route = route::resolve(
            &self.settings().llm,
            self.local_only_call(meta),
            self.env.llm_key(self.settings().llm.provider),
            &Purpose::Summary,
        )?;
        if route.cloud {
            route.cfg.gate = Some(super::call_cloud_gate(&self.vault, meta.id));
        }
        Ok(route)
    }

    fn summarize_input(&self, id: &CallId) -> Result<(CallMeta, SummarizeInput)> {
        let call = self.vault.read_call(id)?;
        let doc = call_codec::parse(&call.md);
        let (transcript, qa, pins) = transcript_and_qa(&doc);
        let instructions = match &call.meta.folder {
            FolderRef::User(u) => self
                .vault
                .folder_doc(u)
                .map(|d| d.instructions().to_string())
                .ok()
                .filter(|t| !t.trim().is_empty()),
            _ => None,
        };
        let input = SummarizeInput {
            scenario: doc.fm.scenario,
            call: *id,
            title: call.meta.title.clone(),
            transcript,
            qa,
            pins,
            languages: call.meta.languages.clone(),
            output_language: None,
            folder_instructions: instructions,
        };
        Ok((call.meta, input))
    }

    pub fn summarize(self: &Arc<Self>, id: CallId) -> Result<()> {
        let (meta, input) = self.summarize_input(&id)?;
        let route = self.summary_route(&meta)?;
        let cancel = claim(&self.summaries, id, "summary already running")?;
        let svc = self.clone();
        std::thread::Builder::new()
            .name("lowk-summary".into())
            .spawn(move || {
                svc.env.emit(AppEvent::Summary(SummaryEvent::Start { call: id }));
                let llm = CloudLlm::new(route.cfg);
                let r = llm.summarize_with_progress(
                    &input,
                    &mut |t| {
                        svc.env.emit(AppEvent::Summary(SummaryEvent::Delta {
                            call: id,
                            text: t.to_string(),
                        }))
                    },
                    &mut |step, total| {
                        svc.env.emit(AppEvent::Summary(SummaryEvent::Progress {
                            call: id,
                            step,
                            total,
                        }))
                    },
                    &|| !cancel.load(Ordering::SeqCst),
                );
                svc.summaries.lock().remove(&id);
                match r {
                    Ok(summary) => match svc.vault.set_call_summary(&id, &summary.md) {
                        Ok(_) => {
                            svc.env.emit(AppEvent::Store(StoreChange {
                                kind: StoreChangeKind::Updated,
                                id,
                                is_folder: false,
                            }));
                            svc.env
                                .emit(AppEvent::Summary(SummaryEvent::Done { call: id, summary }));
                        }
                        Err(e) => svc
                            .env
                            .emit(AppEvent::Summary(SummaryEvent::Error { call: id, error: e })),
                    },
                    Err(e) => svc
                        .env
                        .emit(AppEvent::Summary(SummaryEvent::Error { call: id, error: e })),
                }
            })
            .map_err(|e| AppError::new(ErrorCode::Unknown).with_detail(e.to_string()))?;
        Ok(())
    }

    pub fn tidy_instructions(&self, folder: Ulid, notes: &str) -> Result<String> {
        let s = self.settings().llm;
        let folder = FolderRef::User(folder);
        let mut route = route::resolve(
            &s,
            !folder_allows_cloud(&self.vault, &folder),
            self.env.llm_key(s.provider),
            &Purpose::Summary,
        )?;
        if route.cloud {
            route.cfg.gate = Some(super::folder_cloud_gate(&self.vault, folder));
        }
        CloudLlm::new(route.cfg).tidy_instructions(notes)
    }

    pub fn readable_text(&self, id: CallId) -> Result<String> {
        readable_run(
            &self.readable_runs,
            id,
            |cancel| {
                let (meta, input) = self.summarize_input(&id)?;
                let route = self.summary_route(&meta)?;
                CloudLlm::new(route.cfg).readable_text_with_progress(
                    &input.transcript,
                    &mut |step, total| {
                        self.env.emit(AppEvent::Summary(SummaryEvent::ReadableProgress {
                            call: id,
                            step,
                            total,
                        }))
                    },
                    &|| !cancel.load(Ordering::SeqCst),
                )
            },
            |text| {
                self.vault.update_call(&id, |doc| doc.set_readable_text(text))?;
                self.env.emit(AppEvent::Store(StoreChange {
                    kind: StoreChangeKind::Updated,
                    id,
                    is_folder: false,
                }));
                Ok(())
            },
        )
    }

    pub fn readable_text_cancel(&self, id: &CallId) {
        if let Some(f) = self.readable_runs.lock().get(id) {
            f.store(true, Ordering::SeqCst);
        }
    }

    pub fn summarize_cancel(&self, id: &CallId) {
        if let Some(f) = self.summaries.lock().get(id) {
            f.store(true, Ordering::SeqCst);
        }
    }

    pub fn provider_status(&self) -> LlmProviderStatus {
        let s = self.settings().llm;
        LlmProviderStatus {
            provider: s.provider,
            model: s.summary_model.clone(),
            pinned_provider: (s.provider == LlmProvider::Openrouter)
                .then(|| s.pin_for(&s.summary_model))
                .flatten(),
            key_present: self.env.llm_key(self.settings().llm.provider).is_some(),
        }
    }

    pub fn key_test(&self, provider: LlmProvider) -> Result<()> {
        let cfg = key_probe(self.settings().llm, provider, self.env.llm_key(provider))?;
        CloudLlm::new(cfg).test_key()
    }

    pub fn spawn_provider_probe(self: &Arc<Self>) {
        let s = self.settings().llm;
        if s.provider != LlmProvider::Openrouter
            || s.pin_for(&s.model).is_some()
            || s.model != s.summary_model
        {
            return;
        }
        let Some(key) = self.env.keys.openrouter() else {
            return;
        };
        let svc = self.clone();
        std::thread::Builder::new()
            .name("lowk-llm-probe".into())
            .spawn(move || {
                let cfg = lowk_llm::LlmConfig::for_summary(&s, Some(key));
                let t0 = std::time::Instant::now();
                match lowk_llm::probe_fastest_provider(&cfg, &s.model, &ProbeOptions::default(), &|| true) {
                    Ok(r) => {
                        tracing::info!(best = %r.best, ms = t0.elapsed().as_millis() as u64, model = %r.model, "llm provider pinned");
                        let _ = svc.env.settings.patch(SettingsPatch(
                            serde_json::json!({ "llm": { "pinned_provider": r.best, "pinned_model": r.model } }),
                        ));
                    }
                    Err(e) => tracing::warn!(?e, "llm provider probe failed; routing stays unpinned"),
                }
            })
            .ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::m2::fake_cloud::{self, Change};
    use crate::m2::{Env, StaticKey};
    use lowk_store::Vault;
    use lowk_types::test_support::CollectEventSink;
    use std::sync::mpsc;

    #[test]
    fn readable_run_refuses_duplicate_and_cancelled_run_does_not_save() {
        let runs = Arc::new(parking_lot::Mutex::new(std::collections::HashMap::new()));
        let id = CallId::new();
        let (started_tx, started_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        let saved = Arc::new(AtomicBool::new(false));
        let worker_runs = runs.clone();
        let worker_saved = saved.clone();
        let worker = std::thread::spawn(move || {
            readable_run(
                &worker_runs,
                id,
                |_| {
                    started_tx.send(()).unwrap();
                    resume_rx.recv().unwrap();
                    Ok("result".into())
                },
                |_| {
                    worker_saved.store(true, Ordering::SeqCst);
                    Ok(())
                },
            )
        });
        started_rx.recv().unwrap();
        let duplicate = readable_run(&runs, id, |_| panic!("duplicate started"), |_| Ok(()));
        assert_eq!(duplicate.unwrap_err().code, ErrorCode::SessionBusy);
        runs.lock().get(&id).unwrap().store(true, Ordering::SeqCst);
        resume_tx.send(()).unwrap();
        assert_eq!(worker.join().unwrap().unwrap_err().code, ErrorCode::LlmCancelled);
        assert!(!saved.load(Ordering::SeqCst));
        assert!(runs.lock().is_empty());
    }
}

#[cfg(test)]
mod summary_run_tests {
    use super::*;
    use crate::m2::{Env, StaticKey};
    use lowk_llm::mock::{MockServer, Reply};
    use lowk_platform::download::ModelStore;
    use lowk_store::{FileSettingsStore, Vault};
    use std::sync::mpsc;
    use std::time::Duration;

    struct Errors(parking_lot::Mutex<mpsc::Sender<ErrorCode>>);
    impl EventSink for Errors {
        fn emit(&self, ev: AppEvent) {
            if let AppEvent::Summary(SummaryEvent::Error { error, .. }) = ev {
                let _ = self.0.lock().send(error.code);
            }
        }
    }

    #[test]
    fn a_second_start_leaves_the_running_summary_cancellable() {
        let dir = std::env::temp_dir().join(format!("lowk-summary-twice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data")).unwrap();
        let server = MockServer::scripted(vec![Reply::Hang]);
        let settings = Arc::new(FileSettingsStore::open(&dir.join("data")).unwrap());
        settings
            .patch(SettingsPatch(
                serde_json::json!({ "llm": { "base_url": server.base_url() } }),
            ))
            .unwrap();
        let (tx, errors) = mpsc::channel();
        let env = Env {
            settings,
            sink: Arc::new(Errors(parking_lot::Mutex::new(tx))),
            keys: Arc::new(StaticKey(Some("sk-test".into()))),
            models: ModelStore::new(dir.join("models")),
            embed_worker: None,
        };
        let vault = Vault::open(&dir.join("vault")).unwrap();
        let writer = vault
            .begin_call(NewCall {
                title: "T".into(),
                folder: FolderRef::Unsorted,
                started: "2026-10-24T10:00:00+03:00".into(),
                sources: CallSources {
                    me: None,
                    system: None,
                },
                stt_engine: None,
                languages: vec!["ru".into()],
                speaker_me: "Я".into(),
                speaker_system: "Система".into(),
                clock: None,
            })
            .unwrap();
        let id = writer.finish().unwrap().id;
        let md = vault.read_call(&id).unwrap().md;
        vault
            .save_md(&id, &format!("{md}\n[00:00:03] **Я:** привет\n"))
            .unwrap();
        let svc = Services::start(env, vault).unwrap();

        svc.summarize(id).unwrap();
        assert_eq!(svc.summarize(id).unwrap_err().code, ErrorCode::SessionBusy);
        svc.summarize_cancel(&id);
        assert_eq!(
            errors.recv_timeout(Duration::from_secs(5)),
            Ok(ErrorCode::LlmCancelled)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod qa_tests {
    use super::*;

    fn call_with_qa() -> String {
        "---\nlowk: 1\ntype: call\nid: 01JC8Z3K6Q9X2M4N7R5T0V8WBD\ntitle: T\nfolder: F\nstarted: 2026-10-19T10:30:12+03:00\nscenario: assist\naudio: none\n---\n\n# T\n\n## Transcript\n\n\
[00:00:03] **Система:** Расскажите о себе.\n\n\
> [!lowk-qa] id=a at=00:00:05 origin=system\n> **Вопрос:** Расскажите о себе.\n> **Подсказка ИИ:** Кратко про опыт.\n> **Мой ответ:** [00:00:09] Я бэкенд-разработчик.\n\n\
> [!lowk-qa] id=b at=00:01:00 origin=typed\n> **Вопрос:** Что такое EBITDA?\n> **Подсказка ИИ:** Прибыль до вычетов.\n\n\
> [!lowk-qa] id=c at=00:02:00 origin=screenshot\n> **Вопрос:** (скриншот)\n> **Подсказка ИИ:** На слайде график.\n> **Мой ответ:** [00:02:05] Это рост выручки.\n"
            .into()
    }

    #[test]
    fn assist_summary_input_has_every_question_in_call_order_with_my_answers() {
        let doc = call_codec::parse(&call_with_qa());
        assert_eq!(doc.fm.scenario, Some(Scenario::Assist));
        let (transcript, qa, pins) = transcript_and_qa(&doc);
        assert!(pins.is_empty());
        assert!(transcript.contains("Расскажите о себе."));
        let got: Vec<_> = qa
            .iter()
            .map(|q| (q.question.as_str(), q.hint.as_str(), q.my_answer.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                (
                    "Расскажите о себе.",
                    "Кратко про опыт.",
                    Some("Я бэкенд-разработчик.")
                ),
                ("Что такое EBITDA?", "Прибыль до вычетов.", None),
                ("(скриншот)", "На слайде график.", Some("Это рост выручки.")),
            ]
        );
    }

    #[test]
    fn run_summary_input_carries_every_pin_and_keeps_them_out_of_the_transcript() {
        let md = "---\nlowk: 1\ntype: call\nid: 01JC8Z3K6Q9X2M4N7R5T0V8WBD\ntitle: T\nfolder: F\nstarted: 2026-10-19T10:30:12+03:00\nscenario: run\naudio: none\n---\n\n# T\n\n## Transcript\n\n\
[00:00:03] **Система:** Берём вариант Б.\n\n[00:01:10] *Зафиксировано*\n> [00:00:03] Система: Берём вариант Б.\n\n[00:02:00] **Я:** Я пришлю смету.\n\n[00:02:05] *Зафиксировано*\n> [00:02:00] Я: Я пришлю смету.\n";
        let doc = call_codec::parse(md);
        let (transcript, _, pins) = transcript_and_qa(&doc);
        assert_eq!(pins.len(), 2);
        assert_eq!(pins[0].at, "00:01:10");
        assert_eq!(pins[1].text, "[00:02:00] Я: Я пришлю смету.");
        assert!(!transcript.contains("Зафиксировано"));
    }
}

#[cfg(test)]
mod key_tests {
    use super::*;
    use lowk_llm::mock::{MockServer, Reply};
    use lowk_types::test_support::CollectEventSink;

    fn custom(url: &str) -> LlmSettings {
        LlmSettings {
            provider: LlmProvider::Custom,
            base_url: url.into(),
            model: "local-model".into(),
            ..LlmSettings::default()
        }
    }

    #[test]
    fn checking_the_openrouter_key_never_passes_on_another_providers_answer() {
        let dir = tempfile::tempdir().unwrap();
        let other = MockServer::start(|_, _| Reply::answer(&["ok"]));
        let settings = Arc::new(lowk_store::FileSettingsStore::open(dir.path()).unwrap());
        settings
            .patch(SettingsPatch(
                serde_json::json!({ "llm": { "provider": "custom", "base_url": other.base_url() } }),
            ))
            .unwrap();
        let env = crate::m2::Env {
            settings,
            sink: Arc::new(CollectEventSink::default()),
            keys: Arc::new(crate::m2::StaticKey(None)),
            models: lowk_platform::download::ModelStore::new(dir.path().join("models")),
            embed_worker: None,
        };
        let vault = lowk_store::Vault::open(&dir.path().join("vault")).unwrap();
        let svc = Services::start(env, vault).unwrap();
        let checked = svc.key_test(LlmProvider::Openrouter);
        assert_eq!(checked.unwrap_err().code, ErrorCode::ApiKeyMissing);
        assert!(other.requests().is_empty());
    }

    #[test]
    fn the_probe_is_built_for_the_provider_asked_about() {
        let current = custom("http://127.0.0.1:1/v1");
        let or = key_probe(current.clone(), LlmProvider::Openrouter, Some("or-key".into())).unwrap();
        assert_eq!(or.base_url, lowk_types::DEFAULT_OPENROUTER_URL);
        assert_eq!(or.api_key.as_deref(), Some("or-key"));
        assert_eq!(or.fallback_model, None);
        let ds = key_probe(current, LlmProvider::Deepseek, Some("ds-key".into())).unwrap();
        assert_eq!(ds.base_url, lowk_types::DEFAULT_DEEPSEEK_URL);
        assert_eq!(ds.api_key.as_deref(), Some("ds-key"));
        assert_eq!(ds.model, lowk_types::DEFAULT_DEEPSEEK_MODEL);
        assert!(crate::log_clean::known_model(&ds.model));
    }

    #[test]
    fn the_probe_is_one_tiny_request_with_that_key_and_reports_a_refusal() {
        let server = MockServer::start(|_, n| {
            if n == 0 {
                Reply::answer(&["ok"])
            } else {
                Reply::json(401, r#"{"error":{"message":"invalid api key"}}"#)
            }
        });
        let mut cfg = key_probe(
            LlmSettings::default(),
            LlmProvider::Openrouter,
            Some("or-key".into()),
        )
        .unwrap();
        cfg.base_url = server.base_url();
        assert!(CloudLlm::new(cfg.clone()).test_key().is_ok());
        assert_eq!(
            CloudLlm::new(cfg).test_key().unwrap_err().code,
            ErrorCode::ApiKeyRejected
        );
        let sent = server.chat_requests();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].header("authorization"), Some("Bearer or-key"));
        assert_eq!(sent[0].json()["max_tokens"], 4);
    }

    const REPLY: &str =
        r###"{"choices":[{"message":{"content":"## Key points\n- cloud words"},"finish_reason":"stop"}]}"###;

    #[derive(Clone, Copy, Debug)]
    enum Job {
        Summary,
        Readable,
        Tidy,
    }

    struct Ran {
        hits: usize,
        error: Option<ErrorCode>,
        saved: bool,
    }

    fn long_call(vault: &Vault, folder: FolderRef) -> CallId {
        let clock = SessionClock {
            t0_mono: 0,
            t0_wall_ms: 0,
        };
        let mut w = vault
            .begin_call_with_clock(
                NewCall {
                    title: "Lecture".into(),
                    folder,
                    started: "2026-10-24T10:00:00+03:00".into(),
                    sources: CallSources {
                        me: None,
                        system: None,
                    },
                    stt_engine: None,
                    languages: vec!["en".into()],
                    speaker_me: "Me".into(),
                    speaker_system: "Other".into(),
                    clock: Some(clock),
                },
                clock,
            )
            .unwrap();
        for hour in 0..3u64 {
            w.push(CallEntry::Final {
                event: SttEvent {
                    stream: Stream::System,
                    utt: hour + 1,
                    rev: 1,
                    kind: SttKind::Final,
                    text: format!("part number {hour}"),
                    lang: None,
                    lang_src: None,
                    t_start_ns: hour * 3_600_000_000_000 + 1_000_000_000,
                    t_audio_end_ns: hour * 3_600_000_000_000 + 2_000_000_000,
                    t_emit_ns: 0,
                },
            })
            .unwrap();
        }
        let id = w.id();
        w.finish_at("2026-10-24T13:00:00+03:00".into()).unwrap();
        id
    }

    fn run_job(job: Job, provider: &str, status: u16, change: Option<Change>) -> Ran {
        let tmp = tempfile::tempdir().unwrap();
        let settings = Arc::new(lowk_store::FileSettingsStore::open(tmp.path()).unwrap());
        let vault = Vault::open(&tmp.path().join("vault")).unwrap();
        let folder = fake_cloud::folder(&vault, "Work", true);
        let id = long_call(&vault, folder.clone());
        let (to_change, of_folder) = (vault.clone(), folder.clone());
        let (url, hits) = fake_cloud::serve(status, REPLY, move || {
            if let Some(change) = change {
                fake_cloud::apply(&to_change, change, id, &of_folder);
            }
        });
        settings
            .patch(SettingsPatch(serde_json::json!({
                "llm": { "provider": provider, "base_url": url },
                "embedder": { "mode": "off" }
            })))
            .unwrap();
        let sink = Arc::new(CollectEventSink::default());
        let env = Env {
            settings,
            sink: sink.clone(),
            keys: Arc::new(StaticKey(Some("k".into()))),
            models: lowk_platform::download::ModelStore::new(tmp.path().join("models")),
            embed_worker: None,
        };
        let svc = Services::start(env, vault).unwrap();
        let error = match job {
            Job::Summary => {
                svc.summarize(id).unwrap();
                let started = std::time::Instant::now();
                loop {
                    let end = sink.0.lock().unwrap().iter().find_map(|e| match e {
                        AppEvent::Summary(SummaryEvent::Done { .. }) => Some(None),
                        AppEvent::Summary(SummaryEvent::Error { error, .. }) => Some(Some(error.code)),
                        _ => None,
                    });
                    if let Some(end) = end {
                        break end;
                    }
                    assert!(started.elapsed().as_secs() < 30, "no end of the summary");
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            }
            Job::Readable => svc.readable_text(id).err().map(|e| e.code),
            Job::Tidy => {
                let FolderRef::User(u) = folder else {
                    unreachable!()
                };
                svc.tidy_instructions(u, "short answers").err().map(|e| e.code)
            }
        };
        let saved = svc
            .vault
            .read_call(&id)
            .is_ok_and(|c| c.md.contains("cloud words"));
        Ran {
            hits: hits.load(Ordering::SeqCst),
            error,
            saved,
        }
    }

    #[test]
    fn a_cloud_text_job_stops_sending_once_the_call_may_not_go_to_the_cloud() {
        for job in [Job::Summary, Job::Readable] {
            let ok = run_job(job, "openrouter", 200, None);
            assert!(ok.hits >= 3 && ok.error.is_none() && ok.saved, "{job:?}");
            for status in [200, 500] {
                for change in fake_cloud::CHANGES {
                    let got = run_job(job, "openrouter", status, Some(change));
                    let why = match change {
                        Change::Trashed => ErrorCode::LlmCancelled,
                        _ => ErrorCode::LocalOnlyBlocked,
                    };
                    assert_eq!(
                        (got.hits, got.error, got.saved),
                        (1, Some(why), false),
                        "{job:?} {change:?} {status}"
                    );
                }
            }
        }
    }

    #[test]
    fn instructions_are_not_sent_again_after_the_folder_turns_local_only() {
        for change in [Change::FolderLocalOnly, Change::CardUnreadable] {
            let got = run_job(Job::Tidy, "openrouter", 500, Some(change));
            assert_eq!(
                (got.hits, got.error),
                (1, Some(ErrorCode::LocalOnlyBlocked)),
                "{change:?}"
            );
        }
    }

    #[test]
    fn a_job_on_a_local_model_is_not_stopped() {
        for job in [Job::Summary, Job::Readable] {
            let got = run_job(job, "custom", 200, Some(Change::FolderLocalOnly));
            assert!(got.hits >= 3 && got.error.is_none() && got.saved, "{job:?}");
        }
    }
}
