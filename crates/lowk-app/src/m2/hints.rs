use super::ask_timing::AskRecord;
use super::route::{self, Purpose};
use super::{folder_allows_cloud, Env};
use lowk_capture::prep;
use lowk_llm::{
    compact_ledger, render_block, BuildInput, ChatClient, ChatLedger, ChatOptions, CompactNeed, CompactPlan,
    CompactPolicy, ImagePart, OpenAiClient, PromptBuilder,
};
use lowk_session::{HintGenerator, HintOutcome, HintRequest, Preflight, PresendRequest};
use lowk_store::Vault;
use lowk_types::*;
use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;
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
}

fn drop_stale(
    retriever: &dyn Retriever,
    ledger: &mut ChatLedger,
    pack: Option<&mut ContextPack>,
    folder: &FolderRef,
    cloud: bool,
) -> Result<()> {
    let held = ledger.blocks_and_summarized();
    let mut ids: Vec<String> = held.iter().map(|b| b.id.clone()).collect();
    if let Some(p) = &pack {
        let coming = p.instructions.iter().chain(&p.pinned).chain(&p.relevant);
        ids.extend(coming.map(|c| c.id.clone()));
    }
    if ids.is_empty() {
        return Ok(());
    }
    let current = retriever.current(&ids, cloud)?;
    let current: HashMap<&str, &ContextChunk> = current.iter().map(|c| (c.id.as_str(), c)).collect();
    let still = |id: &str, pinned: bool, n: u32, text: &str| {
        current.get(id).is_some_and(|c| {
            (!pinned || (c.source_ref.pinned && c.source_ref.folder == *folder)) && render_block(c, n) == text
        })
    };
    let dead: Vec<String> = held
        .iter()
        .filter(|b| !still(&b.id, b.pinned, b.n, &b.text))
        .map(|b| b.text.clone())
        .collect();
    if let Some(p) = pack {
        let live = |c: &ContextChunk| still(&c.id, c.pinned, 0, &render_block(c, 0));
        p.instructions = p.instructions.take().filter(|c| live(c));
        p.pinned.retain(|c| live(c));
        p.relevant.retain(|c| live(c));
    }
    if !dead.is_empty() {
        tracing::info!(
            blocks = dead.len(),
            "withdrawn material removed from the ask conversation"
        );
    }
    ledger.withdraw(&dead.iter().map(String::as_str).collect());
    Ok(())
}

fn drop_all(ledger: &mut ChatLedger) {
    let all: Vec<String> = ledger
        .blocks_and_summarized()
        .iter()
        .map(|b| b.text.clone())
        .collect();
    ledger.withdraw(&all.iter().map(String::as_str).collect());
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
    retriever: Arc<dyn Retriever>,
    conv: Arc<Mutex<Option<CallConv>>>,
    compacting: Arc<AtomicBool>,
    compaction_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    client: Mutex<Option<(String, Arc<OpenAiClient>)>>,
    last_model: Mutex<String>,
}

impl LlmHints {
    pub fn new(env: Env, vault: Arc<RwLock<Option<Vault>>>, retriever: Arc<dyn Retriever>) -> Self {
        let m = env.settings.get().llm.model;
        Self {
            env,
            vault,
            retriever,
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

    fn has_files(&self, folder: &FolderRef) -> bool {
        matches!(folder, FolderRef::User(_))
            && self
                .vault
                .read()
                .as_ref()
                .is_none_or(|v| v.list_docs(folder).map_or(true, |d| !d.is_empty()))
    }

    fn lost_files(
        &self,
        req: &HintRequest,
        pack: &ContextPack,
        ledger: &ChatLedger,
        built: &lowk_llm::BuiltTurn,
    ) -> bool {
        joins_conversation(&req.template_id)
            && pack.unsearched
            && !ledger
                .blocks()
                .chain(&built.blocks)
                .any(|b| !b.id.starts_with("instr:"))
            && self.has_files(&req.folder)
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

    fn ask_route(&self, allows_cloud: bool, call: Option<CallId>, screenshots: bool) -> Result<route::Route> {
        if !screenshots {
            return self.route_for(allows_cloud, call);
        }
        let s = self.env.settings.get();
        route::resolve_vision(
            &s.llm,
            !allows_cloud,
            self.env.llm_key(s.llm.provider),
            call.map(|c| c.to_string()),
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
    fn compact_in_background(
        &self,
        policy: CompactPolicy,
        client: Option<OpenAiClient>,
        folder: FolderRef,
        cloud: bool,
    ) {
        if self.compacting.swap(true, Ordering::SeqCst) {
            return;
        }
        let (conv, flag, retriever) = (self.conv.clone(), self.compacting.clone(), self.retriever.clone());
        let h = std::thread::spawn(move || {
            let snapshot = conv.lock().as_mut().and_then(|c| {
                drop_stale(retriever.as_ref(), &mut c.ledger, None, &folder, cloud)
                    .ok()
                    .map(|()| c.clone())
            });
            let Some(snapshot) = snapshot else {
                flag.store(false, Ordering::SeqCst);
                return;
            };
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
        });
        if let Err(e) = drop_stale(self.retriever.as_ref(), &mut conv.ledger, None, &req.folder, true) {
            tracing::warn!(?e, "the conversation cannot be checked; no early send");
            return Ok(false);
        }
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
        on_sources: &mut dyn FnMut(Vec<SourceRef>, u32, bool),
        on_delta: &mut dyn FnMut(&str),
        rec: &mut AskRecord,
    ) -> Result<HintOutcome> {
        let t_route = Instant::now();
        let settings = self.env.settings.get();
        let has_images = !req.images.is_empty();
        let mut route = self.ask_route(req.folder_allows_cloud, req.call, has_images)?;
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
        let mut conv = self
            .conv
            .lock()
            .as_ref()
            .filter(|c| joins && c.call == req.call)
            .filter(|c| c.model == route.cfg.model || req.first_turn)
            .cloned()
            .unwrap_or_else(|| CallConv {
                call: req.call,
                model: route.cfg.model.clone(),
                ledger: builder.new_ledger(),
            });
        if conv.model != route.cfg.model {
            conv.model = route.cfg.model.clone();
            conv.ledger.set_system(builder.system_message());
        }
        let mut pack = req.pack.clone();
        let mut unchecked: Option<ChatLedger> = None;
        let mut check = |ledger: &mut ChatLedger, pack: &mut ContextPack| {
            let checked = drop_stale(
                self.retriever.as_ref(),
                ledger,
                Some(pack),
                &req.folder,
                route.cloud,
            );
            if let Err(e) = checked {
                tracing::warn!(?e, "the conversation cannot be checked; asking without documents");
                unchecked.get_or_insert_with(|| ledger.clone());
                drop_all(ledger);
                *pack = ContextPack {
                    unsearched: true,
                    ..ContextPack::default()
                };
            }
        };
        check(&mut conv.ledger, &mut pack);
        let edges = [prep::SEND_EDGE, prep::RETRY_EDGES[0], prep::RETRY_EDGES[1]];
        let image_ms = std::cell::Cell::new(0u64);
        let build_ms = std::cell::Cell::new(0u64);
        let build = |ledger: &ChatLedger,
                     pack: &ContextPack,
                     edge: u32|
         -> Result<(lowk_llm::BuiltTurn, Vec<SentImage>)> {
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
                pack: Some(pack),
                history: &ledger.blocks().collect::<Vec<_>>(),
                extra_chunks: &[],
                cite_docs: &req.cite_docs,
                transcript: &req.delta,
                images: &parts,
            });
            build_ms.set(build_ms.get() + t_build.elapsed().as_millis() as u64);
            Ok((built, sent))
        };
        let (mut built, mut sent_images) = build(&conv.ledger, &pack, edges[0])?;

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
                check(&mut conv.ledger, &mut pack);
                (built, sent_images) = build(&conv.ledger, &pack, edges[0])?;
            }
            if policy.need(&conv.ledger, &built.message) == CompactNeed::Hard && conv.ledger.len() > 2 {
                conv.ledger = builder.new_ledger();
                (built, sent_images) = build(&conv.ledger, &pack, edges[0])?;
            }
        }
        on_sources(
            built.sources.clone(),
            built.withheld,
            self.lost_files(req, &pack, &conv.ledger, &built),
        );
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
        let mut attempt = 0;
        let (out, ledger) = loop {
            let mut ledger = conv.ledger.clone();
            ledger.append_blocks(built.message.clone(), built.blocks.clone());
            let kind = if req.my_answer.is_some() {
                "complement"
            } else {
                "ask"
            };
            rec.pre_ms = Some(rec.origin.elapsed().as_millis() as u64);
            let (res, timing) =
                client.complete_timed(kind, built.blocks.len(), &ledger, &opts, on_delta, &|| {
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
                    check(&mut conv.ledger, &mut pack);
                    (built, sent_images) = build(&conv.ledger, &pack, edges[attempt])?;
                    on_sources(
                        built.sources.clone(),
                        built.withheld,
                        self.lost_files(req, &pack, &conv.ledger, &built),
                    );
                }
                r => break (r?, ledger),
            }
        };
        let mut ledger = ledger;

        if let Some(mut stored) = unchecked {
            stored.append(built.message.clone());
            ledger = stored;
        }
        ledger.append_assistant(&out.text);
        ledger.drop_images();
        let soft = policy.need(&ledger, "") != CompactNeed::None;
        conv.ledger = ledger;
        if joins {
            *self.conv.lock() = Some(conv);
            if soft {
                self.compact_in_background(
                    policy,
                    summary_client(&self.env, &settings, local_only),
                    req.folder.clone(),
                    route.cloud,
                );
            }
        }
        if !out.model.is_empty() {
            *self.last_model.lock() = out.model.clone();
        }
        Ok(HintOutcome {
            answer: out.text,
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

    fn sent_ids(
        &self,
        folder: &FolderRef,
        folder_allows_cloud: bool,
        call: Option<CallId>,
        screenshots: bool,
        first_turn: bool,
    ) -> Vec<String> {
        let Ok(route) = self.ask_route(folder_allows_cloud, call, screenshots) else {
            return vec![];
        };
        let mut g = self.conv.lock();
        let used = g
            .as_mut()
            .filter(|c| c.call == call && (c.model == route.cfg.model || first_turn));
        let Some(conv) = used else { return vec![] };
        let retriever = self.retriever.as_ref();
        match drop_stale(retriever, &mut conv.ledger, None, folder, route.cloud) {
            Ok(()) => conv.ledger.blocks().map(|b| b.id.clone()).collect(),
            Err(e) => {
                tracing::warn!(?e, "the conversation cannot be checked");
                vec![]
            }
        }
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
        on_sources: &mut dyn FnMut(Vec<SourceRef>, u32, bool),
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
        svc: Arc<crate::m2::Services>,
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
        let svc = crate::m2::Services::start(env.clone(), vault.clone()).unwrap();
        let retriever = Arc::new(svc.index.clone());
        let hints = LlmHints::new(env, Arc::new(RwLock::new(Some(vault.clone()))), retriever);
        Rig {
            svc,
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
        r.hints.generate_ex(&req, &mut |_, _, _| {}, &mut |_| {})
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
            .generate_ex(&req, &mut |_, _, _| {}, &mut |_| {})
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
    const PRICE: &str = "СЕКРЕТНЫЙ-ПРАЙС: миллион рублей.";
    const FOUND: &str = "НАЙДЕННЫЙ-ОТРЫВОК: сроки две недели.";
    const WARRANTY: &str = "ГАРАНТИЯ-ДВА года.";
    const ASKED: &str = "сроки и гарантия?";

    struct Kit {
        srv: MockServer,
        r: Rig,
        ask: HintRequest,
        folder: Ulid,
        pinned: Ulid,
        found: Ulid,
        sources: Vec<SourceRef>,
        hold_summary: Arc<AtomicBool>,
        refuse_image: Arc<AtomicBool>,
        quote_no_more: Arc<AtomicBool>,
        meanwhile: Arc<Mutex<Option<Meanwhile>>>,
    }

    type Meanwhile = Box<dyn FnOnce() + Send>;

    fn changed(r: &Rig, kind: StoreChangeKind, id: Ulid, is_folder: bool) {
        r.svc.on_store_change(&StoreChange { kind, id, is_folder });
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
        save_doc(r, id, text);
        id
    }

    fn save_doc(r: &Rig, id: Ulid, text: &str) {
        r.vault.save_doc_md(&id, text).unwrap();
        changed(r, StoreChangeKind::Updated, id, false);
    }

    fn patch_doc(r: &Rig, id: Ulid, patch: DocPatch) {
        r.vault.patch_doc(&id, &patch).unwrap();
        changed(r, StoreChangeKind::Updated, id, false);
    }

    fn delete_doc(r: &Rig, id: Ulid) {
        r.vault.delete_doc(&id).unwrap();
        changed(r, StoreChangeKind::Trashed, id, false);
    }

    fn new_folder(r: &Rig, title: &str, allow_cloud: bool, instructions: &str) -> Ulid {
        let at = r
            .vault
            .create_folder(NewFolder {
                title: title.into(),
                allow_cloud,
                instructions: instructions.into(),
            })
            .unwrap()
            .id;
        let FolderRef::User(id) = at else {
            panic!("a user folder")
        };
        changed(r, StoreChangeKind::Created, id, true);
        id
    }

    fn terms(middle: &str) -> String {
        format!("## Гарантия\n\n{WARRANTY}\n\n## Сроки\n\n{middle}\n\n## Связь\n\nСВЯЗЬ по почте, сроки ответа день.\n")
    }

    fn user_text(j: &serde_json::Value) -> String {
        j["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "user")
            .map(|m| m["content"].to_string())
            .collect()
    }

    impl Kit {
        fn new(name: &str) -> Self {
            let (hold_summary, refuse_image) =
                (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
            let (hold, refuse) = (hold_summary.clone(), refuse_image.clone());
            let quote_no_more = Arc::new(AtomicBool::new(false));
            let quiet = quote_no_more.clone();
            let meanwhile = Arc::new(Mutex::new(None::<Meanwhile>));
            let hook = meanwhile.clone();
            let srv = MockServer::start(move |req, _| {
                let body = req.json();
                if is_summary_call(&body) {
                    if let Some(f) = hook.lock().take() {
                        f();
                    }
                    while hold.load(Ordering::SeqCst) {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                }
                if body.to_string().contains("image_url") && refuse.swap(false, Ordering::SeqCst) {
                    if let Some(f) = hook.lock().take() {
                        f();
                    }
                    return Reply::json(413, "{}");
                }
                if quiet.load(Ordering::SeqCst) && !is_summary_call(&body) {
                    return Reply::answer(&["ok"]);
                }
                Reply::answer(&[PRICE, " ", FOUND, " ", LIMIT])
            });
            let r = rig(name, srv.base_url());
            let folder = new_folder(&r, "Client", true, LIMIT);
            let at = FolderRef::User(folder);
            let pinned = add_doc(&r, &at, "price", PRICE, true);
            let found = add_doc(&r, &at, "terms", &terms(FOUND), false);
            let mut ask = request(at, vec![]);
            ask.delta = lines(0, 1);
            Self {
                srv,
                r,
                ask,
                folder,
                pinned,
                found,
                sources: vec![],
                hold_summary,
                refuse_image,
                quote_no_more,
                meanwhile,
            }
        }

        fn ids(&self) -> Vec<String> {
            self.r.hints.sent_ids(
                &self.ask.folder,
                self.ask.folder_allows_cloud,
                self.ask.call,
                !self.ask.images.is_empty(),
                self.ask.first_turn,
            )
        }

        fn pack(&self, text: &str, exclude: Vec<String>) -> ContextPack {
            self.r
                .hints
                .retriever
                .retrieve_pack(&RetrievalQuery {
                    text: text.into(),
                    scope: RetrievalScope {
                        folder: Some(self.folder),
                        call: self.ask.call,
                        all_folders: false,
                    },
                    budget_tokens: 2000,
                    exclude,
                    cloud_provider: self.ask.folder_allows_cloud,
                    pinned_budget_tokens: 4000,
                    include_folder_context: true,
                    include_previous_calls: true,
                })
                .unwrap_or_default()
        }

        fn ask_about(&mut self, text: &str) {
            self.ask.typed_text = Some(text.into());
            self.ask.pack = self.pack(text, self.ids());
            let sources = &mut self.sources;
            let out = self
                .r
                .hints
                .generate_ex(&self.ask, &mut |s, _, _| *sources = s, &mut |_| {})
                .unwrap();
            self.ask.first_turn = false;
            self.ask.delta = vec![];
            self.ask.images = vec![];
            self.ask.cite_docs = out.cite_docs;
        }

        fn ask(&mut self) {
            self.ask_about(ASKED);
            self.r.hints.wait_compaction();
        }

        fn early(&self) {
            let call = self.ask.call.unwrap();
            assert!(self
                .r
                .hints
                .presend(&early(call, self.ask.folder.clone(), lines(10, 6)), &|| true)
                .unwrap());
        }

        fn last(&self) -> serde_json::Value {
            asks(&self.srv).pop().unwrap()
        }

        fn sent(&self) -> String {
            self.last()["messages"].to_string()
        }

        fn window(&self, tokens: u32) {
            set_window(&self.r, tokens);
        }

        fn delete_meanwhile(&self, id: Ulid) {
            let (svc, vault) = (self.r.svc.clone(), self.r.vault.clone());
            self.quote_no_more.store(true, Ordering::SeqCst);
            *self.meanwhile.lock() = Some(Box::new(move || {
                vault.delete_doc(&id).unwrap();
                svc.on_store_change(&StoreChange {
                    kind: StoreChangeKind::Trashed,
                    id,
                    is_folder: false,
                });
            }));
        }

        fn compact_until(&mut self, times: usize) {
            for _ in 0..40 {
                if self.r.hints.compactions().len() >= times {
                    return;
                }
                self.ask_about(&"а".repeat(6_000));
                self.r.hints.wait_compaction();
            }
            panic!("nothing was compacted");
        }

        fn known(&self) -> Vec<(String, String)> {
            let all = self.pack("сроки гарантия связь почте прайс миллион", vec![]);
            all.instructions
                .iter()
                .chain(&all.pinned)
                .chain(&all.relevant)
                .map(|c| (c.id.clone(), c.text.clone()))
                .collect()
        }

        fn excluded_is_what_is_in_the_ledger(&self, known: &[(String, String)], case: &str) {
            let ids = self.ids();
            let held = self.r.hints.conv.lock().as_ref().map_or_else(String::new, |c| {
                c.ledger
                    .messages()
                    .iter()
                    .map(|m| serde_json::from_str::<serde_json::Value>(m).unwrap())
                    .filter(|m| m["role"] == "user")
                    .map(|m| m["content"].as_str().unwrap_or_default().to_string())
                    .collect()
            });
            for (id, text) in known {
                assert_eq!(ids.contains(id), held.contains(text.as_str()), "{case}: {text}");
            }
        }
    }

    type Withdrawal = (&'static str, &'static str, fn(&Kit));

    fn withdrawals() -> [Withdrawal; 9] {
        [
            ("pinned file unpinned", PRICE, |k| {
                let patch = DocPatch {
                    pinned: Some(false),
                    ..Default::default()
                };
                patch_doc(&k.r, k.pinned, patch);
            }),
            ("pinned file deleted", PRICE, |k| delete_doc(&k.r, k.pinned)),
            ("pinned file moved to a local-only folder", PRICE, |k| {
                let to = FolderRef::User(new_folder(&k.r, "Private", false, ""));
                let patch = DocPatch {
                    folder: Some(to),
                    ..Default::default()
                };
                patch_doc(&k.r, k.pinned, patch);
            }),
            ("pinned file edited", PRICE, |k| {
                save_doc(&k.r, k.pinned, "Новая цена.")
            }),
            ("found file deleted", FOUND, |k| delete_doc(&k.r, k.found)),
            ("found file moved to a local-only folder", FOUND, |k| {
                let to = FolderRef::User(new_folder(&k.r, "Private", false, ""));
                let patch = DocPatch {
                    folder: Some(to),
                    ..Default::default()
                };
                patch_doc(&k.r, k.found, patch);
            }),
            ("found paragraph edited", FOUND, |k| {
                save_doc(&k.r, k.found, &terms("Сроки теперь месяц."));
            }),
            ("pinned file moved to another folder", PRICE, |k| {
                let to = FolderRef::User(new_folder(&k.r, "Other", true, ""));
                let patch = DocPatch {
                    folder: Some(to),
                    ..Default::default()
                };
                patch_doc(&k.r, k.pinned, patch);
            }),
            ("instructions cleared", LIMIT, |k| {
                let patch = lowk_store::FolderPatch {
                    instructions: Some(String::new()),
                    ..Default::default()
                };
                k.r.svc.update_folder(&k.folder, patch).unwrap();
            }),
        ]
    }

    #[test]
    fn no_later_request_holds_what_a_command_withdrew() {
        for (i, (name, gone, withdraw)) in withdrawals().into_iter().enumerate() {
            let mut k = Kit::new(&format!("gone-{i}"));
            k.ask();
            k.ask();
            assert!(user_text(&k.last()).contains(gone), "{name}: was sent");
            withdraw(&k);
            k.quote_no_more.store(true, Ordering::SeqCst);
            let mark = k.srv.chat_requests().len();
            k.early();
            k.ask();
            k.refuse_image.store(true, Ordering::SeqCst);
            k.ask.images = vec![shot(1)];
            k.ask();
            let after = &k.srv.chat_requests()[mark..];
            assert!(after.len() >= 4, "{name}: early, question, image, smaller image");
            for request in after {
                let sent = request.json()["messages"].to_string();
                assert!(!sent.contains(gone), "{name}: still sent {sent}");
                assert!(sent.contains("реплика номер 0"), "{name}: the call is forgotten");
            }
            for kept in [PRICE, FOUND, LIMIT].into_iter().filter(|k| *k != gone) {
                assert!(k.sent().contains(kept), "{name}: {kept} is lost");
            }
        }
    }

    #[test]
    fn the_excluded_ids_are_the_ones_in_the_ledger() {
        let mut k = Kit::new("excluded");
        let known = k.known();
        assert!(known.len() >= 5, "{known:?}");
        k.ask();
        k.excluded_is_what_is_in_the_ledger(&known, "first ask");
        delete_doc(&k.r, k.pinned);
        k.excluded_is_what_is_in_the_ledger(&known, "cut");
        k.ask();
        k.r.settings
            .patch(SettingsPatch(
                serde_json::json!({ "llm": { "model": "google/gemini-2.5-flash" } }),
            ))
            .unwrap();
        k.ask.first_turn = true;
        k.excluded_is_what_is_in_the_ledger(&known, "model change");
        k.ask();
        k.excluded_is_what_is_in_the_ledger(&known, "after model change");
        k.window(16_000);
        for _ in 0..10 {
            k.ask_about(&"а".repeat(6_000));
            k.r.hints.wait_compaction();
        }
        assert!(!k.r.hints.compactions().is_empty(), "nothing was compacted");
        k.excluded_is_what_is_in_the_ledger(&known, "compaction");
        k.ask();
        k.excluded_is_what_is_in_the_ledger(&known, "found again after compaction");
        assert!(k.sent().contains(FOUND));
        k.ask_about(&"б".repeat(25_000));
        k.r.hints.wait_compaction();
        k.excluded_is_what_is_in_the_ledger(&known, "restart");
    }

    #[test]
    fn editing_one_paragraph_replaces_only_that_piece() {
        let mut k = Kit::new("paragraph");
        k.ask();
        let before: Vec<(String, String)> = k.known();
        save_doc(&k.r, k.found, &terms("Сроки теперь МЕСЯЦ."));
        k.ask();
        let sent = user_text(&k.last());
        assert!(!sent.contains(FOUND), "{sent}");
        assert!(sent.contains("МЕСЯЦ"), "the new text: {sent}");
        assert_eq!(sent.matches(WARRANTY).count(), 1, "{sent}");
        assert_eq!(sent.matches("СВЯЗЬ").count(), 1, "{sent}");
        let ids = k.ids();
        for (id, text) in before.iter().filter(|(_, t)| !t.contains(FOUND)) {
            assert!(
                ids.contains(id),
                "unchanged piece resent under another id: {text}"
            );
        }
        let patch = DocPatch {
            pinned: Some(false),
            ..Default::default()
        };
        patch_doc(&k.r, k.pinned, patch);
        k.ask_about("прайс миллион рублей");
        assert!(user_text(&k.last()).contains("<context>"), "{}", k.sent());
        assert!(
            user_text(&k.last()).contains(PRICE),
            "an allowed file is found again"
        );
    }

    #[test]
    fn a_withdrawal_keeps_what_was_said_and_the_answers_before_it() {
        for compacted in [false, true] {
            let mut k = Kit::new(&format!("kept-{compacted}"));
            delete_doc(&k.r, k.pinned);
            delete_doc(&k.r, k.found);
            let patch = lowk_store::FolderPatch {
                instructions: Some(String::new()),
                ..Default::default()
            };
            k.r.svc.update_folder(&k.folder, patch).unwrap();
            k.ask_about("первый вопрос");
            let late = add_doc(&k.r, &k.ask.folder.clone(), "late", FOUND, false);
            k.ask.delta = lines(1, 1);
            k.ask_about("сроки две недели");
            k.ask.delta = lines(2, 1);
            k.ask_about("третий вопрос");
            let before = k.last();
            if compacted {
                k.window(16_000);
                for _ in 0..10 {
                    k.ask_about(&"а".repeat(6_000));
                    k.r.hints.wait_compaction();
                }
                assert!(!k.r.hints.compactions().is_empty(), "nothing was compacted");
                k.window(0);
            }
            delete_doc(&k.r, late);
            k.ask_about("после удаления");
            let after = k.last();
            let sent = user_text(&after);
            assert!(!sent.contains(FOUND), "{compacted}: {sent}");
            for said in [
                "реплика номер 0",
                "реплика номер 1",
                "реплика номер 2",
                "первый вопрос",
                "сроки две недели",
                "третий вопрос",
            ] {
                assert!(sent.contains(said), "{compacted}: {said} is lost: {sent}");
            }
            assert_eq!(after["messages"][1], before["messages"][1], "{compacted}");
            assert_eq!(
                after["messages"][2], before["messages"][2],
                "{compacted}: the first answer"
            );
            assert!(
                after["messages"][4]
                    .to_string()
                    .contains("earlier answer removed"),
                "{compacted}"
            );
        }
    }

    fn first_message_withdrawals() -> [Withdrawal; 3] {
        [
            ("pinned file deleted", PRICE, |k| delete_doc(&k.r, k.pinned)),
            ("pinned file edited", PRICE, |k| {
                save_doc(&k.r, k.pinned, "Новая цена.")
            }),
            ("instructions edited", LIMIT, |k| {
                let patch = lowk_store::FolderPatch {
                    instructions: Some("Отвечай коротко.".into()),
                    ..Default::default()
                };
                k.r.svc.update_folder(&k.folder, patch).unwrap();
            }),
        ]
    }

    #[test]
    fn a_change_to_the_first_message_brings_the_summarized_part_back() {
        for (i, (name, gone, withdraw)) in first_message_withdrawals().into_iter().enumerate() {
            for times in [1, 2] {
                for fits in [true, false] {
                    let case = format!("{name}, {times} compactions, fits {fits}");
                    let mut k = Kit::new(&format!("summary-{i}-{times}-{fits}"));
                    k.ask_about("вопрос-раз");
                    k.ask_about("вопрос-два");
                    k.window(16_000);
                    k.compact_until(times);
                    k.window(if fits { 0 } else { 8_000 });
                    let summaries_before = summaries(&k.srv);
                    withdraw(&k);
                    k.quote_no_more.store(true, Ordering::SeqCst);
                    k.ask_about("после изменения");
                    let sent = user_text(&k.last());
                    assert!(!k.sent().contains(gone), "{case}: {}", k.sent());
                    assert!(sent.contains("после изменения"), "{case}");
                    if !fits {
                        assert!(summaries(&k.srv) > summaries_before, "{case}: no new summary");
                        continue;
                    }
                    for said in ["реплика номер 0", "вопрос-раз", "вопрос-два"]
                    {
                        assert!(sent.contains(said), "{case}: {said} is lost: {sent}");
                    }
                    assert!(!k.sent().contains("[Earlier in this call"), "{case}");
                    let answer = k.last()["messages"][2].to_string();
                    assert!(answer.contains("earlier answer removed"), "{case}: {answer}");
                }
            }
        }
    }

    #[test]
    fn a_withdrawal_while_the_question_waits_is_noticed_before_sending() {
        for inline in [true, false] {
            let mut k = Kit::new(&format!("meanwhile-{inline}"));
            (0..5).for_each(|_| k.ask_about(&"а".repeat(3_000)));
            if inline {
                k.window(8_000);
            } else {
                k.refuse_image.store(true, Ordering::SeqCst);
                k.ask.images = vec![shot(1)];
            }
            k.delete_meanwhile(k.pinned);
            let mark = k.srv.chat_requests().len();
            k.ask_about("q");
            assert!(
                k.meanwhile.lock().is_none(),
                "inline {inline}: nothing happened meanwhile"
            );
            assert!(!k.sent().contains(PRICE), "inline {inline}: {}", k.sent());
            assert!(k.srv.chat_requests().len() >= mark + 2, "inline {inline}");
        }
    }

    #[test]
    fn a_question_waits_for_a_busy_index_once() {
        let k = Kit::new("busy-once");
        k.r.svc.settle().unwrap();
        let _reconcile = k.r.svc.indexing.lock();
        k.r.svc.unindexed.lock().insert((false, k.found), 1);
        let started = std::time::Instant::now();
        for _ in 0..3 {
            assert!(k.r.hints.retriever.current(&["c".into()], true).is_err());
        }
        let waited = started.elapsed();
        assert!(waited < std::time::Duration::from_millis(800), "{waited:?}");
    }

    #[test]
    fn a_withdrawal_during_a_running_compaction_stays_withdrawn() {
        for ask_first in [true, false] {
            let mut k = Kit::new(&format!("racing-{ask_first}"));
            k.window(16_000);
            k.ask();
            k.hold_summary.store(true, Ordering::SeqCst);
            for _ in 0..10 {
                if k.r.hints.compacting.load(Ordering::SeqCst) {
                    break;
                }
                k.ask_about(&"а".repeat(6_000));
            }
            assert!(k.r.hints.compacting.load(Ordering::SeqCst), "no compaction runs");
            delete_doc(&k.r, k.pinned);
            k.quote_no_more.store(true, Ordering::SeqCst);
            if ask_first {
                k.ask_about("q");
                assert!(!user_text(&k.last()).contains(PRICE), "{}", k.sent());
            }
            k.hold_summary.store(false, Ordering::SeqCst);
            k.r.hints.wait_compaction();
            k.ask();
            assert!(!k.sent().contains(PRICE), "ask first {ask_first}: {}", k.sent());
        }
    }

    #[test]
    fn nothing_changed_keeps_the_prefix_and_a_failed_check_sends_no_document() {
        let mut k = Kit::new("stable");
        k.ask();
        let first = k.last()["messages"].as_array().unwrap().clone();
        k.ask();
        let second = k.last()["messages"].as_array().unwrap().clone();
        assert_eq!(second[..first.len()], first[..]);

        k.r.svc
            .index
            .before_read(Box::new(|| Err(AppError::new(ErrorCode::Io))));
        let call = k.ask.call.unwrap();
        let early_made =
            k.r.hints
                .presend(&early(call, k.ask.folder.clone(), lines(10, 6)), &|| true)
                .unwrap();
        assert!(!early_made, "an early send went out unchecked");
        k.ask.delta = lines(1, 1);
        k.ask_about("без документов");
        let sent = k.sent();
        for secret in [PRICE, FOUND, LIMIT, WARRANTY] {
            assert!(!sent.contains(secret), "{secret} sent unchecked: {sent}");
        }
        assert!(sent.contains("реплика номер 0") && sent.contains("реплика номер 1"));

        k.r.svc.index.before_read(Box::new(|| Ok(())));
        k.ask();
        let third = k.last()["messages"].as_array().unwrap().clone();
        assert_eq!(
            third[..second.len()],
            second[..],
            "the stored conversation was cut"
        );
        assert!(third.iter().any(|m| m.to_string().contains("без документов")));
    }

    fn told(hints: &LlmHints, ask: &HintRequest) -> bool {
        let mut told = None;
        hints
            .generate_ex(ask, &mut |_, _, u| told = Some(u), &mut |_| {})
            .unwrap();
        told.unwrap()
    }

    #[test]
    fn a_lost_file_search_is_told_only_when_the_folder_has_files() {
        let mut k = Kit::new("told");
        assert!(!told(&k.r.hints, &k.ask));

        k.ask.pack.unsearched = true;
        assert!(told(&k.r.hints, &k.ask), "the search failed");
        let empty = FolderRef::User(new_folder(&k.r, "Пустая", true, ""));
        let mut without = request(empty, vec![]);
        without.pack.unsearched = true;
        assert!(!told(&k.r.hints, &without), "a folder without files");
        let mut recap = k.ask.clone();
        recap.template_id = TEMPLATE_RECAP.into();
        assert!(!told(&k.r.hints, &recap), "a style that does not use files");

        k.ask.pack.unsearched = false;
        k.ask();
        let mut failed_later = k.ask.clone();
        failed_later.pack = ContextPack {
            unsearched: true,
            ..ContextPack::default()
        };
        assert!(
            !told(&k.r.hints, &failed_later),
            "the documents of earlier questions are still sent"
        );
        k.r.svc
            .index
            .before_read(Box::new(|| Err(AppError::new(ErrorCode::Io))));
        assert!(told(&k.r.hints, &k.ask), "the conversation could not be checked");
    }

    #[test]
    fn documents_dropped_by_the_check_before_a_retry_are_told_and_not_listed() {
        let mut k = Kit::new("told-413");
        k.ask();
        k.ask.images = vec![shot(1)];
        let index = k.r.svc.index.clone();
        *k.meanwhile.lock() = Some(Box::new(move || {
            index.before_read(Box::new(|| Err(AppError::new(ErrorCode::Io))));
        }));
        k.refuse_image.store(true, Ordering::SeqCst);
        let (mut sources, mut told) = (vec![], false);
        k.r.hints
            .generate_ex(&k.ask, &mut |s, _, u| (sources, told) = (s, u), &mut |_| {})
            .unwrap();
        assert!(told, "the retry went without documents");
        assert!(sources.is_empty(), "{sources:?}");
    }

    #[test]
    fn a_search_without_an_open_index_fails_and_does_not_pretend_to_find_nothing() {
        let none = crate::m2::DynRetriever(Arc::new(RwLock::new(None)));
        let q = RetrievalQuery {
            text: "q".into(),
            scope: RetrievalScope {
                folder: None,
                call: None,
                all_folders: false,
            },
            budget_tokens: 100,
            exclude: vec![],
            cloud_provider: false,
            pinned_budget_tokens: 100,
            include_folder_context: true,
            include_previous_calls: true,
        };
        assert!(none.retrieve_pack(&q).is_err());
    }

    #[test]
    fn a_call_without_documents_needs_no_index() {
        let srv = MockServer::start(|_, _| Reply::answer(&["ok"]));
        let r = rig("no-index", srv.base_url());
        let env = r.svc.env.clone();
        let none = Arc::new(crate::m2::DynRetriever(Arc::new(RwLock::new(None))));
        let hints = LlmHints::new(env, Arc::new(RwLock::new(Some(r.vault.clone()))), none);
        let mut ask = request(FolderRef::Unsorted, vec![]);
        for first in [true, false] {
            ask.first_turn = first;
            ask.delta = lines(u64::from(!first), 1);
            hints.generate_ex(&ask, &mut |_, _, _| {}, &mut |_| {}).unwrap();
        }
        let sent = asks(&srv).pop().unwrap()["messages"].to_string();
        assert!(
            sent.contains("реплика номер 0") && sent.contains("реплика номер 1"),
            "{sent}"
        );
        assert!(!sent.contains("earlier answer removed"));
    }

    fn earlier_call(k: &Kit) -> Ulid {
        let mut call =
            k.r.vault
                .begin_call(NewCall {
                    title: "Прошлый".into(),
                    folder: k.ask.folder.clone(),
                    started: "2026-10-19T10:30:12+03:00".into(),
                    sources: CallSources {
                        me: None,
                        system: None,
                    },
                    stt_engine: None,
                    languages: vec![],
                    speaker_me: "Me".into(),
                    speaker_system: "Other".into(),
                    clock: None,
                })
                .unwrap();
        call.push(CallEntry::Marker {
            at_s: 1,
            text: "обсудили БЮДЖЕТ квартала".into(),
        })
        .unwrap();
        call.push(CallEntry::Image {
            at_s: 2,
            rel_path: "s.png".into(),
            source: "screen".into(),
            caption: "СЛАЙД бюджета".into(),
        })
        .unwrap();
        let id = call.finish_at("2026-10-19T10:31:12+03:00".into()).unwrap().id;
        changed(&k.r, StoreChangeKind::Updated, id, false);
        id
    }

    #[test]
    fn an_earlier_calls_screenshot_cuts_nothing_and_its_edit_cuts_it() {
        let mut k = Kit::new("previous");
        let old = earlier_call(&k);
        k.ask_about("бюджет квартала слайд");
        let first = k.last()["messages"].as_array().unwrap().clone();
        assert!(user_text(&k.last()).contains("СЛАЙД"), "{}", k.sent());
        k.ask();
        let second = k.last()["messages"].as_array().unwrap().clone();
        assert_eq!(
            second[..first.len()],
            first[..],
            "a screenshot caption cut answers"
        );

        let md = k.r.vault.read_call(&old).unwrap().md;
        k.r.vault
            .save_md(&old, &md.replace("СЛАЙД бюджета", "ПРАВКА бюджета"))
            .unwrap();
        changed(&k.r, StoreChangeKind::Updated, old, false);
        k.ask();
        assert!(!user_text(&k.last()).contains("СЛАЙД"), "{}", k.sent());
    }

    fn recording(r: &Rig, folder: &FolderRef) -> lowk_store::CallWriter {
        let mut call = r
            .vault
            .begin_call(NewCall {
                title: "Now".into(),
                folder: folder.clone(),
                started: "2026-10-19T10:30:12+03:00".into(),
                sources: CallSources {
                    me: None,
                    system: None,
                },
                stt_engine: None,
                languages: vec![],
                speaker_me: "Me".into(),
                speaker_system: "Other".into(),
                clock: None,
            })
            .unwrap();
        call.push(CallEntry::Marker {
            at_s: 1,
            text: "идёт запись".into(),
        })
        .unwrap();
        call
    }

    #[test]
    fn a_question_during_a_recording_does_not_index_that_call() {
        let mut k = Kit::new("live");
        k.ask();
        let call = recording(&k.r, &k.ask.folder.clone());
        k.ask.call = Some(call.id());
        let item = (false, call.id());
        k.r.svc.unindexed.lock().insert(item, 1);
        k.ask();
        assert!(
            k.r.svc.unindexed.lock().contains_key(&item),
            "the question indexed the call being recorded"
        );
        assert!(k.sent().contains(FOUND), "{}", k.sent());
    }

    #[test]
    fn a_question_does_not_wait_for_a_busy_index() {
        let k = Kit::new("busy");
        k.r.svc.settle().unwrap();
        let _reconcile = k.r.svc.indexing.lock();
        k.r.svc.unindexed.lock().insert((false, k.found), 1);
        let (done, result) = std::sync::mpsc::channel();
        let retriever = k.r.hints.retriever.clone();
        std::thread::spawn(move || done.send(retriever.current(&["c".into()], true).is_err()));
        let failed = result.recv_timeout(std::time::Duration::from_secs(5));
        assert_eq!(failed, Ok(true), "the question waited for the index");
    }

    #[cfg(unix)]
    #[test]
    fn an_item_that_cannot_be_indexed_takes_only_itself_out() {
        use std::os::unix::fs::PermissionsExt;
        let mut k = Kit::new("unreadable");
        k.ask();
        let md = walk(k.r.vault.root())
            .into_iter()
            .find(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains(PRICE)))
            .unwrap();
        let hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(&md)
            .unwrap()
            .set_modified(hour_ago)
            .unwrap();
        k.r.vault.get_doc(&k.pinned).unwrap();
        std::fs::set_permissions(&md, std::fs::Permissions::from_mode(0o000)).unwrap();
        changed(&k.r, StoreChangeKind::Updated, k.pinned, false);
        k.quote_no_more.store(true, Ordering::SeqCst);
        k.ask();
        let without = user_text(&k.last());
        std::fs::set_permissions(&md, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!without.contains(PRICE), "{without}");
        for kept in [FOUND, LIMIT] {
            assert!(without.contains(kept), "{kept} is lost: {without}");
        }
        k.ask();
        assert!(user_text(&k.last()).contains(PRICE), "it can be read again");
    }

    #[cfg(unix)]
    fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .flat_map(|e| {
                let p = e.path();
                if p.is_dir() {
                    walk(&p)
                } else {
                    vec![p]
                }
            })
            .collect()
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
