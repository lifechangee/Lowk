use crate::templates::TemplateSet;
use crate::util::*;
use lowk_types::*;
use parking_lot::Mutex;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

pub const SETTINGS_FILE: &str = "settings.toml";
const OLLAMA_URL: &str = "http://127.0.0.1:11434/v1";
const LOCAL_ENGINE: &str = "nemotron-local";

pub struct FileSettingsStore {
    path: PathBuf,
    cur: Mutex<Settings>,
    unknown: Mutex<Option<Value>>,
    subs: Mutex<Vec<Sender<Settings>>>,
    warning: Mutex<Option<String>>,
}

fn strip_nulls(v: &mut Value) {
    match v {
        Value::Object(m) => {
            m.retain(|_, x| !x.is_null());
            m.values_mut().for_each(strip_nulls);
        }
        Value::Array(a) => {
            a.retain(|x| !x.is_null());
            a.iter_mut().for_each(strip_nulls);
        }
        _ => {}
    }
}

fn unknown_keys(raw: &Value, known: &Value) -> Value {
    match (raw, known) {
        (Value::Object(r), Value::Object(k)) => Value::Object(
            r.iter()
                .filter_map(|(key, value)| match k.get(key) {
                    None => Some((key.clone(), value.clone())),
                    Some(known) => Some((key.clone(), unknown_keys(value, known)))
                        .filter(|(_, v)| v.as_object().is_some_and(|o| !o.is_empty())),
                })
                .collect(),
        ),
        _ => Value::Null,
    }
}

fn keep_unknown(typed: &mut Value, unknown: &Value) {
    if let (Value::Object(t), Value::Object(u)) = (typed, unknown) {
        for (k, uv) in u {
            match t.get_mut(k) {
                Some(tv) => keep_unknown(tv, uv),
                None => {
                    t.insert(k.clone(), uv.clone());
                }
            }
        }
    }
}

fn unknown_in(raw: &Value, typed: &Settings) -> Result<Value> {
    let known = serde_json::to_value(typed).map_err(|e| err(ErrorCode::SettingsInvalid, e.to_string()))?;
    Ok(unknown_keys(raw, &known))
}

fn back_up(path: &Path) -> std::io::Result<()> {
    let free = (1..)
        .map(|n| match n {
            1 => path.with_extension("toml.bad"),
            _ => path.with_extension(format!("toml.bad{n}")),
        })
        .find(|p| !p.exists())
        .expect("unbounded range");
    fs::copy(path, free).map(drop)
}

fn take(doc: &mut Value, at: &str, value: Value) -> bool {
    let Some(slot) = doc.pointer_mut(at) else {
        return true;
    };
    let before = std::mem::replace(slot, value);
    let read = serde_json::from_value::<Settings>(doc.clone()).is_ok();
    if let (false, Some(slot)) = (read, doc.pointer_mut(at)) {
        *slot = before;
    }
    read
}

fn private_where_unread(s: &mut Settings, unread: impl Fn(&str) -> bool) {
    if unread("llm") {
        s.llm.provider = LlmProvider::Ollama;
        s.llm.base_url = OLLAMA_URL.into();
        s.llm.model.clear();
        s.llm.summary_model.clear();
        s.llm.presend = false;
    }
    if unread("stealth") {
        s.stealth.hide_main = true;
    }
    if unread("stt") {
        s.stt.engine = LOCAL_ENGINE.into();
    }
    if unread("audio") {
        s.audio.record_mic = MicMode::Off;
    }
    if (unread("audio") || unread("audio.last_source")) && s.audio.default_source.is_none() {
        s.audio.default_source = Some(no_source());
    }
}

fn read_what_can_be_read(raw: &mut Value) -> Result<(Settings, String)> {
    let bad = |e: serde_json::Error| err(ErrorCode::SettingsInvalid, e.to_string());
    let mut doc = serde_json::to_value(Settings::default()).map_err(bad)?;
    let mut unread = vec![];
    if let Some(audio) = raw.get_mut("audio").and_then(Value::as_object_mut) {
        let source = audio.get("last_source");
        if source.is_some_and(|v| serde_json::from_value::<Option<Target>>(v.clone()).is_err()) {
            audio.remove("last_source");
            unread.push("audio.last_source".to_string());
        }
    }
    for (name, section) in raw.as_object().into_iter().flatten() {
        if take(&mut doc, &format!("/{name}"), section.clone()) {
            continue;
        }
        unread.push(name.clone());
        for words in ["vocab_hints", "hallucination_phrases"] {
            if let (true, Some(v)) = (name == "stt", section.get(words)) {
                take(&mut doc, &format!("/stt/{words}"), v.clone());
            }
        }
        if name == "binds" || name == "templates" {
            let mut kept = vec![];
            for item in section.as_array().into_iter().flatten() {
                kept.push(item.clone());
                if !take(&mut doc, &format!("/{name}"), Value::Array(kept.clone())) {
                    kept.pop();
                }
            }
        }
    }
    if let Some(raw) = raw.as_object_mut() {
        raw.retain(|name, _| !unread.contains(name));
    }
    let mut settings: Settings = serde_json::from_value(doc).map_err(bad)?;
    private_where_unread(&mut settings, |name| unread.iter().any(|u| u == name));
    let warning = unread.iter().map(|u| format!("{u} ignored")).collect::<Vec<_>>();
    Ok((settings, warning.join("; ")))
}

fn migrate_hold_delay(settings: &mut Settings) -> bool {
    if settings.schema_version < 3 && settings.hold_delay_ms == 500 {
        settings.hold_delay_ms = 250;
        true
    } else {
        false
    }
}

fn migrate_model_names(settings: &mut Settings) -> bool {
    let replaced = settings.migrate_deepseek_models();
    if replaced {
        tracing::warn!("a model name DeepSeek does not serve was replaced");
    }
    replaced
}

impl FileSettingsStore {
    pub fn open(config_dir: &Path) -> Result<Self> {
        fs::create_dir_all(config_dir)?;
        let path = config_dir.join(SETTINGS_FILE);
        let mut warning = None;
        let defaults = |lost| {
            let mut settings = Settings::default();
            private_where_unread(&mut settings, |_| lost);
            (settings, Value::Null, true, None, false)
        };
        let mut writable = true;
        let (settings, raw, fresh, parse_warning, visibility_migrated) = match fs::read_to_string(&path) {
            Ok(t) => match Self::parse(&t) {
                Ok((s, raw, parse_warning, migrated)) => (s, raw, false, parse_warning, migrated),
                Err(e) => {
                    writable = back_up(&path).is_ok();
                    warning = e.detail.clone();
                    defaults(true)
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => defaults(false),
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                writable = back_up(&path).is_ok();
                warning = Some(format!("settings file is not text: {e}"));
                defaults(true)
            }
            Err(e) => {
                writable = false;
                warning = Some(format!("settings file cannot be read: {e}"));
                defaults(true)
            }
        };
        if let Some(w) = parse_warning {
            tracing::warn!(warning = %w, "ignored malformed settings field");
            warning = Some(w);
            writable = back_up(&path).is_ok();
        }
        let recovered_field = warning.is_some();
        let mut settings = settings;
        let migrated = visibility_migrated || (!fresh && settings.migrate_binds(Os::current()));
        let migrated = (!fresh && settings.migrate_templates()) || migrated;
        let migrated = (!fresh && migrate_hold_delay(&mut settings)) || migrated;
        let migrated = (!fresh && migrate_model_names(&mut settings)) || migrated;
        if fresh {
            settings.templates = TemplateSet::defaults().into_vec();
        }
        let unknown = writable.then(|| unknown_in(&raw, &settings)).transpose()?;
        let store = Self {
            path,
            cur: Mutex::new(settings),
            unknown: Mutex::new(unknown),
            subs: Mutex::new(vec![]),
            warning: Mutex::new(warning),
        };
        let needs_write = fresh
            || migrated
            || recovered_field
            || store.cur.lock().schema_version != SETTINGS_SCHEMA_VERSION;
        if needs_write && writable {
            let mut cur = store.cur.lock();
            cur.schema_version = SETTINGS_SCHEMA_VERSION;
            store.write(&cur)?;
        }
        Ok(store)
    }

    fn parse(text: &str) -> Result<(Settings, Value, Option<String>, bool)> {
        let bad = |e: String| err(ErrorCode::SettingsInvalid, e);
        let t: toml::Value = toml::from_str(text).map_err(|e| bad(e.to_string()))?;
        let mut raw = serde_json::to_value(&t).map_err(|e| bad(e.to_string()))?;
        let visibility_migrated = raw.pointer_mut("/overlay/visibility").is_some_and(|v| {
            if v.as_str() == Some("always") {
                *v = Value::String("recording_only".into());
                true
            } else {
                false
            }
        });
        match serde_json::from_value::<Settings>(raw.clone()) {
            Ok(s) => Ok((s, raw, None, visibility_migrated)),
            Err(_) => {
                let (s, warning) = read_what_can_be_read(&mut raw)?;
                Ok((s, raw, Some(warning), visibility_migrated))
            }
        }
    }

    fn render(&self, s: &Settings) -> Result<String> {
        let mut v = serde_json::to_value(s).map_err(|e| err(ErrorCode::SettingsInvalid, e.to_string()))?;
        strip_nulls(&mut v);
        match self.unknown.lock().as_ref() {
            Some(unknown) => keep_unknown(&mut v, unknown),
            None => {
                return Err(err(
                    ErrorCode::SettingsInvalid,
                    "the settings file cannot be read, so it is not overwritten",
                ))
            }
        }
        let t = toml::Value::try_from(&v).map_err(|e| err(ErrorCode::SettingsInvalid, e.to_string()))?;
        let body = toml::to_string_pretty(&t).map_err(|e| err(ErrorCode::SettingsInvalid, e.to_string()))?;
        Ok(format!(
            "# Lowk settings. Safe to edit while the app is closed.\n{body}"
        ))
    }

    fn write(&self, s: &Settings) -> Result<()> {
        atomic_write(&self.path, self.render(s)?.as_bytes())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load_warning(&self) -> Option<String> {
        self.warning.lock().clone()
    }

    pub fn dismiss_warning(&self) {
        *self.warning.lock() = None;
    }

    pub fn reload(&self) -> Result<Settings> {
        let mut cur = self.cur.lock();
        let text = fs::read_to_string(&self.path)?;
        let (mut s, raw, parse_warning, visibility_migrated) = Self::parse(&text)?;
        let mut writable = true;
        if let Some(w) = &parse_warning {
            tracing::warn!(warning = %w, "ignored malformed settings field");
            *self.warning.lock() = Some(w.clone());
            writable = back_up(&self.path).is_ok();
        }
        *self.unknown.lock() = writable.then(|| unknown_in(&raw, &s)).transpose()?;
        let migrated = visibility_migrated || s.migrate_binds(Os::current());
        let migrated = migrate_hold_delay(&mut s) || migrated;
        let migrated = migrate_model_names(&mut s) || migrated;
        let old_schema = s.schema_version < SETTINGS_SCHEMA_VERSION;
        if old_schema {
            s.schema_version = SETTINGS_SCHEMA_VERSION;
        }
        let changed = *cur != s;
        *cur = s.clone();
        if writable && (migrated || old_schema || parse_warning.is_some()) {
            self.write(&s)?;
        }
        if changed {
            self.notify(&s);
        }
        Ok(s)
    }

    fn notify(&self, s: &Settings) {
        self.subs.lock().retain(|tx| tx.send(s.clone()).is_ok());
    }

    pub fn set_templates(&self, t: &TemplateSet) -> Result<Settings> {
        self.patch(t.to_patch())
    }
}

impl SettingsStore for FileSettingsStore {
    fn get(&self) -> Settings {
        self.cur.lock().clone()
    }

    fn patch(&self, p: SettingsPatch) -> Result<Settings> {
        let mut cur = self.cur.lock();
        let next = cur.apply_patch(&p)?;
        if next == *cur {
            return Ok(next);
        }
        if next.templates != cur.templates {
            next.validate_templates()?;
        }
        self.write(&next)?;
        *cur = next.clone();
        self.notify(&next);
        Ok(next)
    }

    fn subscribe(&self) -> Receiver<Settings> {
        let (tx, rx) = channel();
        self.subs.lock().push(tx);
        rx
    }
}
