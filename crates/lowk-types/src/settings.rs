use crate::bind::*;
use crate::hw::Os;
use crate::{LangTag, MicMode, Rect, Scenario, Target};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::BTreeMap;

pub const SETTINGS_SCHEMA_VERSION: u32 = 3;
pub const DEFAULT_VAULT_PATH: &str = "~/Documents/Lowk";
pub const DEFAULT_LLM_MODEL: &str = "deepseek/deepseek-v4.1-flash-1017";
pub const LEGACY_LLM_MODEL: &str = "deepseek/deepseek-v4.1-flash";
pub const SUPERSEDED_LLM_MODELS: &[&str] = &[LEGACY_LLM_MODEL];
pub const DEFAULT_VISION_MODEL: &str = "anthropic/claude-haiku-5.5";
pub const DEFAULT_OPENROUTER_URL: &str = "https://openrouter.ai/api/v1";
pub const DEFAULT_DEEPSEEK_URL: &str = "https://api.deepseek.com/v1";
pub const DEFAULT_LLM_MODEL_PINNED: &str = "deepseek/deepseek-v4.1-flash-1017";
pub const DEFAULT_DEEPSEEK_MODEL: &str = "deepseek-flash";
const RETIRED_DEEPSEEK_MODELS: &[&str] = &["deepseek-chat", "deepseek-reasoner"];
pub const DEFAULT_EMBEDDER_ID: &str = "embeddinggemma-2-q8_0";
pub const TEMPLATE_BRIEF: &str = "brief";
pub const TEMPLATE_COMPLEMENT: &str = "complement";
pub const TEMPLATE_SUMMARY: &str = "summary";
pub const TEMPLATE_SAY: &str = "say";
pub const TEMPLATE_RECAP: &str = "recap";
pub const TEMPLATE_LIVE_CODE: &str = "livecode";

pub fn joins_conversation(template_id: &str) -> bool {
    template_id != TEMPLATE_RECAP
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct Settings {
    pub schema_version: u32,
    pub ui: UiSettings,
    pub onboarding: OnboardingSettings,
    pub vault: VaultSettings,
    pub audio: AudioSettings,
    pub stt: SttSettings,
    pub llm: LlmSettings,
    pub embedder: EmbedderSettings,
    pub docs: DocsSettings,
    pub overlay: OverlaySettings,
    pub capture: CaptureSettings,
    pub binds: Vec<BindSpec>,
    pub hold_delay_ms: u32,
    pub stealth: StealthSettings,
    pub updates: UpdateSettings,
    pub network: NetworkSettings,
    pub templates: Vec<Template>,
}

impl Default for Settings {
    fn default() -> Self {
        Self::defaults_for(Os::current())
    }
}

impl Settings {
    pub fn defaults_for(os: Os) -> Self {
        Self {
            schema_version: SETTINGS_SCHEMA_VERSION,
            ui: UiSettings::default(),
            onboarding: OnboardingSettings::default(),
            vault: VaultSettings::default(),
            audio: AudioSettings::default(),
            stt: SttSettings::default(),
            llm: LlmSettings::default(),
            embedder: EmbedderSettings::default(),
            docs: DocsSettings::default(),
            overlay: OverlaySettings::default(),
            capture: CaptureSettings::default(),
            binds: default_binds(os),
            hold_delay_ms: 250,
            stealth: StealthSettings::default(),
            updates: UpdateSettings::default(),
            network: NetworkSettings::default(),
            templates: default_templates(),
        }
    }

    pub fn migrate_templates(&mut self) -> bool {
        let mut changed = false;
        if self.schema_version < 2 {
            for t in &mut self.templates {
                if t.reasoning == Some(false) {
                    t.reasoning = None;
                    changed = true;
                }
            }
        }
        for mut builtin in default_templates() {
            if [TEMPLATE_SAY, TEMPLATE_RECAP, "explain", TEMPLATE_LIVE_CODE].contains(&builtin.id.as_str())
                && !self.templates.iter().any(|t| t.id == builtin.id)
            {
                builtin.names.ru = self.free_name(builtin.names.ru, |n| &n.ru);
                builtin.names.en = self.free_name(builtin.names.en, |n| &n.en);
                if builtin.id == TEMPLATE_LIVE_CODE {
                    let after = self.templates.iter().position(|t| t.id == TEMPLATE_BRIEF);
                    self.templates.insert(after.map_or(0, |i| i + 1), builtin);
                } else {
                    self.templates.push(builtin);
                }
                changed = true;
            }
        }
        changed
    }

    fn free_name(&self, wanted: String, of: fn(&LocalizedName) -> &String) -> String {
        let taken = |name: &str| {
            self.templates.iter().any(|t| {
                t.id != TEMPLATE_SUMMARY && of(&t.names).trim().to_lowercase() == name.to_lowercase()
            })
        };
        let mut name = wanted.clone();
        let mut n = 1;
        while taken(&name) {
            n += 1;
            name = format!("{wanted} {n}");
        }
        name
    }

    pub fn validate_templates(&self) -> crate::Result<()> {
        let bad = |d: String| crate::AppError::new(crate::ErrorCode::InvalidArgument).with_detail(d);
        let mut ids = std::collections::BTreeSet::new();
        let (mut ru, mut en) = (
            std::collections::BTreeSet::new(),
            std::collections::BTreeSet::new(),
        );
        for t in &self.templates {
            if t.id.trim().is_empty() || t.instruction.trim().is_empty() {
                return Err(bad(format!("template {:?} needs an id and an instruction", t.id)));
            }
            if t.names.ru.trim().is_empty() || t.names.en.trim().is_empty() {
                return Err(bad(format!("template {:?} needs a name", t.id)));
            }
            if !ids.insert(t.id.clone()) {
                return Err(bad(format!("duplicate template id {:?}", t.id)));
            }
            if t.id != TEMPLATE_SUMMARY
                && (!ru.insert(t.names.ru.trim().to_lowercase())
                    || !en.insert(t.names.en.trim().to_lowercase()))
            {
                return Err(bad(format!("duplicate template name of {:?}", t.id)));
            }
        }
        for id in [
            TEMPLATE_BRIEF,
            TEMPLATE_COMPLEMENT,
            TEMPLATE_SUMMARY,
            TEMPLATE_SAY,
            TEMPLATE_RECAP,
            "explain",
            TEMPLATE_LIVE_CODE,
        ] {
            if !ids.contains(id) {
                return Err(bad(format!("built-in template {id:?} cannot be deleted")));
            }
        }
        Ok(())
    }

    pub fn migrate_binds(&mut self, os: Os) -> bool {
        let added = self.add_missing_default_binds(os);
        self.repair_screenshot_binds(os) || added
    }

    fn add_missing_default_binds(&mut self, os: Os) -> bool {
        let mut changed = false;
        for d in default_binds(os) {
            if d.template.is_some() || self.binds.iter().any(|b| b.action == d.action) {
                continue;
            }
            if self.binds.iter().any(|b| b.trigger == d.trigger) {
                continue;
            }
            self.binds.push(d);
            changed = true;
        }
        changed
    }

    fn repair_screenshot_binds(&mut self, os: Os) -> bool {
        let defaults = default_binds(os);
        let want = |a: ActionId| defaults.iter().find(|b| b.action == a).map(|b| b.trigger.clone());
        let (Some(shot), Some(area)) = (want(ActionId::Screenshot), want(ActionId::ScreenshotArea)) else {
            return false;
        };
        let cur = |a: ActionId, b: &[BindSpec]| b.iter().find(|x| x.action == a).map(|x| x.trigger.clone());
        let (cs, ca) = (
            cur(ActionId::Screenshot, &self.binds),
            cur(ActionId::ScreenshotArea, &self.binds),
        );
        let swapped = cs.as_ref() == Some(&area) && ca.as_ref() == Some(&shot);
        let same = cs.is_some() && cs == ca;
        let shot_on_area = cs.as_ref() == Some(&area) && ca.is_none();
        let area_on_shot = ca.as_ref() == Some(&shot) && cs.is_none();
        if !(swapped || same || shot_on_area || area_on_shot) {
            return false;
        }
        for b in &mut self.binds {
            match b.action {
                ActionId::Screenshot => b.trigger = shot.clone(),
                ActionId::ScreenshotArea => b.trigger = area.clone(),
                _ => {}
            }
        }
        true
    }

    pub fn migrate_deepseek_models(&mut self) -> bool {
        let llm = &mut self.llm;
        let foreign = |m: &str| m.contains('/');
        let unusable =
            |m: &str| !m.starts_with("deepseek-") || m.contains(':') || RETIRED_DEEPSEEK_MODELS.contains(&m);
        if llm.provider != LlmProvider::Deepseek || !(unusable(&llm.model) || unusable(&llm.summary_model)) {
            return false;
        }
        if foreign(&llm.model) || foreign(&llm.summary_model) {
            let mut kept = ModelNames::openrouter();
            if foreign(&llm.model) {
                kept.model = llm.model.clone();
            }
            if foreign(&llm.summary_model) {
                kept.summary_model = llm.summary_model.clone();
            }
            llm.saved_models.insert(LlmProvider::Openrouter, kept);
        }
        for m in [&mut llm.model, &mut llm.summary_model] {
            if unusable(m) {
                *m = DEFAULT_DEEPSEEK_MODEL.into();
            }
        }
        true
    }

    pub fn apply_patch(&self, patch: &SettingsPatch) -> crate::Result<Settings> {
        let mut base = self.clone();
        let provider = patch.0.pointer("/llm/provider");
        if let Some(to) = provider.and_then(|p| LlmProvider::deserialize(p).ok()) {
            base.llm.switch_provider(to);
        }
        let mut v = serde_json::to_value(base).map_err(|e| {
            crate::AppError::new(crate::ErrorCode::SettingsInvalid).with_detail(e.to_string())
        })?;
        merge(&mut v, &patch.0);
        serde_json::from_value(v)
            .map_err(|e| crate::AppError::new(crate::ErrorCode::SettingsInvalid).with_detail(e.to_string()))
    }
}

fn merge(dst: &mut serde_json::Value, patch: &serde_json::Value) {
    match (dst, patch) {
        (d, p) if p.as_object().is_some_and(|o| o.contains_key("kind")) => *d = p.clone(),
        (serde_json::Value::Object(d), serde_json::Value::Object(p)) => {
            for (k, pv) in p {
                if pv.is_null() {
                    d.remove(k);
                } else {
                    merge(d.entry(k.clone()).or_insert(serde_json::Value::Null), pv);
                }
            }
        }
        (d, p) => *d = p.clone(),
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct SettingsPatch(#[specta(type = specta_typescript::Unknown)] pub serde_json::Value);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum UiLanguage {
    Auto,
    Ru,
    En,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct UiSettings {
    pub language: UiLanguage,
    pub font_px: u8,
}
impl Default for UiSettings {
    fn default() -> Self {
        Self {
            language: UiLanguage::Auto,
            font_px: 14,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct OnboardingSettings {
    pub step: u8,
    pub done: bool,
    pub recording_notice_ack: bool,
    pub tour_done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct VaultSettings {
    pub path: String,
    pub unsorted_dir: String,
    pub trash_dir: String,
}
impl Default for VaultSettings {
    fn default() -> Self {
        Self {
            path: DEFAULT_VAULT_PATH.into(),
            unsorted_dir: crate::UNSORTED_DIR.into(),
            trash_dir: crate::TRASH_DIR.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AecMode {
    Auto,
    On,
    Off,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct AudioSettings {
    pub default_source: Option<Target>,
    pub last_source: Option<Target>,
    pub last_scenario: Option<Scenario>,
    pub mic_device: Option<String>,
    pub aec: AecMode,
    pub keep_audio: bool,
    pub record_mic: MicMode,
    pub stop_after_lost_min: u32,
}
pub fn no_source() -> Target {
    Target::App("choose a source".into())
}

impl AudioSettings {
    pub fn start_source(&self, explicit: Option<&Target>) -> Target {
        explicit
            .or(self.last_source.as_ref().filter(|t| **t != no_source()))
            .or(self.default_source.as_ref())
            .cloned()
            .unwrap_or(Target::WholeSystem)
    }
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            default_source: None,
            last_source: None,
            last_scenario: None,
            mic_device: None,
            aec: AecMode::Auto,
            keep_audio: false,
            record_mic: MicMode::On,
            stop_after_lost_min: 60,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct SttSettings {
    pub engine: String,
    pub languages: Vec<LangTag>,
    pub last_languages: Vec<LangTag>,
    pub vocab_hints: Vec<String>,
    pub hallucination_phrases: Vec<String>,
    pub cloud_vendor: String,
    pub background_correction: bool,
    pub retranscribe_after: bool,
    pub retranscribe_cloud: bool,
    pub benchmark: Option<SttBenchmark>,
}
impl Default for SttSettings {
    fn default() -> Self {
        Self {
            engine: String::new(),
            languages: vec!["ru".into(), "en".into()],
            last_languages: vec![],
            vocab_hints: vec![],
            hallucination_phrases: vec![],
            cloud_vendor: "soniox".into(),
            background_correction: true,
            retranscribe_after: false,
            retranscribe_cloud: false,
            benchmark: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SttBenchmark {
    pub engine: String,
    pub rtf: f32,
    pub p95_final_ms: u32,
    pub app_version: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LlmProvider {
    Openrouter,
    Deepseek,
    Ollama,
    Lmstudio,
    LlamaServer,
    Custom,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct LlmSettings {
    pub provider: LlmProvider,
    pub base_url: String,
    pub model: String,
    pub reasoning: bool,
    pub data_collection_deny: bool,
    pub default_template: String,
    pub summary_model: String,
    pub pinned_provider: Option<String>,
    pub pinned_model: Option<String>,
    pub local_base_url: String,
    pub local_model: String,
    pub vision_model: String,
    pub local_vision_model: String,
    pub ask_context_tokens: u32,
    pub presend: bool,
    pub saved_models: BTreeMap<LlmProvider, ModelNames>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ModelNames {
    pub model: String,
    pub summary_model: String,
}

impl ModelNames {
    fn both(name: &str) -> Self {
        Self {
            model: name.into(),
            summary_model: name.into(),
        }
    }

    fn deepseek() -> Self {
        Self::both(DEFAULT_DEEPSEEK_MODEL)
    }

    fn openrouter() -> Self {
        Self {
            model: DEFAULT_LLM_MODEL.into(),
            summary_model: DEFAULT_LLM_MODEL_PINNED.into(),
        }
    }
}

impl LlmSettings {
    fn switch_provider(&mut self, to: LlmProvider) {
        let from = self.provider;
        if from == to {
            return;
        }
        let leaving = ModelNames {
            model: std::mem::take(&mut self.model),
            summary_model: std::mem::take(&mut self.summary_model),
        };
        let arriving = self.saved_models.get(&to).cloned().unwrap_or_else(|| match to {
            LlmProvider::Openrouter => ModelNames::openrouter(),
            LlmProvider::Deepseek => ModelNames::deepseek(),
            LlmProvider::Ollama | LlmProvider::Lmstudio | LlmProvider::LlamaServer | LlmProvider::Custom => {
                ModelNames::both("")
            }
        });
        self.saved_models.insert(from, leaving);
        self.model = arriving.model;
        self.summary_model = arriving.summary_model;
        self.provider = to;
    }

    pub fn pin_for(&self, model: &str) -> Option<String> {
        self.pinned_provider
            .clone()
            .filter(|_| self.pinned_model.as_deref().is_none_or(|m| m == model))
    }
}

impl Default for LlmSettings {
    fn default() -> Self {
        Self {
            provider: LlmProvider::Openrouter,
            base_url: DEFAULT_OPENROUTER_URL.into(),
            model: DEFAULT_LLM_MODEL.into(),
            reasoning: false,
            data_collection_deny: true,
            default_template: TEMPLATE_BRIEF.into(),
            summary_model: DEFAULT_LLM_MODEL_PINNED.into(),
            pinned_provider: None,
            pinned_model: None,
            local_base_url: String::new(),
            local_model: String::new(),
            vision_model: DEFAULT_VISION_MODEL.into(),
            local_vision_model: String::new(),
            ask_context_tokens: 0,
            presend: true,
            saved_models: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum EmbedderMode {
    Local,
    Cloud,
    Off,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct EmbedderSettings {
    pub mode: EmbedderMode,
    pub model: String,
    pub cloud_model: String,
}
impl Default for EmbedderSettings {
    fn default() -> Self {
        Self {
            mode: EmbedderMode::Local,
            model: DEFAULT_EMBEDDER_ID.into(),
            cloud_model: "google/gemini-embedding-001".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct DocsSettings {
    pub pinned_budget_tokens: u32,
    pub warn_slow_mb: u32,
    pub max_file_mb: u32,
    pub ocr: bool,
    pub retrieved_budget_tokens: u32,
}
impl Default for DocsSettings {
    fn default() -> Self {
        Self {
            pinned_budget_tokens: 6000,
            warn_slow_mb: 25,
            max_file_mb: 500,
            ocr: true,
            retrieved_budget_tokens: 6000,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum OverlayVisibility {
    RecordingOnly,
    Manual,
    Pill,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PillEdge {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ToneMode {
    Auto,
    Light,
    Dark,
}

pub const DEFAULT_ACCENT: &str = "#8ba6c4";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct OverlaySettings {
    pub opacity: u8,
    pub font_px: u8,
    pub display: String,
    pub positions: BTreeMap<String, OverlayPos>,
    pub pill_positions: BTreeMap<String, OverlayPos>,
    pub size: Option<OverlaySize>,
    pub visibility: OverlayVisibility,
    pub pill_edge: PillEdge,
    pub tone_mode: ToneMode,
    pub accent: String,
    pub adaptive_scrim: bool,
}
impl Default for OverlaySettings {
    fn default() -> Self {
        Self {
            opacity: 25,
            font_px: 14,
            display: "primary".into(),
            positions: BTreeMap::new(),
            pill_positions: BTreeMap::new(),
            size: None,
            visibility: OverlayVisibility::RecordingOnly,
            pill_edge: PillEdge::Right,
            tone_mode: ToneMode::Auto,
            accent: DEFAULT_ACCENT.into(),
            adaptive_scrim: false,
        }
    }
}

impl OverlaySettings {
    pub fn sampler_wanted(&self) -> bool {
        self.adaptive_scrim
    }

    pub fn effective_tone_mode(&self) -> ToneMode {
        match (self.adaptive_scrim, self.tone_mode) {
            (true, m) => m,
            (false, ToneMode::Light) => ToneMode::Light,
            (false, _) => ToneMode::Dark,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct OverlaySize {
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct OverlayPos {
    pub x: f64,
    pub y: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bottom: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<Rect>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum CaptureMonitors {
    All,
    Primary,
    Active,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum CaptureSource {
    OneApp,
    WholeSystem,
}

impl CaptureSource {
    pub fn of_target(t: Option<&Target>) -> Self {
        match t {
            Some(Target::WholeSystem) => Self::WholeSystem,
            _ => Self::OneApp,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct CaptureSettings {
    pub monitors: CaptureMonitors,
    pub default_source: CaptureSource,
}
impl Default for CaptureSettings {
    fn default() -> Self {
        Self {
            monitors: CaptureMonitors::Active,
            default_source: CaptureSource::OneApp,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct StealthSettings {
    pub hide_main: bool,
    pub overlay_capture_visible: bool,
    pub verify_interval_ms: u32,
}
impl Default for StealthSettings {
    fn default() -> Self {
        Self {
            hide_main: false,
            overlay_capture_visible: false,
            verify_interval_ms: 1000,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct UpdateSettings {
    pub check_daily: bool,
    pub last_checked: Option<String>,
    pub skipped_version: Option<String>,
    pub auto_install: bool,
}
impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            check_daily: true,
            last_checked: None,
            skipped_version: None,
            auto_install: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct NetworkSettings {
    pub proxy: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ProxySource {
    Env,
    Windows,
    Macos,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct NetworkStatus {
    pub system_proxy: Option<String>,
    pub system_source: Option<ProxySource>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct NetworkCheck {
    pub ok: bool,
    pub status: Option<u16>,
    pub ms: u32,
    pub via: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LocalizedName {
    pub ru: String,
    pub en: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Template {
    pub id: String,
    pub names: LocalizedName,
    pub instruction: String,
    #[serde(default)]
    pub needs_my_answer: bool,
    #[serde(default)]
    pub vision: bool,
    #[serde(default)]
    pub reasoning: Option<bool>,
}

pub fn default_templates() -> Vec<Template> {
    vec![
        Template {
            id: TEMPLATE_BRIEF.into(),
            names: LocalizedName {
                ru: "Кратко".into(),
                en: "Brief".into(),
            },
            instruction: "Кратко ответь на вопрос, заданный в системе/приложении.".into(),
            needs_my_answer: false,
            vision: false,
            reasoning: None,
        },
        short_template(TEMPLATE_LIVE_CODE, "Лайвкодинг", "Live coding", "Я пишу код руками на живом собеседовании или на работе и повторяю его за тобой. Сначала два-три коротких предложения, которые я произнесу вслух: как решаю и почему так. Без заголовка и без кода. Потом решение по шагам. Каждый шаг: одна короткая фраза от первого лица, которую можно сказать вслух, отдельной строкой жирным, и сразу под ней блок кода в тройных обратных кавычках. Блоки идут в том порядке, в каком код пишут сверху вниз, начиная с импортов и объявления функции, и вместе дают полное рабочее решение без пропусков и повторов: код не дописывают выше уже показанного. Язык и стиль кода бери из задачи и с экрана. Не пиши комментарии в коде и ничего после последнего блока. Все фразы на языке вопроса: if the question is in English, write every spoken phrase in English."),
        Template {
            id: TEMPLATE_COMPLEMENT.into(),
            names: LocalizedName {
                ru: "Дополни мой ответ".into(),
                en: "Complement my answer".into(),
            },
            instruction: "Я уже ответил. Добавь недостающие детали, не повторяя сказанное.".into(),
            needs_my_answer: true,
            vision: false,
            reasoning: None,
        },
        summary_template(),
        short_template("explain", "Объясни", "Explain", "Кратко объясни последнюю мысль или термин простыми словами на языке разговора."),
        short_template(TEMPLATE_SAY, "Что сказать?", "What to say?", "Кратко предложи, что сказать дальше по контексту созвона. Ответь одной-двумя короткими фразами на языке разговора."),
        short_template(TEMPLATE_RECAP, "Рекап", "Recap", "Кратко перескажи главные мысли последних пяти минут разговора. Ответь не более чем в трёх коротких пунктах на языке разговора."),
    ]
}

fn short_template(id: &str, ru: &str, en: &str, instruction: &str) -> Template {
    Template {
        id: id.into(),
        names: LocalizedName {
            ru: ru.into(),
            en: en.into(),
        },
        instruction: instruction.into(),
        needs_my_answer: false,
        vision: false,
        reasoning: None,
    }
}

pub fn summary_template() -> Template {
    Template {
        id: TEMPLATE_SUMMARY.into(),
        names: LocalizedName {
            ru: "Резюме".into(),
            en: "Summary".into(),
        },
        instruction: "Сделай краткое резюме созвона: ключевые темы, решения, договорённости и следующие шаги. Отвечай на языке разговора.".into(),
        needs_my_answer: false,
        vision: false,
        reasoning: None,
    }
}

pub fn default_binds(os: Os) -> Vec<BindSpec> {
    let mac = os == Os::Macos;
    let primary = if mac { Mods::META } else { Mods::CTRL };
    let primary_shift = if mac { Mods::META_SHIFT } else { Mods::CTRL_SHIFT };
    let combo = |action, mods, key: &str| BindSpec {
        action,
        trigger: Trigger::Combo {
            mods,
            key: KeyCode::new(key),
        },
        swallow: false,
        template: None,
    };
    vec![
        combo(ActionId::AskBrief, primary, "Enter"),
        combo(ActionId::AskComplement, primary_shift, "Enter"),
        combo(ActionId::Screenshot, primary_shift, "KeyS"),
        combo(ActionId::ScreenshotArea, primary_shift, "KeyA"),
        combo(ActionId::ToggleInteractive, primary_shift, "KeyI"),
        combo(ActionId::ToggleOverlay, primary, "Backslash"),
        combo(ActionId::ToggleRecord, primary_shift, "KeyR"),
        combo(ActionId::MarkMoment, primary_shift, "KeyB"),
        BindSpec {
            action: ActionId::MoveHold,
            trigger: Trigger::ModifierOnly { mods: Mods::ALT },
            swallow: false,
            template: None,
        },
        BindSpec {
            action: ActionId::ClickHold,
            trigger: Trigger::ModifierOnly { mods: Mods::CTRL },
            swallow: false,
            template: None,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_settings_load_and_deepseek_round_trips() {
        let mut value = serde_json::to_value(Settings::defaults_for(Os::Macos)).unwrap();
        value["llm"].as_object_mut().unwrap().remove("provider");
        let old: Settings = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(old.llm.provider, LlmProvider::Openrouter);
        value["llm"]["provider"] = serde_json::json!("deepseek");
        let parsed: Settings = serde_json::from_value(value).unwrap();
        assert_eq!(parsed.llm.provider, LlmProvider::Deepseek);
        let encoded = serde_json::to_value(parsed).unwrap();
        assert_eq!(encoded["llm"]["provider"], "deepseek");
    }

    #[test]
    fn each_provider_keeps_its_own_model_names() {
        let to = |s: &Settings, llm: serde_json::Value| {
            s.apply_patch(&SettingsPatch(serde_json::json!({ "llm": llm })))
                .unwrap()
        };
        let mut start = Settings::defaults_for(Os::Macos);
        start.llm.model = "vendor/mine".into();
        start.llm.summary_model = "vendor/mine-long".into();

        let direct = to(&start, serde_json::json!({ "provider": "deepseek" }));
        assert_eq!(direct.llm.model, "deepseek-flash");
        assert_eq!(direct.llm.summary_model, "deepseek-flash");

        let typed = to(&direct, serde_json::json!({ "model": "deepseek-v4-pro" }));
        let back = to(&typed, serde_json::json!({ "provider": "openrouter" }));
        assert_eq!(back.llm.model, "vendor/mine");
        assert_eq!(back.llm.summary_model, "vendor/mine-long");

        let again = to(&back, serde_json::json!({ "provider": "deepseek" }));
        assert_eq!(again.llm.model, "deepseek-v4-pro");

        let own = to(&start, serde_json::json!({ "provider": "custom" }));
        let own = to(&own, serde_json::json!({ "model": "house-model" }));
        let back = to(&own, serde_json::json!({ "provider": "openrouter" }));
        assert_eq!(back.llm.model, "vendor/mine");
    }

    #[test]
    fn a_first_visit_never_carries_the_left_providers_names_over() {
        let to = |s: &Settings, provider: &str| {
            let patch = serde_json::json!({ "llm": { "provider": provider } });
            s.apply_patch(&SettingsPatch(patch)).unwrap().llm
        };
        let names = |l: LlmSettings| (l.model, l.summary_model);
        let both = |a: &str, b: &str| (a.to_string(), b.to_string());
        let mut start = Settings::defaults_for(Os::Macos);
        start.llm.model = "vendor/mine".into();
        start.llm.summary_model = "vendor/mine-long".into();

        assert_eq!(names(to(&start, "custom")), both("", ""));
        for local in ["ollama", "lmstudio", "llama_server"] {
            assert_eq!(names(to(&start, local)), both("", ""));
        }
        start.llm.local_model = "qwen3".into();
        assert_eq!(names(to(&start, "ollama")), both("", ""));

        start.llm.provider = LlmProvider::Ollama;
        start.llm.model = "llama3:8b".into();
        assert_eq!(
            names(to(&start, "openrouter")),
            both(DEFAULT_LLM_MODEL, DEFAULT_LLM_MODEL_PINNED)
        );
    }

    #[test]
    fn a_direct_deepseek_setup_keeps_only_names_deepseek_answers_to() {
        let after = |name: &str| {
            let mut s = Settings::defaults_for(Os::Macos);
            s.llm.provider = LlmProvider::Deepseek;
            s.llm.model = name.into();
            s.llm.summary_model = name.into();
            s.migrate_deepseek_models();
            s.llm.model
        };
        for foreign in [
            "llama3:8b",
            "deepseek-r1:8b",
            "qwen3",
            "gpt-oss",
            "vendor/model",
            "deepseek-chat",
            "",
        ] {
            assert_eq!(after(foreign), DEFAULT_DEEPSEEK_MODEL, "{foreign}");
        }
        for own in ["deepseek-flash", "deepseek-v4-pro", "deepseek-v4-flash"] {
            assert_eq!(after(own), own);
        }
    }

    #[test]
    fn overlay_size_is_optional_and_round_trips() {
        let old: OverlaySettings = serde_json::from_str(r#"{"opacity": 50, "font_px": 14}"#).unwrap();
        assert_eq!(old.size, None);
        let mut s = OverlaySettings::default();
        assert_eq!(s.size, None);
        s.size = Some(OverlaySize { w: 720.0, h: 460.0 });
        let back: OverlaySettings = serde_json::from_value(serde_json::to_value(&s).unwrap()).unwrap();
        assert_eq!(back.size, Some(OverlaySize { w: 720.0, h: 460.0 }));
        let patched: OverlaySettings = serde_json::from_str(r#"{"size": {"w": 800, "h": 500}}"#).unwrap();
        assert_eq!(patched.size, Some(OverlaySize { w: 800.0, h: 500.0 }));
    }

    #[test]
    fn migration_adds_new_builtin_templates_without_replacing_user_settings() {
        let mut settings = Settings::defaults_for(Os::Macos);
        settings
            .templates
            .retain(|t| t.id != TEMPLATE_SAY && t.id != TEMPLATE_RECAP);
        settings.templates[0].instruction = "My edited brief prompt".into();
        settings.templates[0].reasoning = Some(false);
        settings.schema_version = 1;
        settings.templates.push(Template {
            id: "my-template".into(),
            names: LocalizedName {
                ru: "Мой шаблон".into(),
                en: "My template".into(),
            },
            instruction: "Keep this prompt".into(),
            needs_my_answer: false,
            vision: false,
            reasoning: Some(true),
        });
        let original_binds = settings.binds.clone();

        assert!(settings.migrate_templates());
        assert!(!settings.migrate_templates());
        assert_eq!(
            settings
                .templates
                .iter()
                .find(|t| t.id == TEMPLATE_BRIEF)
                .unwrap()
                .instruction,
            "My edited brief prompt"
        );
        assert_eq!(
            settings
                .templates
                .iter()
                .find(|t| t.id == "my-template")
                .unwrap()
                .instruction,
            "Keep this prompt"
        );
        assert_eq!(settings.binds, original_binds);
        assert_eq!(settings.templates[0].reasoning, None);
        assert!(settings.templates.iter().any(|t| t.id == TEMPLATE_SAY));
        assert!(settings.templates.iter().any(|t| t.id == TEMPLATE_RECAP));
        settings.validate_templates().unwrap();
    }

    #[test]
    fn a_users_style_with_a_builtin_name_does_not_block_later_edits() {
        let mut settings = Settings::defaults_for(Os::Macos);
        settings.templates.retain(|t| t.id != TEMPLATE_LIVE_CODE);
        for (id, ru, en) in [
            ("mine", "лайвкодинг", "My style"),
            ("other", "Мой", "Live coding 2"),
        ] {
            settings.templates.push(Template {
                id: id.into(),
                names: LocalizedName {
                    ru: ru.into(),
                    en: en.into(),
                },
                instruction: "Keep".into(),
                needs_my_answer: false,
                vision: false,
                reasoning: None,
            });
        }
        assert!(settings.migrate_templates());
        settings.validate_templates().unwrap();
        let added = settings
            .templates
            .iter()
            .find(|t| t.id == TEMPLATE_LIVE_CODE)
            .unwrap();
        assert_eq!(
            (added.names.ru.as_str(), added.names.en.as_str()),
            ("Лайвкодинг 2", "Live coding")
        );
    }
}
