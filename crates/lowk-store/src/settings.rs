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

fn reads(v: &Value) -> bool {
    serde_json::from_value::<Settings>(v.clone()).is_ok()
}

fn node<'a>(v: &'a mut Value, path: &[String]) -> &'a mut Value {
    path.iter().fold(v, |v, key| &mut v[key.as_str()])
}

fn put(doc: &mut Value, path: &[String], value: Option<Value>) {
    let (key, parent) = path.split_last().expect("a key path");
    let parent = node(doc, parent);
    match (value, parent) {
        (Some(value), parent) => parent[key.as_str()] = value,
        (None, Value::Object(parent)) => {
            parent.remove(key);
        }
        (None, _) => {}
    }
}

fn salvage(doc: &mut Value, path: &mut Vec<String>, raw: &Value, dropped: &mut Vec<String>) {
    let Value::Object(raw) = raw else { return };
    for (key, value) in raw {
        let before = node(doc, path).get(key).cloned();
        path.push(key.clone());
        put(doc, path, Some(value.clone()));
        if !reads(doc) {
            put(doc, path, before.clone());
            match (&before, value) {
                (Some(Value::Object(_)), Value::Object(_)) => salvage(doc, path, value, dropped),
                (Some(Value::Array(_)), Value::Array(items)) => {
                    let mut kept = vec![];
                    for item in items {
                        kept.push(item.clone());
                        put(doc, path, Some(Value::Array(kept.clone())));
                        if !reads(doc) {
                            kept.pop();
                            dropped.push(path.join("."));
                        }
                    }
                    put(doc, path, Some(Value::Array(kept)));
                }
                _ => dropped.push(path.join(".")),
            }
        }
        path.pop();
    }
}

fn keep_private(doc: &mut Value, dropped: &[String]) {
    let lost = |name: &str| {
        dropped
            .iter()
            .any(|d| d == name || name.strip_prefix(d.as_str()).is_some_and(|k| k.starts_with('.')))
    };
    if lost("llm.provider") || lost("llm.base_url") {
        doc["llm"]["provider"] = Value::from("ollama");
        doc["llm"]["base_url"] = Value::from(OLLAMA_URL);
    }
    if lost("llm.presend") {
        doc["llm"]["presend"] = Value::from(false);
    }
    if lost("stealth.hide_main") {
        doc["stealth"]["hide_main"] = Value::from(true);
    }
    if lost("audio.record_mic") {
        doc["audio"]["record_mic"] = Value::from("off");
    }
}

fn read_what_can_be_read(raw: &Value) -> Result<(Settings, String)> {
    let bad = |e: serde_json::Error| err(ErrorCode::SettingsInvalid, e.to_string());
    let mut doc = serde_json::to_value(Settings::default()).map_err(bad)?;
    let mut dropped = vec![];
    salvage(&mut doc, &mut vec![], raw, &mut dropped);
    keep_private(&mut doc, &dropped);
    let settings = serde_json::from_value(doc).map_err(bad)?;
    let warning = dropped.iter().map(|d| format!("{d} ignored")).collect::<Vec<_>>();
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

impl FileSettingsStore {
    pub fn open(config_dir: &Path) -> Result<Self> {
        fs::create_dir_all(config_dir)?;
        let path = config_dir.join(SETTINGS_FILE);
        let mut warning = None;
        let defaults = |fresh| (Settings::default(), Value::Null, fresh, None, false);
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
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => defaults(true),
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
                let (s, warning) = read_what_can_be_read(&raw)?;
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
