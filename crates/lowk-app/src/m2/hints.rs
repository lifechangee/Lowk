use super::ask_timing::AskRecord;
use super::route::{self, Purpose};
use super::{folder_allows_cloud, Env};
use lowk_capture::prep;
use lowk_llm::{
    compact_ledger, BuildInput, ChatClient, ChatLedger, ChatOptions, CompactNeed, CompactPlan, CompactPolicy,
    ImagePart, OpenAiClient, PromptBuilder,
};
use lowk_session::{HintGenerator, HintOutcome, HintRequest, Preflight, PresendRequest};
use lowk_store::Vault;
use lowk_types::*;
use parking_lot::{Mutex, RwLock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

const WINDOW_CLOUD: usize = 128_000;
const WINDOW_CLAUDE: usize = 200_000;
const WINDOW_LOCAL: usize = 16_384;
const ANSWER_TOKENS: u32 = 1_024;
const CODE_ANSWER_TOKENS: u32 = 4_096;
const PRESEND_MIN_TOKENS: usize = 300;

fn answer_tokens(template_id: &str) -> u32 {
    if template_id == TEMPLATE_LIVE_CODE {
        CODE_ANSWER_TOKENS
    } else {
        ANSWER_TOKENS
    }
}

fn window_for(s: &LlmSettings, route: &route::Route) -> usize {
    if s.ask_context_tokens > 0 {
        s.ask_context_tokens as usize
    } else if !route.cloud {
        WINDOW_LOCAL
    } else if route.cfg.model.starts_with("anthropic/") {
        WINDOW_CLAUDE
    } else {
        WINDOW_CLOUD
    }
}

fn policy_for(s: &LlmSettings, route: &route::Route, answer_tokens: u32) -> CompactPolicy {
    let window = window_for(s, route);
    let mut p = CompactPolicy::for_window(window);
    p.hard_tokens -= (answer_tokens as usize).min(window / 4);
    p
}

#[derive(Clone)]
struct CallConv {
    call: Option<CallId>,
    model: String,
    ledger: ChatLedger,
    sent: Vec<(SourceRef, Option<blake3::Hash>)>,
}

fn shared_state(vault: &Vault, s: &SourceRef, folder: &FolderRef, cloud: bool) -> Option<blake3::Hash> {
    let (at, text) = match s.kind {
        RefKind::Instructions => vault
            .folder_doc(&s.id)
            .ok()
            .map(|d| d.instructions().trim().to_string())
            .filter(|t| !t.is_empty())
            .map(|t| (FolderRef::User(s.id), t))?,
        RefKind::Doc | RefKind::Image => vault
            .get_doc(&s.id)
            .ok()
            .filter(|d| !d.deleted && (!s.pinned || (d.pinned && d.folder == *folder)))
            .and_then(|d| Some((d.folder, vault.read_doc_md(&s.id).ok()?)))?,
        RefKind::Call => vault
            .read_call(&s.id)
            .ok()
            .filter(|c| !c.meta.deleted)
            .map(|c| (c.meta.folder, String::new()))?,
    };
    (!cloud || folder_allows_cloud(vault, &at)).then(|| blake3::hash(text.as_bytes()))
}

fn summary_client(env: &Env, settings: &Settings, local_only: bool) -> Option<OpenAiClient> {
    let r = route::resolve(
        &settings.llm,
        local_only,
        env.llm_key(settings.llm.provider),
        &Purpose::Summary,
    )
    .ok()?;
    Some(OpenAiClient::new(r.cfg))
}

pub struct LlmHints {
    env: Env,
    vault: Arc<RwLock<Option<Vault>>>,
    conv: Arc<Mutex<Option<CallConv>>>,
    compacting: Arc<AtomicBool>,
    compaction_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    client: Mutex<Option<(String, Arc<OpenAiClient>)>>,
    last_model: Mutex<String>,
}

impl LlmHints {
    pub fn new(env: Env, vault: Arc<RwLock<Option<Vault>>>) -> Self {
        let m = env.settings.get().llm.model;
        Self {
            env,
            vault,
            conv: Arc::new(Mutex::new(None)),
            compacting: Arc::new(AtomicBool::new(false)),
            compaction_thread: Mutex::new(None),
            client: Mutex::new(None),
            last_model: Mutex::new(m),
        }
    }

    fn folder_allows_cloud(&self, folder: &FolderRef) -> bool {
        match self.vault.read().as_ref() {
            Some(v) => folder_allows_cloud(v, folder),
            None => true,
        }
    }

    fn route_for(&self, allows_cloud: bool, call: Option<CallId>) -> Result<route::Route> {
        let s = self.env.settings.get();
        route::resolve(
            &s.llm,
            !allows_cloud,
            self.env.llm_key(s.llm.provider),
            &Purpose::Ask {
                session_id: call.map(|c| c.to_string()),
            },
        )
    }

    pub fn route(&self, folder: &FolderRef, call: Option<CallId>) -> Result<route::Route> {
        self.route_for(self.folder_allows_cloud(folder), call)
    }

    fn client_for(&self, cfg: &lowk_llm::LlmConfig) -> Arc<OpenAiClient> {
        let sig = format!(
            "{}|{:?}|{}|{}|{:?}|{}|{}|{}",
            cfg.local_only,
            cfg.kind,
            cfg.base_url,
            cfg.model,
            cfg.pinned_provider,
            cfg.reasoning,
            cfg.data_collection_deny,
            cfg.api_key.as_deref().map_or(0, |k| k.len())
        );
        let mut g = self.client.lock();
        if let Some((s, c)) = g.as_ref() {
            if *s == sig && c.config().api_key == cfg.api_key {
                return c.clone();
            }
        }
        let c = Arc::new(OpenAiClient::new(cfg.clone()));
        *g = Some((sig, c.clone()));
        c
    }
}

impl LlmHints {
    fn forget_withdrawn(&self, conv: &mut CallConv, folder: &FolderRef, cloud: bool) {
        let vault = self.vault.read();
        let Some(vault) = vault.as_ref() else { return };
        let (kept, gone): (Vec<_>, Vec<_>) =
            std::mem::take(&mut conv.sent)
                .into_iter()
                .partition(|(s, state)| {
                    let now = shared_state(vault, s, folder, cloud);
                    now.is_some() && now == *state
                });
        conv.sent = kept;
        if gone.is_empty() {
            return;
        }
        let openings: Vec<String> = gone
            .iter()
            .filter_map(|(s, _)| {
                let n = s.cite?;
                Some(if s.kind == RefKind::Instructions {
                    format!("<folder n=\"{n}\"")
                } else {
                    format!("<chunk n=\"{n}\" ")
                })
            })
            .collect();
        conv.ledger.withdraw(&openings);
        tracing::info!(
            items = openings.len(),
            "withdrawn material removed from the ask conversation"
        );
    }

    fn compact_in_background(&self, policy: CompactPolicy, client: Option<OpenAiClient>) {
        if self.compacting.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(snapshot) = self.conv.lock().clone() else {
            self.compacting.store(false, Ordering::SeqCst);
            return;
        };
        let (conv, flag) = (self.conv.clone(), self.compacting.clone());
        let h = std::thread::spawn(move || {
            if let Some(plan) = CompactPlan::new(&snapshot.ledger, policy.keep_recent_turns) {
                let summary = client.as_ref().and_then(|c| {
                    plan.summarize(&snapshot.ledger, c as &dyn ChatClient, 700, &|| true)
                        .ok()
                });
                let mut g = conv.lock();
                if let Some(cur) = g.as_mut() {
                    if cur.call == snapshot.call
                        && cur.model == snapshot.model
                        && plan.still_applies(&snapshot.ledger, &cur.ledger)
                    {
                        cur.ledger = plan.apply(&cur.ledger, summary.as_deref());
                        tracing::info!(summarized = summary.is_some(), "ask conversation compacted");
                    }
                }
            }
            flag.store(false, Ordering::SeqCst);
        });
        *self.compaction_thread.lock() = Some(h);
    }

    pub fn wait_compaction(&self) {
        if let Some(h) = self.compaction_thread.lock().take() {
            let _ = h.join();
        }
    }

    pub fn compactions(&self) -> Vec<lowk_llm::CompactionEvent> {
        self.conv
            .lock()
            .as_ref()
            .map(|c| c.ledger.compactions().to_vec())
            .unwrap_or_default()
    }
}

impl LlmHints {
    fn presend_inner(&self, req: &PresendRequest, commit: &dyn Fn() -> bool) -> Result<bool> {
        let strict = match self.vault.read().as_ref() {
            Some(v) => folder_allows_cloud(v, &req.folder),
            None => req.folder == FolderRef::Unsorted,
        };
        if !strict {
            return Ok(false);
        }
        let settings = self.env.settings.get();
        let route = match self.route_for(true, Some(req.call)) {
            Err(e)
                if e.code == ErrorCode::ApiKeyMissing && settings.llm.provider == LlmProvider::Openrouter =>
            {
                return Ok(false)
            }
            r => r?,
        };
        if !route.cloud || route.cfg.api_key.is_none() {
            return Ok(false);
        }
        let chars: usize = req.lines.iter().map(|l| l.text.chars().count()).sum();
        if lowk_llm::estimate_text_tokens(chars) < PRESEND_MIN_TOKENS {
            return Ok(false);
        }
        let builder = PromptBuilder::new(&route.cfg.model);
        let base = self.conv.lock().clone().filter(|c| c.call == Some(req.call));
        if base.as_ref().is_some_and(|c| c.model != route.cfg.model) {
            return Ok(false);
        }
        let base_len = base.as_ref().map(|c| c.ledger.len());
        let mut conv = base.unwrap_or_else(|| CallConv {
            call: Some(req.call),
            model: route.cfg.model.clone(),
            ledger: builder.new_ledger(),
            sent: vec![],
        });
        self.forget_withdrawn(&mut conv, &req.folder, true);
        let message = builder.transcript_message(&req.lines);
        if policy_for(&settings.llm, &route, ANSWER_TOKENS).need(&conv.ledger, &message) != CompactNeed::None
        {
            return Ok(false);
        }
        conv.ledger.append(message);
        let opts = ChatOptions {
            max_tokens: Some(1),
            temperature: None,
            session_id: route.cfg.session_id.clone(),
            single_attempt: true,
        };
        let client = self.client_for(&route.cfg);
        let (res, timing) = client.complete_timed("presend", 0, &conv.ledger, &opts, &mut |_| {}, &|| {
            !req.cancelled.load(Ordering::SeqCst)
        });
        let (prompt, cached) = res
            .as_ref()
            .ok()
            .and_then(|o| o.usage.as_ref())
            .map_or((0, 0), |u| (u.prompt_tokens, u.cached_tokens));
        let log = |outcome: &str| {
            tracing::info!(
                tokens = lowk_llm::estimate_text_tokens(chars),
                prompt_tokens = prompt,
                cached_tokens = cached,
                ms = timing.total_ms,
                outcome,
                "early send"
            )
        };
        if let Err(e) = res {
            log(if e.code == ErrorCode::LlmCancelled {
                "cancelled"
            } else {
                "failed"
            });
            return Err(e);
        }
        let mut g = self.conv.lock();
        let unchanged = match (g.as_ref(), base_len) {
            (Some(c), Some(n)) => c.call == conv.call && c.model == conv.model && c.ledger.len() == n,
            (None, None) => true,
            (Some(c), None) => c.call != conv.call,
            (None, Some(_)) => false,
        };
        if !unchanged || !commit() {
            log("discarded");
            return Ok(false);
        }
        *g = Some(conv);
        log("ok");
        Ok(true)
    }

    fn generate_inner(
        &self,
        req: &HintRequest,
        on_sources: &mut dyn FnMut(Vec<SourceRef>, u32),
        on_delta: &mut dyn FnMut(&str),
        rec: &mut AskRecord,
    ) -> Result<HintOutcome> {
        let t_route = Instant::now();
        let settings = self.env.settings.get();
        let has_images = !req.images.is_empty();
        let mut route = if has_images {
            route::resolve_vision(
                &settings.llm,
                !req.folder_allows_cloud,
                self.env.llm_key(settings.llm.provider),
                req.call.map(|c| c.to_string()),
            )?
        } else {
            self.route_for(req.folder_allows_cloud, req.call)?
        };
        let template = settings
            .templates
            .iter()
            .find(|t| t.id == req.template_id)
            .ok_or_else(|| AppError::new(ErrorCode::NotFound).with_detail("template"))?;
        route::apply_template_reasoning(&mut route.cfg, template);
        *self.last_model.lock() = route.cfg.model.clone();
        rec.provider = format!("{:?}", route.cfg.kind);
        rec.model = route.cfg.model.clone();
        rec.reasoning = route.cfg.reasoning;
        rec.route_ms = t_route.elapsed().as_millis() as u64;
        rec.delta_lines = req.delta.len();
        rec.delta_chars = req.delta.iter().map(|l| l.text.chars().count()).sum();
        rec.first_turn = req.first_turn;

        let builder = PromptBuilder::new(&route.cfg.model);
        let joins = joins_conversation(&req.template_id);
        let mut conv = {
            let g = self.conv.lock();
            match g.as_ref() {
                Some(c) if joins && c.call == req.call && c.model == route.cfg.model => c.clone(),
                Some(c) if joins && req.first_turn && c.call == req.call => {
                    let mut ledger = builder.new_ledger();
                    for m in &c.ledger.messages()[1..] {
                        ledger.append(m.clone());
                    }
                    CallConv {
                        call: req.call,
                        model: route.cfg.model.clone(),
                        ledger,
                        sent: c.sent.clone(),
                    }
                }
                _ => CallConv {
                    call: req.call,
                    model: route.cfg.model.clone(),
                    ledger: builder.new_ledger(),
                    sent: vec![],
                },
            }
        };
        self.forget_withdrawn(&mut conv, &req.folder, route.cloud);
        let edges = [prep::SEND_EDGE, prep::RETRY_EDGES[0], prep::RETRY_EDGES[1]];
        let restarted = std::cell::Cell::new(false);
        let image_ms = std::cell::Cell::new(0u64);
        let build_ms = std::cell::Cell::new(0u64);
        let build = |history: &[String], edge: u32| -> Result<(lowk_llm::BuiltTurn, Vec<SentImage>)> {
            let t_img = Instant::now();
            let mut parts = Vec::new();
            let mut sent = Vec::new();
            for (n, im) in req.images.iter().enumerate() {
                let p = if edge == prep::SEND_EDGE {
                    im.send.clone()
                } else {
                    let p = prep::prepare(&im.png, edge)?;
                    SentImage {
                        id: im.id,
                        ext: p.ext,
                        bytes: Arc::new(p.bytes),
                        width: p.width,
                        height: p.height,
                    }
                };
                parts.push(ImagePart {
                    caption: format!(
                        "screenshot {}{}",
                        n + 1,
                        if im.primary { " (primary monitor)" } else { "" }
                    ),
                    data_url: format!(
                        "data:{};base64,{}",
                        if p.ext == "png" { "image/png" } else { "image/jpeg" },
                        lowk_capture::base64(&p.bytes)
                    ),
                });
                sent.push(p);
            }
            image_ms.set(image_ms.get() + t_img.elapsed().as_millis() as u64);
            let t_build = Instant::now();
            let built = builder.build(&BuildInput {
                instruction: &template.instruction,
                typed_text: req.typed_text.as_deref(),
                my_answer: req.my_answer.as_deref(),
                pack: Some(&req.pack),
                history,
                extra_chunks: &[],
                sent_chunk_ids: if restarted.get() { &[] } else { &req.sent_chunk_ids },
                cite_docs: &req.cite_docs,
                transcript: &req.delta,
                images: &parts,
            });
            build_ms.set(build_ms.get() + t_build.elapsed().as_millis() as u64);
            Ok((built, sent))
        };
        let (mut built, mut sent_images) = build(conv.ledger.messages(), edges[0])?;

        let client = self.client_for(&route.cfg);
        let policy = policy_for(&settings.llm, &route, answer_tokens(&req.template_id));
        let room = window_for(&settings.llm, &route) - policy.hard_tokens;
        let opts = ChatOptions {
            max_tokens: Some(answer_tokens(&req.template_id).min(room as u32)),
            temperature: Some(0.1),
            session_id: route.cfg.session_id.clone(),
            single_attempt: false,
        };
        rec.max_tokens = opts.max_tokens.unwrap_or(0);
        let cancelled = req.cancelled.clone();
        let local_only = !req.folder_allows_cloud;
        let t_compact = Instant::now();
        if policy.need(&conv.ledger, &built.message) == CompactNeed::Hard {
            let sc = summary_client(&self.env, &settings, local_only);
            let summarizer = sc.as_ref().map(|c| c as &dyn ChatClient);
            let wanted = || !cancelled.load(Ordering::SeqCst);
            if let Some(l) = compact_ledger(&conv.ledger, &policy, summarizer, &wanted) {
                tracing::info!(
                    summarized = l.compactions().last().is_some_and(|e| e.summarized),
                    "ask conversation compacted inline"
                );
                conv.ledger = l;
                (built, sent_images) = build(conv.ledger.messages(), edges[0])?;
            }
            if policy.need(&conv.ledger, &built.message) == CompactNeed::Hard && conv.ledger.len() > 2 {
                conv.ledger = builder.new_ledger();
                restarted.set(true);
                (built, sent_images) = build(conv.ledger.messages(), edges[0])?;
            }
        }
        on_sources(built.sources.clone(), built.withheld);
        rec.compact_ms = t_compact.elapsed().as_millis() as u64;
        rec.image_encode_ms = image_ms.get();
        rec.prompt_build_ms = build_ms.get();
        rec.sizes = Some(built.sizes.clone());
        rec.history_msgs = conv.ledger.len();
        rec.history_chars = conv.ledger.messages().iter().map(|m| m.chars().count()).sum();
        rec.history_images = conv
            .ledger
            .messages()
            .iter()
            .filter(|m| m.contains("data:image/"))
            .count();
        rec.image_bytes = sent_images.iter().map(|i| i.bytes.len()).sum();
        let sending: Vec<_> = self.vault.read().as_ref().map_or_else(Vec::new, |v| {
            built
                .sources
                .iter()
                .map(|s| (s.clone(), shared_state(v, s, &req.folder, route.cloud)))
                .collect()
        });
        let mut attempt = 0;
        let (out, ledger) = loop {
            let mut ledger = conv.ledger.clone();
            ledger.append(built.message.clone());
            let kind = if req.my_answer.is_some() {
                "complement"
            } else {
                "ask"
            };
            rec.pre_ms = Some(rec.origin.elapsed().as_millis() as u64);
            let (res, timing) =
                client.complete_timed(kind, built.chunk_ids.len(), &ledger, &opts, on_delta, &|| {
                    !cancelled.load(Ordering::SeqCst)
                });
            rec.timing = Some(timing);
            match res {
                Err(e) if has_images && e.params.get("status").map(String::as_str) == Some("413") => {
                    attempt += 1;
                    if attempt >= edges.len() {
                        return Err(
                            AppError::new(ErrorCode::ImageTooLarge).with_detail(e.detail.unwrap_or_default())
                        );
                    }
                    (built, sent_images) = build(conv.ledger.messages(), edges[attempt])?;
                }
                r => break (r?, ledger),
            }
        };
        let mut ledger = ledger;

        ledger.append_assistant(&out.text);
        ledger.drop_images();
        let soft = policy.need(&ledger, "") != CompactNeed::None;
        conv.ledger = ledger;
        conv.sent.extend(sending);
        if joins {
            *self.conv.lock() = Some(conv);
            if soft {
                self.compact_in_background(policy, summary_client(&self.env, &settings, local_only));
            }
        }
        if !out.model.is_empty() {
            *self.last_model.lock() = out.model.clone();
        }
        Ok(HintOutcome {
            answer: out.text,
            sent_chunk_ids: built.chunk_ids,
            cite_docs: built.cite_docs,
            truncated: out.truncated,
            usage: out.usage,
            images: sent_images,
        })
    }
}

impl HintGenerator for LlmHints {
    fn generate(&self, _req: &HintRequest, _on_delta: &mut dyn FnMut(&str)) -> Result<String> {
        Err(AppError::new(ErrorCode::Unsupported).with_detail("use generate_ex"))
    }

    fn preflight(&self, folder: &FolderRef) -> Result<Preflight> {
        let folder_allows_cloud = self.folder_allows_cloud(folder);
        self.route_for(folder_allows_cloud, None).map(|r| Preflight {
            cloud: r.cloud,
            folder_allows_cloud,
        })
    }

    fn model(&self) -> String {
        self.last_model.lock().clone()
    }

    fn warm(&self, folder: &FolderRef) {
        let Ok(route) = self.route(folder, None) else {
            return;
        };
        match self.client_for(&route.cfg).warm() {
            Ok(d) => tracing::info!(ms = d.as_millis() as u64, "llm connection warm"),
            Err(e) => tracing::debug!(code = ?e.code, "llm warm-up failed"),
        }
    }

    fn keep_warm(&self, folder: &FolderRef) {
        let Ok(route) = self.route(folder, None) else {
            return;
        };
        if route.cloud && route.cfg.api_key.is_some() {
            let _ = self.client_for(&route.cfg).warm();
        }
    }

    fn presend(&self, req: &PresendRequest, commit: &dyn Fn() -> bool) -> Result<bool> {
        self.presend_inner(req, commit)
    }

    fn generate_ex(
        &self,
        req: &HintRequest,
        on_sources: &mut dyn FnMut(Vec<SourceRef>, u32),
        on_delta: &mut dyn FnMut(&str),
    ) -> Result<HintOutcome> {
        let mut rec = AskRecord::new(req);
        let res = self.generate_inner(req, on_sources, on_delta, &mut rec);
        match &res {
            Ok(_) => rec.log("ok"),
            Err(e) if e.code == ErrorCode::LlmCancelled => rec.log("cancelled"),
            Err(e) => rec.log(&format!("{:?}", e.code)),
        }
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::m2::StaticKey;
    use lowk_llm::mock::{MockServer, Reply};
    use lowk_platform::download::ModelStore;
    use lowk_store::FileSettingsStore;
    use std::sync::atomic::AtomicBool;

    struct Rig {
        dir: std::path::PathBuf,
        hints: LlmHints,
        settings: Arc<FileSettingsStore>,
        vault: Vault,
    }
    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    struct Quiet;
    impl EventSink for Quiet {
        fn emit(&self, _ev: AppEvent) {}
    }

    fn rig(name: &str, base_url: String) -> Rig {
        rig_with_key(name, base_url, Some("sk-test"))
    }

    fn rig_with_key(name: &str, base_url: String, key: Option<&str>) -> Rig {
        let dir = std::env::temp_dir().join(format!("lowk-hints-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data")).unwrap();
        let settings = Arc::new(FileSettingsStore::open(&dir.join("data")).unwrap());
        settings
            .patch(SettingsPatch(
                serde_json::json!({ "llm": { "base_url": base_url } }),
            ))
            .unwrap();
        let env = Env {
            settings: settings.clone() as Arc<dyn SettingsStore>,
            sink: Arc::new(Quiet),
            keys: Arc::new(StaticKey(key.map(Into::into))),
            models: ModelStore::new(dir.join("models")),
            embed_worker: None,
        };
        let vault = Vault::open(&dir.join("vault")).unwrap();
        let hints = LlmHints::new(env, Arc::new(RwLock::new(Some(vault.clone()))));
        Rig {
            dir,
            hints,
            settings,
            vault,
        }
    }

    fn sent_of(px: &[u8], w: u32, h: u32, id: u64) -> SentImage {
        let p = lowk_capture::prep::prepare_rgba(px, w, h, prep::SEND_EDGE).unwrap();
        SentImage {
            id,
            ext: p.ext,
            bytes: Arc::new(p.bytes),
            width: p.width,
            height: p.height,
        }
    }

    fn shot(id: u64) -> QueuedImage {
        let (w, h) = (2000u32, 1000u32);
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                px.extend_from_slice(&[(x % 251) as u8, (y % 241) as u8, ((x * y) % 239) as u8, 255]);
            }
        }
        QueuedImage {
            id,
            index: 0,
            primary: true,
            width: w,
            height: h,
            png: Arc::new(lowk_capture::encode_png(&px, w, h).unwrap()),
            send: sent_of(&px, w, h, id),
        }
    }

    fn request(folder: FolderRef, images: Vec<QueuedImage>) -> HintRequest {
        HintRequest {
            qa_id: Ulid::new(),
            template_id: TEMPLATE_BRIEF.into(),
            question: "q".into(),
            typed_text: Some("Какой ответ на тест?".into()),
            delta: vec![],
            pack: ContextPack::default(),
            cite_docs: vec![],
            first_turn: true,
            sent_chunk_ids: vec![],
            folder,
            folder_allows_cloud: true,
            call: Some(Ulid::new()),
            cancelled: Arc::new(AtomicBool::new(false)),
            my_answer: None,
            images,
            vision_template: false,
            phases: Default::default(),
        }
    }

    fn run(r: &Rig, req: &HintRequest) -> Result<HintOutcome> {
        let mut req = req.clone();
        req.folder_allows_cloud &= r.hints.folder_allows_cloud(&req.folder);
        r.hints.generate_ex(&req, &mut |_, _| {}, &mut |_| {})
    }

    fn image_parts(j: &serde_json::Value) -> Vec<String> {
        j["messages"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["content"].as_array().cloned().unwrap_or_default())
            .filter(|p| p["type"] == "image_url")
            .map(|p| p["image_url"]["url"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn screenshots_go_out_as_image_url_parts_on_the_default_model() {
        let srv = MockServer::start(|_, _| Reply::answer(&["42"]));
        let r = rig("img", srv.base_url());
        let out = run(&r, &request(FolderRef::Unsorted, vec![shot(1), shot(2)])).unwrap();
        assert_eq!(out.images.len(), 2);
        assert_eq!(out.images[0].id, 1);
        let reqs = srv.chat_requests();
        assert_eq!(reqs.len(), 1);
        let j = reqs[0].json();
        assert_eq!(j["model"], lowk_types::LlmSettings::default().model);
        let parts = image_parts(&j);
        assert_eq!(parts.len(), 2);
        assert!(parts.iter().all(|u| u.starts_with("data:image/")));
        let last = j["messages"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(last["role"], "user");
        assert_eq!(last["content"][0]["type"], "text");
        assert!(last["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Какой ответ на тест?"));
        assert!(j["messages"][0]["content"].is_string() || j["messages"][0]["content"][0]["type"] == "text");
    }

    #[test]
    fn first_build_uses_the_precomputed_image_without_decoding_the_png() {
        let srv = MockServer::start(|_, _| Reply::answer(&["42"]));
        let r = rig("pre", srv.base_url());
        let mut im = shot(1);
        im.png = Arc::new(vec![0, 1, 2]);
        let out = run(&r, &request(FolderRef::Unsorted, vec![im.clone()])).unwrap();
        assert_eq!(out.images[0].bytes, im.send.bytes);
        let j = srv.chat_requests()[0].json();
        assert_eq!(image_parts(&j).len(), 1);
    }

    #[test]
    fn a_text_only_ask_sends_no_images_and_keeps_the_chat_model() {
        let srv = MockServer::start(|_, _| Reply::answer(&["ok"]));
        let r = rig("txt", srv.base_url());
        let out = run(&r, &request(FolderRef::Unsorted, vec![])).unwrap();
        assert!(out.images.is_empty());
        let j = srv.chat_requests()[0].json();
        assert_eq!(j["model"], DEFAULT_LLM_MODEL_PINNED);
        assert!(image_parts(&j).is_empty());
    }

    #[test]
    fn a_vision_capable_chat_model_answers_images_itself() {
        let srv = MockServer::start(|_, _| Reply::answer(&["ok"]));
        let r = rig("own", srv.base_url());
        r.settings
            .patch(SettingsPatch(
                serde_json::json!({ "llm": { "model": "google/gemini-2.5-flash" } }),
            ))
            .unwrap();
        run(&r, &request(FolderRef::Unsorted, vec![shot(1)])).unwrap();
        assert_eq!(srv.chat_requests()[0].json()["model"], "google/gemini-2.5-flash");
    }

    #[test]
    fn local_only_folder_refuses_screenshots_without_touching_the_network() {
        let srv = MockServer::start(|_, _| Reply::answer(&["leak"]));
        let r = rig("local", srv.base_url());
        let f = r
            .vault
            .create_folder(NewFolder {
                title: "secret".into(),
                allow_cloud: false,
                instructions: String::new(),
            })
            .unwrap()
            .id;
        r.settings
            .patch(SettingsPatch(serde_json::json!({
                "llm": { "local_base_url": "http://127.0.0.1:9/v1", "local_model": "qwen3" }
            })))
            .unwrap();
        let e = run(&r, &request(f, vec![shot(1)])).unwrap_err();
        assert_eq!(e.code, ErrorCode::ImageLocalOnly);
        assert!(srv.requests().is_empty(), "nothing reached the cloud server");
    }

    #[test]
    fn too_large_retries_once_smaller_then_succeeds() {
        let srv = MockServer::scripted(vec![
            Reply::json(413, r#"{"error":{"message":"payload too large"}}"#),
            Reply::answer(&["fine"]),
        ]);
        let r = rig("413", srv.base_url());
        let out = run(&r, &request(FolderRef::Unsorted, vec![shot(1)])).unwrap();
        assert_eq!(out.answer, "fine");
        let reqs = srv.chat_requests();
        assert_eq!(reqs.len(), 2);
        let (a, b) = (
            image_parts(&reqs[0].json())[0].len(),
            image_parts(&reqs[1].json())[0].len(),
        );
        assert!(b < a, "second attempt is smaller ({b} < {a})");
        assert!(out.images[0].width <= 1024);
    }

    #[test]
    fn too_large_after_every_downscale_is_a_clear_error() {
        let srv = MockServer::start(|_, _| Reply::json(413, r#"{"error":{"message":"too big"}}"#));
        let r = rig("413x", srv.base_url());
        let e = run(&r, &request(FolderRef::Unsorted, vec![shot(1)])).unwrap_err();
        assert_eq!(e.code, ErrorCode::ImageTooLarge);
        assert_eq!(srv.chat_requests().len(), 3);
    }

    fn is_summary_call(j: &serde_json::Value) -> bool {
        j["messages"][0]["content"]
            .as_str()
            .is_some_and(|c| c.contains("compress the earlier part"))
    }

    fn asks(srv: &MockServer) -> Vec<serde_json::Value> {
        srv.chat_requests()
            .iter()
            .map(|r| r.json())
            .filter(|j| !is_summary_call(j))
            .collect()
    }

    fn summaries(srv: &MockServer) -> usize {
        srv.chat_requests()
            .iter()
            .filter(|r| is_summary_call(&r.json()))
            .count()
    }

    fn ask_n(r: &Rig, folder: FolderRef, call: Ulid, from: usize, n: usize) {
        for i in from..from + n {
            let mut q = request(folder.clone(), vec![]);
            q.call = Some(call);
            q.first_turn = i == 0;
            q.typed_text = Some(format!("question number {i} {}", "w".repeat(1200)));
            run(r, &q).unwrap();
            r.hints.wait_compaction();
        }
    }

    fn mock_with_summary(fail_summary: bool) -> MockServer {
        MockServer::start(move |req, _| {
            if is_summary_call(&req.json()) {
                if fail_summary {
                    Reply::json(400, r#"{"error":{"message":"nope"}}"#)
                } else {
                    Reply::answer(&["SUMMARY OF THE EARLY CALL"])
                }
            } else {
                Reply::answer(&["an answer"])
            }
        })
    }

    fn set_window(r: &Rig, tokens: u32) {
        r.settings
            .patch(SettingsPatch(
                serde_json::json!({ "llm": { "ask_context_tokens": tokens } }),
            ))
            .unwrap();
    }

    #[test]
    fn below_the_budget_the_prefix_only_grows() {
        let srv = mock_with_summary(false);
        let r = rig("cmp-none", srv.base_url());
        ask_n(&r, FolderRef::Unsorted, Ulid::new(), 0, 4);
        assert_eq!(summaries(&srv), 0);
        let a = asks(&srv);
        assert!(a
            .iter()
            .all(|j| j["temperature"].as_f64().is_some_and(|t| t < 0.2)));
        for w in a.windows(2) {
            let (p, n) = (
                w[0]["messages"].as_array().unwrap(),
                w[1]["messages"].as_array().unwrap(),
            );
            assert_eq!(p[..], n[..p.len()], "earlier messages byte-identical");
            assert_eq!(n[p.len()]["role"], "assistant");
        }
        assert!(r.hints.compactions().is_empty());
    }

    #[test]
    fn crossing_the_soft_budget_compacts_in_the_background_and_keeps_recent_turns() {
        let srv = mock_with_summary(false);
        let r = rig("cmp-soft", srv.base_url());
        set_window(&r, 6000);
        let call = Ulid::new();
        ask_n(&r, FolderRef::Unsorted, call, 0, 9);
        assert!(summaries(&srv) >= 1, "the threshold triggered a summary call");
        let ev = r.hints.compactions();
        assert!(
            !ev.is_empty()
                && ev
                    .iter()
                    .all(|e| e.summarized && e.tokens_after < e.tokens_before)
        );
        ask_n(&r, FolderRef::Unsorted, call, 9, 1);
        let last = asks(&srv).pop().unwrap();
        let m = last["messages"].as_array().unwrap();
        let first = asks(&srv)[0]["messages"].clone();
        assert_eq!(m[0], first[0], "system prompt unchanged");
        assert_eq!(m[1], first[1], "first turn (folder context) unchanged");
        assert!(m[2]["content"]
            .as_str()
            .unwrap()
            .contains("SUMMARY OF THE EARLY CALL"));
        let text = serde_json::to_string(&m[3..]).unwrap();
        assert!(text.contains("question number 8 ") && text.contains("question number 9 "));
        assert!(
            !text.contains("question number 1 "),
            "old turns were folded into the summary"
        );
        let compactions = r.hints.compactions().len();
        ask_n(&r, FolderRef::Unsorted, call, 10, 1);
        let (a, b) = {
            let v = asks(&srv);
            (
                v[v.len() - 2]["messages"].clone(),
                v[v.len() - 1]["messages"].clone(),
            )
        };
        let (a, b) = (a.as_array().unwrap(), b.as_array().unwrap());
        if r.hints.compactions().len() == compactions && b[2]["content"] == a[2]["content"] {
            assert_eq!(a[..], b[..a.len()]);
        }
    }

    #[test]
    fn stop_during_compaction_returns_at_once_and_keeps_the_history() {
        let srv = MockServer::start(|req, _| {
            if is_summary_call(&req.json()) {
                Reply::Hang
            } else {
                Reply::answer(&["an answer"])
            }
        });
        let r = rig("cmp-stop", srv.base_url());
        let call = Ulid::new();
        ask_n(&r, FolderRef::Unsorted, call, 0, 8);
        set_window(&r, 3000);
        let history = || r.hints.conv.lock().as_ref().unwrap().ledger.messages().to_vec();
        let before = history();
        let mut q = request(FolderRef::Unsorted, vec![]);
        q.call = Some(call);
        q.first_turn = false;
        let stop = q.cancelled.clone();
        let pressed = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let t = std::time::Instant::now();
        let got = run(&r, &q).map(|o| o.answer).map_err(|e| e.code);
        pressed.join().unwrap();
        assert!(t.elapsed().as_secs() < 5, "{:?}", t.elapsed());
        assert_eq!(got, Err(ErrorCode::LlmCancelled));
        assert_eq!(history(), before);
        assert!(r.hints.compactions().is_empty());
        assert!(summaries(&srv) >= 1, "compaction was under way");
    }

    #[test]
    fn a_detected_model_picked_on_the_first_visit_answers_asks_and_summaries() {
        let srv = MockServer::start(|_, _| Reply::answer(&["an answer"]));
        let r = rig_with_key("detect", "https://openrouter.ai/api/v1".into(), None);
        for patch in [
            serde_json::json!({ "llm": { "provider": "lmstudio" } }),
            serde_json::json!({ "llm": { "local_base_url": srv.base_url(), "local_model": "qwen3" } }),
        ] {
            r.settings.patch(SettingsPatch(patch)).unwrap();
        }
        run(&r, &request(FolderRef::Unsorted, vec![])).unwrap();
        let summary = route::resolve(&r.settings.get().llm, false, None, &Purpose::Summary).unwrap();
        lowk_llm::CloudLlm::new(summary.cfg).test_key().unwrap();
        let sent = srv.chat_requests();
        assert_eq!(sent.len(), 2);
        assert!(sent.iter().all(|q| q.json()["model"] == "qwen3"));
    }

    #[test]
    fn a_local_only_ask_never_reuses_a_client_that_was_not_local_only() {
        let r = rig("cache", "http://127.0.0.1:9/v1".into());
        let open = lowk_llm::LlmConfig::new(lowk_llm::ProviderKind::Custom, "http://127.0.0.1:9/v1", "m");
        let mut closed = open.clone();
        closed.local_only = true;
        assert!(!r.hints.client_for(&open).config().local_only);
        assert!(r.hints.client_for(&closed).config().local_only);
    }

    #[test]
    fn a_failed_summary_falls_back_to_truncation_and_the_ask_still_works() {
        let srv = mock_with_summary(true);
        let r = rig("cmp-fail", srv.base_url());
        set_window(&r, 6000);
        let call = Ulid::new();
        ask_n(&r, FolderRef::Unsorted, call, 0, 10);
        let ev = r.hints.compactions();
        assert!(
            !ev.is_empty() && ev.iter().all(|e| !e.summarized),
            "truncated, not summarised"
        );
        let last = asks(&srv).pop().unwrap();
        let text = serde_json::to_string(&last["messages"]).unwrap();
        assert!(text.contains("omitted to fit the context window"));
        assert!(text.contains("question number 9 "));
    }

    #[test]
    fn local_only_compaction_never_reaches_the_cloud() {
        let cloud = MockServer::start(|_, _| Reply::answer(&["LEAK"]));
        let local = mock_with_summary(false);
        let r = rig("cmp-local", cloud.base_url());
        let f = r
            .vault
            .create_folder(NewFolder {
                title: "secret".into(),
                allow_cloud: false,
                instructions: String::new(),
            })
            .unwrap()
            .id;
        r.settings
            .patch(SettingsPatch(serde_json::json!({
                "llm": { "local_base_url": local.base_url(), "local_model": "qwen3", "ask_context_tokens": 6000 }
            })))
            .unwrap();
        ask_n(&r, f, Ulid::new(), 0, 9);
        assert!(cloud.requests().is_empty(), "nothing reached the cloud server");
        assert!(summaries(&local) >= 1, "the local model summarised");
        assert!(asks(&local).iter().all(|j| j["model"] == "qwen3"));
        assert!(!r.hints.compactions().is_empty());
    }

    #[test]
    fn a_local_only_folder_without_a_local_model_is_refused_not_compacted_in_the_cloud() {
        let cloud = MockServer::start(|_, _| Reply::answer(&["LEAK"]));
        let r = rig("cmp-none-local", cloud.base_url());
        let f = r
            .vault
            .create_folder(NewFolder {
                title: "secret".into(),
                allow_cloud: false,
                instructions: String::new(),
            })
            .unwrap()
            .id;
        assert_eq!(
            run(&r, &request(f, vec![])).unwrap_err().code,
            ErrorCode::LocalOnlyBlocked
        );
        assert!(cloud.requests().is_empty());
    }

    #[test]
    fn keeping_the_connection_warm_sends_one_cheap_get_and_only_with_a_key() {
        let srv = MockServer::start(|_, _| Reply::json(200, "{}"));
        let r = rig("keep", srv.base_url());
        r.hints.keep_warm(&FolderRef::Unsorted);
        let reqs = srv.requests();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].method, "GET");
        assert!(srv.chat_requests().is_empty());

        let none = MockServer::start(|_, _| Reply::json(200, "{}"));
        let r = rig_with_key("keep-nokey", none.base_url(), None);
        r.hints.keep_warm(&FolderRef::Unsorted);
        assert!(none.requests().is_empty(), "no key, no traffic");
    }

    #[test]
    fn keeping_warm_never_contacts_the_cloud_for_a_local_only_folder() {
        let cloud = MockServer::start(|_, _| Reply::json(200, "{}"));
        let r = rig("keep-local", cloud.base_url());
        let f = r
            .vault
            .create_folder(NewFolder {
                title: "secret".into(),
                allow_cloud: false,
                instructions: String::new(),
            })
            .unwrap()
            .id;
        r.hints.keep_warm(&f);
        assert!(cloud.requests().is_empty());
    }

    #[test]
    fn the_folder_decision_made_before_the_ask_is_the_one_that_applies() {
        let cloud = MockServer::start(|_, _| Reply::answer(&["LEAK"]));
        let r = rig("decision", cloud.base_url());
        let f = r
            .vault
            .create_folder(NewFolder {
                title: "open".into(),
                allow_cloud: true,
                instructions: String::new(),
            })
            .unwrap()
            .id;
        assert!(r.hints.preflight(&f).unwrap().folder_allows_cloud);
        let mut req = request(f, vec![]);
        req.folder_allows_cloud = false;
        let e = r
            .hints
            .generate_ex(&req, &mut |_, _| {}, &mut |_| {})
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::LocalOnlyBlocked);
        assert!(cloud.requests().is_empty());
    }

    #[test]
    fn preflight_reports_a_private_folder_as_not_allowing_the_cloud() {
        let r = rig("pre-private", "http://127.0.0.1:9/v1".into());
        let f = r
            .vault
            .create_folder(NewFolder {
                title: "secret".into(),
                allow_cloud: false,
                instructions: String::new(),
            })
            .unwrap()
            .id;
        assert_eq!(
            r.hints.preflight(&f).unwrap_err().code,
            ErrorCode::LocalOnlyBlocked
        );
        assert!(!r.hints.folder_allows_cloud(&f));
        assert!(r.hints.folder_allows_cloud(&FolderRef::Unsorted));
    }

    fn lines(from: u64, n: u64) -> Vec<TranscriptLine> {
        (from..from + n)
            .map(|i| TranscriptLine {
                seq: i,
                stream: if i % 2 == 0 { Stream::Me } else { Stream::System },
                offset_s: i as u32,
                text: format!("реплика номер {i} {}", "слово ".repeat(40)),
                is_final: true,
                correction: false,
            })
            .collect()
    }

    fn early(call: CallId, folder: FolderRef, l: Vec<TranscriptLine>) -> PresendRequest {
        PresendRequest {
            call,
            folder,
            lines: l,
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    fn early_requests(srv: &MockServer) -> Vec<serde_json::Value> {
        srv.chat_requests().iter().map(|r| r.json()).collect()
    }

    #[test]
    fn the_ask_after_an_early_send_continues_the_same_prefix_and_never_stores_the_one_token_reply() {
        let srv = MockServer::start(|_, _| Reply::answer(&["X"]));
        let r = rig("early", srv.base_url());
        let call = Ulid::new();
        assert!(r
            .hints
            .presend(&early(call, FolderRef::Unsorted, lines(0, 6)), &|| true)
            .unwrap());
        assert!(r
            .hints
            .presend(&early(call, FolderRef::Unsorted, lines(6, 6)), &|| true)
            .unwrap());
        let mut ask = request(FolderRef::Unsorted, vec![]);
        ask.call = Some(call);
        ask.delta = lines(12, 1);
        run(&r, &ask).unwrap();
        let reqs = early_requests(&srv);
        assert_eq!(reqs.len(), 3);
        assert_eq!(reqs[0]["max_tokens"], 1);
        assert_eq!(reqs[1]["max_tokens"], 1);
        let (p0, p1, a) = (
            reqs[0]["messages"].as_array().unwrap(),
            reqs[1]["messages"].as_array().unwrap(),
            reqs[2]["messages"].as_array().unwrap(),
        );
        assert_eq!((p0.len(), p1.len(), a.len()), (2, 3, 4));
        assert_eq!(p0[..], p1[..p0.len()]);
        assert_eq!(
            p1[..],
            a[..p1.len()],
            "byte-identical prefix up to the early-sent part"
        );
        let text = a[3]["content"].as_str().unwrap();
        assert!(
            text.contains("номер 12 ") && !text.contains("номер 11 "),
            "only the tail is sent"
        );
        assert!(
            a.iter().all(|m| m["role"] != "assistant"),
            "the 1-token reply is not kept"
        );
        assert!(a[1]["content"].as_str().unwrap().contains("номер 0 "));
    }

    #[test]
    fn an_early_send_never_reaches_the_cloud_for_a_local_only_folder_or_without_a_key() {
        let cloud = MockServer::start(|_, _| Reply::answer(&["X"]));
        let r = rig("early-local", cloud.base_url());
        let f = r
            .vault
            .create_folder(NewFolder {
                title: "secret".into(),
                allow_cloud: false,
                instructions: String::new(),
            })
            .unwrap()
            .id;
        assert!(!r
            .hints
            .presend(&early(Ulid::new(), f, lines(0, 6)), &|| true)
            .unwrap());
        let none = MockServer::start(|_, _| Reply::answer(&["X"]));
        let r = rig_with_key("early-nokey", none.base_url(), None);
        let res = r
            .hints
            .presend(&early(Ulid::new(), FolderRef::Unsorted, lines(0, 6)), &|| true);
        assert!(!res.unwrap(), "no key and no choice of cloud AI is not a failure");
        assert!(cloud.requests().is_empty() && none.requests().is_empty());
    }

    #[test]
    fn a_small_part_is_held_back_and_a_refused_commit_leaves_the_conversation_untouched() {
        let srv = MockServer::start(|_, _| Reply::answer(&["X"]));
        let r = rig("early-small", srv.base_url());
        let call = Ulid::new();
        assert!(!r
            .hints
            .presend(
                &early(call, FolderRef::Unsorted, lines(0, 1)[..1].to_vec()),
                &|| true
            )
            .unwrap());
        assert!(
            srv.chat_requests().is_empty(),
            "too little text to be worth a request"
        );
        assert!(!r
            .hints
            .presend(&early(call, FolderRef::Unsorted, lines(0, 6)), &|| false)
            .unwrap());
        let mut ask = request(FolderRef::Unsorted, vec![]);
        ask.call = Some(call);
        ask.delta = lines(0, 6);
        run(&r, &ask).unwrap();
        let a = early_requests(&srv).pop().unwrap();
        assert_eq!(
            a["messages"].as_array().unwrap().len(),
            2,
            "the refused part is not in the history"
        );
    }

    #[test]
    fn a_cancelled_early_send_fails_without_touching_the_conversation() {
        let srv = MockServer::start(|_, _| Reply::answer(&["X"]));
        let r = rig("early-cancel", srv.base_url());
        let req = early(Ulid::new(), FolderRef::Unsorted, lines(0, 6));
        req.cancelled.store(true, Ordering::SeqCst);
        assert_eq!(
            r.hints.presend(&req, &|| true).unwrap_err().code,
            ErrorCode::LlmCancelled
        );
        assert!(r.hints.conv.lock().is_none());
    }

    #[test]
    fn a_model_change_does_not_pay_for_an_early_send_that_is_thrown_away() {
        let srv = MockServer::start(|_, _| Reply::answer(&["ok"]));
        let r = rig("early-model", srv.base_url());
        let call = Ulid::new();
        let mut ask = request(FolderRef::Unsorted, vec![]);
        ask.call = Some(call);
        run(&r, &ask).unwrap();
        r.settings
            .patch(SettingsPatch(
                serde_json::json!({ "llm": { "model": "google/gemini-2.5-flash" } }),
            ))
            .unwrap();
        assert!(!r
            .hints
            .presend(&early(call, FolderRef::Unsorted, lines(0, 6)), &|| true)
            .unwrap());
        assert_eq!(srv.chat_requests().len(), 1, "paid for nothing");
    }

    #[test]
    fn a_line_sent_again_after_a_correction_is_marked_in_the_prompt() {
        let clock = SessionClock {
            t0_mono: 0,
            t0_wall_ms: 0,
        };
        let heard = SttEvent {
            stream: Stream::System,
            utt: 1,
            rev: 0,
            kind: SttKind::Final,
            text: "Что такое сиджем?".into(),
            lang: None,
            lang_src: None,
            t_start_ns: 5_000_000_000,
            t_audio_end_ns: 6_000_000_000,
            t_emit_ns: 6_000_000_000,
        };
        let mut buf = lowk_session::TranscriptBuf::default();
        let builder = PromptBuilder::new("deepseek/x");
        buf.apply(&heard, &clock);
        let first = buf.snapshot_for_ask(0);
        assert!(!builder.transcript_message(&first).contains("(correction)"));
        buf.mark_sent(&first);
        buf.apply(
            &SttEvent {
                rev: 1,
                text: "Что такое CJM?".into(),
                ..heard
            },
            &clock,
        );
        let again = builder.transcript_message(&buf.snapshot_for_ask(buf.next_seq()));
        assert!(
            again.contains("[00:00:05] Other (correction): Что такое CJM?"),
            "{again}"
        );
    }

    #[test]
    fn the_room_kept_for_the_answer_is_the_room_the_request_asks_for() {
        let srv = MockServer::start(|_, _| Reply::answer(&["ok"]));
        let r = rig("reserve", srv.base_url());
        r.settings
            .patch(SettingsPatch(
                serde_json::json!({ "llm": { "ask_context_tokens": 16000 } }),
            ))
            .unwrap();
        let call = Ulid::new();
        let mut ask = request(FolderRef::Unsorted, vec![]);
        ask.call = Some(call);
        ask.typed_text = Some("а".repeat(20_000));
        run(&r, &ask).unwrap();
        ask.first_turn = false;
        ask.template_id = TEMPLATE_LIVE_CODE.into();
        ask.typed_text = Some("б".repeat(15_000));
        run(&r, &ask).unwrap();
        let second = &early_requests(&srv)[1];
        assert_eq!(second["max_tokens"], 4096);
        assert_eq!(
            second["messages"].as_array().unwrap().len(),
            2,
            "the earlier turn does not fit beside a 4096 token answer"
        );
    }

    const LIMIT: &str = "Отвечай только по документам.";

    fn folder_pack() -> ContextPack {
        ContextPack {
            instructions: Some(ContextChunk {
                id: "folder".into(),
                kind: ChunkKind::Doc,
                text: LIMIT.into(),
                source: "folder".into(),
                heading_path: vec![],
                page: None,
                score: 1.0,
                source_ref: SourceRef {
                    kind: RefKind::Instructions,
                    id: Ulid::new(),
                    folder: FolderRef::Unsorted,
                    title: "folder".into(),
                    at_s: None,
                    page: None,
                    heading_path: vec![],
                    chunk_id: None,
                    pinned: true,
                    cite: None,
                },
                pinned: true,
                tokens: 10,
            }),
            ..Default::default()
        }
    }

    const PRICE: &str = "СЕКРЕТНЫЙ-ПРАЙС";

    struct Live {
        srv: MockServer,
        r: Rig,
        ask: HintRequest,
        sources: Vec<SourceRef>,
    }

    impl Live {
        fn new(name: &str) -> Self {
            let srv = MockServer::start(|_, _| Reply::answer(&["ok"]));
            let r = rig(name, srv.base_url());
            r.settings
                .patch(SettingsPatch(
                    serde_json::json!({ "llm": { "ask_context_tokens": 16000 } }),
                ))
                .unwrap();
            let (at, id) = client_folder(&r);
            let price = add_doc(&r, &at, "price", PRICE, true);
            let mut ask = request(at, vec![]);
            ask.pack = folder_pack();
            ask.pack.instructions.as_mut().unwrap().source_ref.id = id;
            ask.pack.pinned = vec![piece(RefKind::Doc, price, PRICE, true)];
            Self {
                srv,
                r,
                ask,
                sources: vec![],
            }
        }

        fn model(&self, model: &str) {
            self.r
                .settings
                .patch(SettingsPatch(serde_json::json!({ "llm": { "model": model } })))
                .unwrap();
        }

        fn early(&self) {
            let call = self.ask.call.unwrap();
            assert!(self
                .r
                .hints
                .presend(&early(call, self.ask.folder.clone(), lines(0, 6)), &|| true)
                .unwrap());
        }

        fn ask(&mut self, typed: String) {
            self.ask.typed_text = Some(typed);
            let mut req = self.ask.clone();
            req.folder_allows_cloud &= self.r.hints.folder_allows_cloud(&req.folder);
            let sources = &mut self.sources;
            let out = self
                .r
                .hints
                .generate_ex(&req, &mut |s, _| *sources = s, &mut |_| {})
                .unwrap();
            self.r.hints.wait_compaction();
            self.ask.first_turn = false;
            self.ask.images = vec![];
            self.ask.sent_chunk_ids.extend(out.sent_chunk_ids);
            self.ask.cite_docs = out.cite_docs;
        }

        fn long(&mut self, chars: usize) {
            self.ask("а".repeat(chars));
        }

        fn withdraw(&mut self) {
            let pinned = self.ask.pack.pinned[0].source_ref.id;
            self.r.vault.delete_doc(&pinned).unwrap();
            self.ask.pack.pinned.clear();
        }

        fn last(&self) -> serde_json::Value {
            early_requests(&self.srv)
                .into_iter()
                .rev()
                .find(|r| r["max_tokens"] == 1024)
                .unwrap()
        }

        fn check(&self, case: &str, price: usize) {
            let j = self.last();
            let messages = j["messages"].as_array().unwrap();
            let text = j["messages"].to_string();
            assert_eq!(text.matches(LIMIT).count(), 1, "{case}: the folder limit");
            assert_eq!(text.matches(PRICE).count(), price, "{case}: the pinned file");
            let size: usize = messages
                .iter()
                .map(|m| lowk_llm::estimate_message_tokens(&m.to_string()))
                .sum();
            assert!(size <= 12_576, "{case}: {size} tokens do not fit");
        }

        fn compacted(&self) -> bool {
            !self.r.hints.compactions().is_empty()
        }
    }

    type Case = (&'static str, fn(&mut Live) -> usize);

    #[test]
    fn every_request_holds_the_folder_context_of_now_exactly_once() {
        let cases: [Case; 11] = [
            ("early send", |l| {
                l.early();
                l.ask("q".into());
                l.ask("q".into());
                1
            }),
            ("background compaction", |l| {
                l.early();
                l.ask("q".into());
                l.withdraw();
                (0..10).for_each(|_| l.long(6_000));
                assert!(l.compacted());
                0
            }),
            ("inline compaction", |l| {
                l.early();
                (0..5).for_each(|_| l.long(5_000));
                l.withdraw();
                assert!(!l.compacted());
                l.long(16_000);
                assert!(l.compacted());
                0
            }),
            ("restart", |l| {
                l.long(20_000);
                l.withdraw();
                l.long(25_000);
                assert_eq!(l.last()["messages"].as_array().unwrap().len(), 2, "restarted");
                assert!(l.sources.iter().any(|s| s.kind == RefKind::Instructions));
                0
            }),
            ("large instructions after compaction", |l| {
                l.ask.pack.instructions.as_mut().unwrap().text = format!("{LIMIT}{}", "я".repeat(14_000));
                l.early();
                (0..4).for_each(|_| l.long(1_000));
                l.withdraw();
                l.long(24_000);
                0
            }),
            ("model change", |l| {
                l.ask("q".into());
                l.withdraw();
                l.model("google/gemini-2.5-flash");
                l.ask("q".into());
                0
            }),
            ("model change with an early send", |l| {
                l.early();
                l.ask("q".into());
                l.withdraw();
                l.model("google/gemini-2.5-flash");
                l.ask("q".into());
                0
            }),
            ("screenshot to a model that reads images", |l| {
                l.ask("q".into());
                l.ask.images = vec![shot(1)];
                l.ask("q".into());
                assert_eq!(l.last()["model"], lowk_types::LlmSettings::default().model);
                assert_eq!(l.last()["messages"].as_array().unwrap().len(), 4);
                1
            }),
            ("screenshot sent to another model", |l| {
                l.model("deepseek/deepseek-v4-pro");
                l.ask("q".into());
                l.withdraw();
                l.ask.images = vec![shot(1)];
                l.ask("q".into());
                assert_eq!(l.last()["model"], lowk_types::DEFAULT_VISION_MODEL);
                l.check("screenshot", 0);
                0
            }),
            ("text after a screenshot sent to another model", |l| {
                l.model("deepseek/deepseek-v4-pro");
                l.ask("q".into());
                l.ask.images = vec![shot(1)];
                l.ask("q".into());
                l.withdraw();
                l.ask("q".into());
                assert_eq!(l.last()["model"], "deepseek/deepseek-v4-pro");
                0
            }),
            ("folder switched to local-only", |l| {
                l.r.settings
                    .patch(SettingsPatch(serde_json::json!({
                        "llm": { "local_base_url": l.srv.base_url(), "local_model": "qwen3" }
                    })))
                    .unwrap();
                l.ask("q".into());
                l.ask.folder_allows_cloud = false;
                l.ask("q".into());
                assert_eq!(l.last()["model"], "qwen3");
                1
            }),
        ];
        for (i, (name, steps)) in cases.into_iter().enumerate() {
            let mut live = Live::new(&format!("folder-{i}"));
            let price = steps(&mut live);
            live.check(name, price);
        }
    }

    #[test]
    fn edited_folder_instructions_are_the_only_ones_in_the_request() {
        let mut l = Live::new("folder-edit");
        let FolderRef::User(folder) = l.ask.folder else {
            panic!("a user folder")
        };
        let mut old = LIMIT.to_string();
        l.ask("q".into());
        for text in ["Отвечай <кратко> \"и\" по делу.\nБез вступлений.", LIMIT]
        {
            let patch = lowk_store::FolderPatch {
                instructions: Some(text.into()),
                ..Default::default()
            };
            l.r.vault.update_folder(&folder, patch).unwrap();
            l.ask.pack.instructions.as_mut().unwrap().text = text.into();
            l.ask("q".into());
            l.ask("q".into());
            let sent: Vec<String> = l.last()["messages"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|m| m["role"] == "user")
                .filter_map(|m| m["content"].as_str().map(Into::into))
                .collect();
            let holding: Vec<&String> = sent.iter().filter(|m| m.contains("<folder n=")).collect();
            assert_eq!(holding.len(), 1, "{sent:?}");
            assert!(holding[0].contains(&format!(">\n{text}\n</folder>")), "{sent:?}");
            assert!(!sent.iter().any(|m| m.contains(&format!(">\n{old}\n</folder>"))));
            old = text.into();
        }
    }

    const FOUND: &str = "НАЙДЕННЫЙ-ОТРЫВОК";

    struct Filed {
        srv: MockServer,
        r: Rig,
        ask: HintRequest,
        folder: Ulid,
        pinned: Ulid,
        found: Ulid,
    }

    fn add_doc(r: &Rig, folder: &FolderRef, name: &str, text: &str, pin: bool) -> Ulid {
        let src = r.dir.join(format!("{name}.txt"));
        std::fs::write(&src, name).unwrap();
        let id = r
            .vault
            .add_doc(&NewDocument {
                folder: folder.clone(),
                source_path: src.display().to_string(),
                title: None,
                pin,
                on_duplicate: DupAction::Reject,
            })
            .unwrap()
            .id;
        r.vault.save_doc_md(&id, text).unwrap();
        id
    }

    fn client_folder(r: &Rig) -> (FolderRef, Ulid) {
        let at = r
            .vault
            .create_folder(NewFolder {
                title: "Client".into(),
                allow_cloud: true,
                instructions: LIMIT.into(),
            })
            .unwrap()
            .id;
        let FolderRef::User(id) = at else {
            panic!("a user folder")
        };
        (at, id)
    }

    fn piece(kind: RefKind, id: Ulid, text: &str, pinned: bool) -> ContextChunk {
        ContextChunk {
            id: format!("{id}:{text}"),
            kind: ChunkKind::Doc,
            text: text.into(),
            source: "Source".into(),
            heading_path: vec![],
            page: None,
            score: 1.0,
            source_ref: SourceRef {
                kind,
                id,
                folder: FolderRef::Unsorted,
                title: "Source".into(),
                at_s: None,
                page: None,
                heading_path: vec![],
                chunk_id: None,
                pinned,
                cite: None,
            },
            pinned,
            tokens: 10,
        }
    }

    impl Filed {
        fn new(name: &str) -> Self {
            let srv = MockServer::start(|_, _| Reply::answer(&[PRICE, " ", FOUND, " ", LIMIT]));
            let r = rig(name, srv.base_url());
            let (at, folder) = client_folder(&r);
            let pinned = add_doc(&r, &at, "price", PRICE, true);
            let found = add_doc(&r, &at, "terms", FOUND, false);
            let mut ask = request(at, vec![]);
            ask.delta = lines(0, 1);
            ask.pack = ContextPack {
                instructions: Some(piece(RefKind::Instructions, folder, LIMIT, false)),
                pinned: vec![piece(RefKind::Doc, pinned, PRICE, true)],
                relevant: vec![piece(RefKind::Doc, found, FOUND, false)],
                ..Default::default()
            };
            Self {
                srv,
                r,
                ask,
                folder,
                pinned,
                found,
            }
        }

        fn ask(&mut self) {
            let out = run(&self.r, &self.ask).unwrap();
            self.ask.first_turn = false;
            self.ask.delta = vec![];
            self.ask.sent_chunk_ids.extend(out.sent_chunk_ids);
            self.ask.cite_docs = out.cite_docs;
        }

        fn sent(&self) -> String {
            early_requests(&self.srv).pop().unwrap()["messages"].to_string()
        }

        fn local_folder(&self) -> FolderRef {
            self.r
                .vault
                .create_folder(NewFolder {
                    title: "Private".into(),
                    allow_cloud: false,
                    instructions: String::new(),
                })
                .unwrap()
                .id
        }

        fn move_to(&self, doc: Ulid, to: FolderRef) {
            let patch = DocPatch {
                folder: Some(to),
                ..Default::default()
            };
            self.r.vault.patch_doc(&doc, &patch).unwrap();
        }
    }

    type Withdrawal = (&'static str, &'static str, fn(&mut Filed));

    fn withdrawals() -> [Withdrawal; 6] {
        [
            ("pinned file unpinned", PRICE, |f| {
                let patch = DocPatch {
                    pinned: Some(false),
                    ..Default::default()
                };
                f.r.vault.patch_doc(&f.pinned, &patch).unwrap();
                f.ask.pack.pinned.clear();
            }),
            ("pinned file deleted", PRICE, |f| {
                f.r.vault.delete_doc(&f.pinned).unwrap();
                f.ask.pack.pinned.clear();
            }),
            ("pinned file moved to a local-only folder", PRICE, |f| {
                let to = f.local_folder();
                f.move_to(f.pinned, to);
                f.ask.pack.pinned.clear();
            }),
            ("found file deleted", FOUND, |f| {
                f.r.vault.delete_doc(&f.found).unwrap();
                f.ask.pack.relevant.clear();
            }),
            ("found file moved to a local-only folder", FOUND, |f| {
                let to = f.local_folder();
                f.move_to(f.found, to);
                f.ask.pack.relevant.clear();
            }),
            ("instructions cleared", LIMIT, |f| {
                let patch = lowk_store::FolderPatch {
                    instructions: Some(String::new()),
                    ..Default::default()
                };
                f.r.vault.update_folder(&f.folder, patch).unwrap();
                f.ask.pack.instructions = None;
            }),
        ]
    }

    #[test]
    fn what_was_withdrawn_during_the_call_is_not_sent_again() {
        for (i, (name, gone, withdraw)) in withdrawals().into_iter().enumerate() {
            let mut f = Filed::new(&format!("gone-{i}"));
            f.ask();
            f.ask();
            assert!(f.sent().contains(gone), "{name}: was sent");
            withdraw(&mut f);
            f.ask();
            let sent = f.sent();
            assert!(!sent.contains(gone), "{name}: still sent");
            assert!(sent.contains("реплика номер 0"), "{name}: the call is forgotten");
            for kept in [PRICE, FOUND, LIMIT].into_iter().filter(|k| *k != gone) {
                assert!(sent.contains(kept), "{name}: {kept} is lost");
            }
        }
    }

    #[test]
    fn an_early_send_does_not_carry_what_was_withdrawn() {
        for (i, (name, gone, withdraw)) in withdrawals().into_iter().enumerate() {
            let mut f = Filed::new(&format!("early-gone-{i}"));
            f.ask();
            withdraw(&mut f);
            let call = f.ask.call.unwrap();
            assert!(f
                .r
                .hints
                .presend(&early(call, f.ask.folder.clone(), lines(10, 6)), &|| true)
                .unwrap());
            assert!(!f.sent().contains(gone), "{name}: still sent");
        }
    }

    #[test]
    fn an_edited_and_reverted_pinned_file_is_current_last() {
        let mut f = Filed::new("reverted");
        f.ask();
        for text in ["ВТОРАЯ-ВЕРСИЯ", PRICE] {
            f.r.vault.save_doc_md(&f.pinned, text).unwrap();
            f.ask.pack.pinned = vec![piece(RefKind::Doc, f.pinned, text, true)];
            f.ask();
            let sent = f.sent();
            assert!(sent.contains(text), "{text} is not sent");
            let other = if text == PRICE {
                "ВТОРАЯ-ВЕРСИЯ"
            } else {
                PRICE
            };
            assert!(
                !sent.contains(other),
                "the old version is still in the history: {sent}"
            );
        }
    }

    #[test]
    fn a_compaction_summary_does_not_keep_what_was_withdrawn() {
        let mut f = Filed::new("gone-summary");
        f.r.settings
            .patch(SettingsPatch(
                serde_json::json!({ "llm": { "ask_context_tokens": 16000 } }),
            ))
            .unwrap();
        for _ in 0..10 {
            f.ask.typed_text = Some("а".repeat(6_000));
            f.ask();
            f.r.hints.wait_compaction();
        }
        assert!(!f.r.hints.compactions().is_empty(), "nothing was compacted");
        f.r.vault.delete_doc(&f.pinned).unwrap();
        f.ask.pack.pinned.clear();
        f.ask.typed_text = Some("q".into());
        f.ask();
        assert!(!f.sent().contains(PRICE), "{}", f.sent());
    }

    #[test]
    fn the_history_limit_and_the_answer_fit_the_window_together() {
        for (window, hard, asked) in [
            (8_000, 4_800, 3_200),
            (12_000, 7_200, 4_096),
            (16_000, 9_600, 4_096),
        ] {
            let srv = MockServer::start(|_, _| Reply::answer(&["ok"]));
            let r = rig(&format!("window-{window}"), srv.base_url());
            r.settings
                .patch(SettingsPatch(
                    serde_json::json!({ "llm": { "ask_context_tokens": window } }),
                ))
                .unwrap();
            let mut ask = request(FolderRef::Unsorted, vec![]);
            ask.template_id = TEMPLATE_LIVE_CODE.into();
            run(&r, &ask).unwrap();
            let max = early_requests(&srv)[0]["max_tokens"].as_u64().unwrap();
            assert_eq!(max, asked, "window {window}");
            assert!(hard + max <= window, "window {window}");
        }
    }
}
