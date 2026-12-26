use crate::log_clean::{clean_log, known_model, known_template, HIDDEN};
use lowk_types::*;
use regex::{Captures, Regex};
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::sync::OnceLock;

pub const REDACTED: &str = "[redacted]";

pub struct Report {
    pub version: String,
    pub commit: String,
    pub build_date: String,
    pub hw: HwProbe,
    pub engines: Value,
    pub settings: Value,
    pub log: Option<std::io::Result<Vec<u8>>>,
    pub prev_log: Option<std::io::Result<Vec<u8>>>,
    pub home: String,
    pub secrets: Vec<String>,
    pub created: u64,
}

struct Patterns {
    bearer: Regex,
    key: Regex,
    google: Regex,
    github: Regex,
    assign: Regex,
    userinfo: Regex,
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        bearer: Regex::new(r"(?i)\bBearer\s+[A-Za-z0-9._~+/=\-]{6,}").expect("regex"),
        key: Regex::new(r"\b(?:sk|pk|rk)-[A-Za-z0-9_\-]{6,}").expect("regex"),
        google: Regex::new(r"AIza[A-Za-z0-9_\-]{20,}").expect("regex"),
        github: Regex::new(r"\bgh[pousr]_[A-Za-z0-9]{20,}").expect("regex"),
        assign: Regex::new(
            r#"(?i)("?(?:api[_-]?key|authorization|access[_-]?token|token|secret|password|passwd)"?\s*[:=]\s*)("?)[^\s",;}\]]+"#,
        )
        .expect("regex"),
        userinfo: Regex::new(r"(://)[^/\s?#]+@").expect("regex"),
    })
}

pub fn redact_text(s: &str, home: &str, secrets: &[String]) -> String {
    let mut out = s.to_string();
    for v in secrets.iter().filter(|v| v.trim().len() >= 4) {
        out = out.replace(v.trim(), REDACTED);
    }
    let p = patterns();
    out = p.userinfo.replace_all(&out, "$1[redacted]@").into_owned();
    out = p.bearer.replace_all(&out, "Bearer [redacted]").into_owned();
    out = p.key.replace_all(&out, "[redacted-key]").into_owned();
    out = p.google.replace_all(&out, "[redacted-key]").into_owned();
    out = p.github.replace_all(&out, "[redacted-key]").into_owned();
    out = p
        .assign
        .replace_all(&out, |c: &Captures| format!("{}{}{REDACTED}", &c[1], &c[2]))
        .into_owned();
    scrub_home(&out, home)
}

fn scrub_home(s: &str, home: &str) -> String {
    let home = home.trim_end_matches(['/', '\\']);
    if home.len() < 3 {
        return s.to_string();
    }
    let mut out = s.replace(home, "~");
    let fwd = home.replace('\\', "/");
    if fwd != home {
        out = out.replace(&fwd, "~");
    }
    out
}

fn looks_like_path(s: &str) -> bool {
    let b = s.as_bytes();
    s.starts_with('/')
        || s.starts_with("~/")
        || s.starts_with("\\\\")
        || (b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
}

const SHOWN: &[&str] = &[
    "schema_version",
    "ui.language",
    "ui.font_px",
    "onboarding.step",
    "onboarding.done",
    "onboarding.recording_notice_ack",
    "onboarding.tour_done",
    "vault.path",
    "audio.default_source.kind",
    "audio.last_source.kind",
    "audio.last_scenario",
    "audio.aec",
    "audio.keep_audio",
    "audio.record_mic",
    "audio.stop_after_lost_min",
    "stt.engine",
    "stt.languages",
    "stt.last_languages",
    "stt.cloud_vendor",
    "stt.background_correction",
    "stt.retranscribe_after",
    "stt.retranscribe_cloud",
    "stt.benchmark.engine",
    "stt.benchmark.rtf",
    "stt.benchmark.p95_final_ms",
    "stt.benchmark.app_version",
    "llm.provider",
    "llm.base_url",
    "llm.model",
    "llm.reasoning",
    "llm.data_collection_deny",
    "llm.default_template",
    "llm.summary_model",
    "llm.pinned_provider",
    "llm.pinned_model",
    "llm.local_base_url",
    "llm.local_model",
    "llm.vision_model",
    "llm.local_vision_model",
    "llm.ask_context_tokens",
    "llm.presend",
    "embedder.mode",
    "embedder.model",
    "embedder.cloud_model",
    "docs.pinned_budget_tokens",
    "docs.warn_slow_mb",
    "docs.max_file_mb",
    "docs.ocr",
    "docs.retrieved_budget_tokens",
    "overlay.opacity",
    "overlay.font_px",
    "overlay.size.w",
    "overlay.size.h",
    "overlay.visibility",
    "overlay.pill_edge",
    "overlay.tone_mode",
    "overlay.accent",
    "overlay.adaptive_scrim",
    "capture.monitors",
    "capture.default_source",
    "binds.action",
    "binds.swallow",
    "binds.trigger.kind",
    "binds.trigger.key",
    "binds.trigger.button",
    "binds.trigger.mods.ctrl",
    "binds.trigger.mods.alt",
    "binds.trigger.mods.shift",
    "binds.trigger.mods.meta",
    "hold_delay_ms",
    "stealth.hide_main",
    "stealth.overlay_capture_visible",
    "stealth.verify_interval_ms",
    "updates.check_daily",
    "updates.last_checked",
    "updates.skipped_version",
    "updates.auto_install",
    "network.proxy",
];

fn local_origin(address: &str) -> String {
    url::Url::parse(address)
        .ok()
        .filter(|u| matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
        .map_or_else(|| "[custom url]".into(), |u| u.origin().ascii_serialization())
}

pub fn redact_settings(v: &Value, home: &str, secrets: &[String]) -> Value {
    fn walk(path: &str, v: &Value, home: &str, secrets: &[String]) -> Value {
        let shown = SHOWN.contains(&path);
        let holds_shown = path.is_empty()
            || SHOWN
                .iter()
                .any(|s| s.strip_prefix(path).is_some_and(|rest| rest.starts_with('.')));
        let collapsed = |n: usize| json!({ "count": n, "content": REDACTED });
        match v {
            Value::Null => Value::Null,
            Value::Object(m) if holds_shown => Value::Object(
                m.iter()
                    .map(|(k, v)| {
                        let below = if path.is_empty() {
                            k.clone()
                        } else {
                            format!("{path}.{k}")
                        };
                        (k.clone(), walk(&below, v, home, secrets))
                    })
                    .collect(),
            ),
            Value::Object(m) => collapsed(m.len()),
            Value::Array(a) if shown || holds_shown => {
                Value::Array(a.iter().map(|x| walk(path, x, home, secrets)).collect())
            }
            Value::Array(a) => collapsed(a.len()),
            Value::String(s) if s.is_empty() => v.clone(),
            _ if !shown => json!(REDACTED),
            Value::String(s) => {
                if path == "network.proxy" {
                    return json!("[proxy]");
                }
                if path.ends_with("model") && !known_model(s) {
                    return json!("[custom model]");
                }
                if path == "llm.default_template" && !known_template(s) {
                    return json!("[custom template]");
                }
                if path.ends_with("base_url") && s != DEFAULT_OPENROUTER_URL {
                    return json!(local_origin(s));
                }
                if s != DEFAULT_VAULT_PATH && (path == "vault.path" || looks_like_path(s)) {
                    return json!("[path]");
                }
                json!(redact_text(s, home, secrets))
            }
            _ => v.clone(),
        }
    }
    walk("", v, home, secrets)
}

pub fn write_zip(dest: &Path, r: &Report) -> Result<u64> {
    let tmp = dest.with_extension("zip.part");
    let res = write_zip_inner(&tmp, r);
    match res {
        Ok(()) => {
            std::fs::rename(&tmp, dest).map_err(io_err)?;
            Ok(std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0))
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn io_err(e: std::io::Error) -> AppError {
    AppError::new(ErrorCode::Io).with_detail(e.to_string())
}

fn zip_err(e: zip::result::ZipError) -> AppError {
    AppError::new(ErrorCode::Io).with_detail(e.to_string())
}

fn write_zip_inner(path: &Path, r: &Report) -> Result<()> {
    let clean = |s: &str| redact_text(s, &r.home, &r.secrets);
    let pretty = |v: &Value| clean(&serde_json::to_string_pretty(v).unwrap_or_default());
    let info = &r.hw.report.info;
    let mut manifest = json!({
        "app": "Lowk",
        "version": r.version,
        "commit": r.commit,
        "build_date": r.build_date,
        "os": format!("{:?}", info.os),
        "os_version": info.os_version,
        "arch": info.arch,
        "created_unix": r.created,
    });
    let logs: Vec<(&str, String)> = [("lowk.log", &r.log), ("lowk.prev.log", &r.prev_log)]
        .into_iter()
        .filter_map(|(name, read)| {
            let cleaned = match read.as_ref()? {
                Ok(bytes) => Ok(clean(&clean_log(&String::from_utf8_lossy(bytes)))),
                Err(e) => Err(format!("left out: {:?}", e.kind())),
            };
            match cleaned {
                Ok(text) => Some((name, text)),
                Err(why) => {
                    manifest[name] = json!(why);
                    None
                }
            }
        })
        .collect();
    let hardware = serde_json::to_value(&r.hw).unwrap_or(Value::Null);
    let settings = redact_settings(&r.settings, &r.home, &r.secrets);
    let mut engines = r.engines.clone();
    for engine in engines.as_array_mut().into_iter().flatten() {
        if let Some(message) = engine.pointer_mut("/installing/message").filter(|m| !m.is_null()) {
            *message = json!(HIDDEN);
        }
    }

    let mut z = zip::ZipWriter::new(std::fs::File::create(path).map_err(io_err)?);
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut put = |name: &str, body: &str| -> Result<()> {
        z.start_file(name, opts).map_err(zip_err)?;
        z.write_all(body.as_bytes()).map_err(io_err)
    };
    put("manifest.json", &pretty(&manifest))?;
    put("hardware.json", &pretty(&hardware))?;
    put("engines.json", &pretty(&engines))?;
    put("settings.json", &pretty(&settings))?;
    for (name, text) in &logs {
        put(name, text)?;
    }
    z.finish().map_err(zip_err)?;
    Ok(())
}

pub fn panic_report(thread: &str, message: &str, location: &str, backtrace: &str) -> String {
    let header = format!("PANIC in thread '{thread}' at {location}: {message}").replace('\n', "\\n");
    format!("{header}\nbacktrace:\n{backtrace}\n")
}

pub fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = match info.payload().downcast_ref::<&str>() {
            Some(s) => (*s).to_string(),
            None => info
                .payload()
                .downcast_ref::<String>()
                .cloned()
                .unwrap_or_else(|| "non-string panic payload".into()),
        };
        let location = info
            .location()
            .map_or_else(|| "unknown".into(), |l| l.to_string());
        let bt = std::backtrace::Backtrace::force_capture().to_string();
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        let text = panic_report(&thread, &message, &location, &bt);
        let _ = crate::log_raw(&text);
        default(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    const FAKE_OR_KEY: &str = "sk-or-v1-0123456789abcdefFAKEFAKE";
    const FAKE_STORE: &str = "zq9-store-value-NOT-A-KEY-SHAPE";

    fn hw() -> HwProbe {
        let report = HwReport {
            info: HwInfo {
                os: Os::Macos,
                os_version: "26.0".into(),
                arch: "aarch64".into(),
                chip: "Apple M4 Pro".into(),
                ram_gb: 24.0,
                gpus: vec![],
                cpu_features: vec![],
                free_disk_gb: 100.0,
                on_battery: false,
            },
            physical_cores: 10,
            logical_cores: 10,
            apple_silicon_gen: Some(4),
        };
        let recommendation = lowk_platform::hw::recommend(&report);
        HwProbe {
            report,
            recommendation,
        }
    }

    fn zip_text(path: &Path) -> Vec<(String, String)> {
        let mut z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
        (0..z.len())
            .map(|i| {
                let mut f = z.by_index(i).unwrap();
                let mut s = String::new();
                f.read_to_string(&mut s).unwrap();
                (f.name().unwrap().to_string(), s)
            })
            .collect()
    }

    #[test]
    fn export_has_no_keys_secrets_or_vault_content() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home").join("ivan");
        let vault = home.join("Documents").join("Lowk");
        std::fs::create_dir_all(&vault).unwrap();
        let note = "CONFIDENTIAL-NOTE: we will fire Petrov on Friday";
        std::fs::write(vault.join("call.md"), note).unwrap();

        let mut settings = serde_json::to_value(Settings::default()).unwrap();
        settings["vault"]["path"] = json!(vault.display().to_string());
        settings["llm"]["base_url"] = json!(format!("https://{FAKE_OR_KEY}@proxy.corp.example/v1"));
        settings["llm"]["model"] = json!("acme/some-model");
        settings["templates"][0]["body"] = json!("PRIVATE PROMPT about Petrov");
        settings["extra_api_key"] = json!(FAKE_OR_KEY);

        let log = format!(
            "INFO startup\nWARN request failed Authorization: Bearer {FAKE_OR_KEY}\n\
             ERROR url=https://x.example/?api_key={FAKE_STORE} home={} vault={}\n\
             INFO key sk-proj-ABCDEFGH12345678 and token: {FAKE_STORE}\n",
            home.display(),
            vault.display()
        );
        let r = Report {
            version: "0.0.1".into(),
            commit: "abc123".into(),
            build_date: "2026-10-25".into(),
            hw: hw(),
            engines: json!([{ "id": "nemotron-local", "installed": true }]),
            settings,
            log: Some(Ok(log.clone().into())),
            prev_log: Some(Ok(log.into())),
            home: home.display().to_string(),
            secrets: vec![FAKE_OR_KEY.into(), FAKE_STORE.into()],
            created: 1,
        };
        let dest = dir.path().join("out.zip");
        write_zip(&dest, &r).unwrap();
        let files = zip_text(&dest);
        let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        for want in [
            "manifest.json",
            "hardware.json",
            "engines.json",
            "settings.json",
            "lowk.log",
            "lowk.prev.log",
        ] {
            assert!(names.contains(&want), "{want} missing in {names:?}");
        }
        let all: String = files
            .iter()
            .map(|(_, t)| t.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        for bad in [
            FAKE_OR_KEY,
            FAKE_STORE,
            "sk-proj-ABCDEFGH",
            "sk-or-",
            "CONFIDENTIAL-NOTE",
            "Petrov",
            "PRIVATE PROMPT",
            "/ivan",
            "proxy.corp.example",
        ] {
            assert!(!all.contains(bad), "export leaks {bad:?}:\n{all}");
        }
        assert!(!all.contains("Bearer abc") && !all.contains(&format!("Bearer {FAKE_OR_KEY}")));
        let manifest = &files.iter().find(|(n, _)| n == "manifest.json").unwrap().1;
        assert!(manifest.contains("0.0.1") && manifest.contains("abc123") && manifest.contains("26.0"));
        assert!(all.contains(lowk_types::DEFAULT_VISION_MODEL));
        assert!(all.contains("Apple M4 Pro"));
    }

    #[test]
    fn export_has_no_dictionary_words_and_no_proxy_address() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = serde_json::to_value(Settings::default()).unwrap();
        settings["stt"]["vocab_hints"] = json!(["Zarubina", "Кислицын"]);
        settings["stt"]["hallucination_phrases"] = json!(["subscribe to Vasilek"]);
        settings["network"]["proxy"] = json!("http://bob:pw9@gate.corp.example:8080");
        let r = Report {
            version: "0.0.1".into(),
            commit: "abc123".into(),
            build_date: "2026-10-25".into(),
            hw: hw(),
            engines: json!([]),
            settings,
            log: Some(Ok("WARN keyterm=Zarubina keyterm=Кислицын rejected\n".into())),
            prev_log: Some(Ok("WARN dropped: subscribe to Vasilek\n".into())),
            home: String::new(),
            secrets: vec![],
            created: 1,
        };
        let dest = dir.path().join("out.zip");
        write_zip(&dest, &r).unwrap();
        for (name, text) in zip_text(&dest) {
            for bad in ["Zarubina", "Кислицын", "Vasilek", "gate.corp", "pw9"] {
                assert!(!text.contains(bad), "{name} leaks {bad:?}:\n{text}");
            }
        }
    }

    fn report(settings: Value, log: &str) -> Report {
        Report {
            version: "0.0.1".into(),
            commit: "abc123".into(),
            build_date: "2026-10-25".into(),
            hw: hw(),
            engines: json!([]),
            settings,
            log: Some(Ok(log.into())),
            prev_log: None,
            home: String::new(),
            secrets: vec![],
            created: 1,
        }
    }

    fn assert_absent(r: &Report, bad: &[&str]) {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("out.zip");
        write_zip(&dest, r).unwrap();
        for (name, text) in zip_text(&dest) {
            let low = text.to_lowercase();
            for bad in bad {
                assert!(
                    !low.contains(&bad.to_lowercase()),
                    "{name} leaks {bad:?}:\n{text}"
                );
            }
        }
    }

    #[test]
    fn the_logs_carry_no_part_of_the_proxy_in_any_form() {
        let mut settings = serde_json::to_value(Settings::default()).unwrap();
        settings["network"]["proxy"] = json!("http://ivanov:pw9secret@gate.corp.example:3128");
        let r = report(
            settings,
            "WARN cloud stt connect failed error=proxy http://gate.corp.example:3128: refused\n\
             WARN download interrupted why=GATE.corp.example:3128 reset\n\
             WARN model download failed detail=dns gate.corp.example login ivanov pw9secret\n\
             WARN other url=socks5://petrov:zz1@10.9.8.7:1080\n",
        );
        assert_absent(&r, &["gate.corp", "3128", "ivanov", "pw9secret", "petrov", "zz1"]);
    }

    #[test]
    fn a_setting_nobody_listed_is_hidden() {
        let mut s = serde_json::to_value(Settings::default()).unwrap();
        s["audio"]["mic_device"] = json!("Ivan's AirPods");
        s["audio"]["last_source"] = json!({ "kind": "app", "id": "com.acme.secretapp" });
        s["audio"]["brand_new_field"] = json!("Zarubina");
        s["brand_new_section"] = json!({ "who": "Vasilek", "n": 424242 });
        s["overlay"]["positions"] = json!({ "Ivan display": { "x": 1.0, "y": 2.0 } });
        s["vault"]["unsorted_dir"] = json!("Petrov inbox");
        s["llm"]["model"] = json!("acme/some-model");
        s["llm"]["local_model"] = json!("petrov-finetune");
        let out = redact_settings(&s, "", &[]).to_string();
        for bad in [
            "AirPods",
            "secretapp",
            "Zarubina",
            "Vasilek",
            "424242",
            "Ivan display",
            "Petrov",
        ] {
            assert!(!out.contains(bad), "{bad:?} in {out}");
        }
        for good in [
            "[custom model]",
            "\"kind\":\"app\"",
            "\"provider\":\"openrouter\"",
            "keep_audio",
        ] {
            assert!(out.contains(good), "{good:?} missing in {out}");
        }
    }

    #[test]
    fn one_bad_byte_keeps_the_log_and_an_unreadable_log_is_reported() {
        let mut r = report(serde_json::to_value(Settings::default()).unwrap(), "");
        r.log = Some(Ok(
            b"2026-12-25T10:00:00.000+03:00  INFO lowk_app_lib: bind event action=\xff\n\
              2026-12-25T10:00:01.000+03:00  INFO lowk_app_lib: update installed; relaunching\n"
                .to_vec(),
        ));
        r.prev_log = Some(Err(std::io::ErrorKind::PermissionDenied.into()));
        r.engines = json!([{ "installing": { "message": "cannot write /Volumes/Petrov/model" } }]);
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("out.zip");
        write_zip(&dest, &r).unwrap();
        let files = zip_text(&dest);
        let file = |n: &str| files.iter().find(|f| f.0 == n).map(|f| f.1.as_str());
        assert!(file("lowk.log")
            .unwrap()
            .contains("update installed; relaunching"));
        assert!(file("lowk.prev.log").is_none());
        assert!(file("manifest.json")
            .unwrap()
            .contains("left out: PermissionDenied"));
        assert!(!file("engines.json").unwrap().contains("Petrov"));
    }

    #[test]
    fn a_server_address_shows_only_when_its_host_is_this_computer() {
        for (address, shown) in [
            ("https://llm.petrov.internal/v1?via=127.0.0.1", "[custom url]"),
            ("http://localhost.petrov-corp.ru/v1", "[custom url]"),
            ("http://petrov@10.0.0.1/localhost", "[custom url]"),
            ("localhost:4000/teams/petrov", "[custom url]"),
            ("http://localhost:4000/teams/petrov/v1", "http://localhost:4000"),
            ("http://petrov:pw@127.0.0.1:11434/v1", "http://127.0.0.1:11434"),
            ("http://[::1]:8080/petrov", "http://[::1]:8080"),
        ] {
            let mut s = serde_json::to_value(Settings::default()).unwrap();
            s["llm"]["local_base_url"] = json!(address);
            s["llm"]["base_url"] = json!(address);
            let out = redact_settings(&s, "", &[]);
            assert_eq!(out["llm"]["local_base_url"], shown, "{address}");
            assert_eq!(out["llm"]["base_url"], shown, "{address}");
        }
    }

    #[test]
    fn redaction_catches_key_shapes_and_headers() {
        for s in [
            "sk-or-v1-abcdef123456",
            "Authorization: Bearer abc.def-123_456",
            "bearer ABCDEF123456",
            "AIzaSyA1234567890abcdefghijklmnop",
            "ghp_abcdefghijklmnopqrstuvwxyz0123",
            r#"{"api_key":"hunter2hunter2"}"#,
            "password=hunter2",
        ] {
            let out = redact_text(s, "", &[]);
            assert!(
                !out.contains("hunter2") && !out.contains("abcdef12") && !out.contains("A1234567890"),
                "{s} -> {out}"
            );
        }
        assert_eq!(
            redact_text("task-queue disk-usage", "", &[]),
            "task-queue disk-usage"
        );
        assert_eq!(redact_text("/Users/ivan/x", "/Users/ivan", &[]), "~/x");
    }

    #[test]
    fn settings_keep_structure_but_drop_paths_and_templates() {
        let s = serde_json::to_value(Settings::default()).unwrap();
        let r = redact_settings(&s, "/Users/ivan", &[]);
        assert_eq!(r["vault"]["path"], DEFAULT_VAULT_PATH);
        assert_eq!(r["schema_version"], s["schema_version"]);
        assert_eq!(r["templates"]["content"], REDACTED);
    }

    #[test]
    fn panic_report_has_message_location_and_backtrace() {
        let t = panic_report("main", "boom", "src/x.rs:1:2", "0: frame");
        assert!(
            t.contains("PANIC") && t.contains("boom") && t.contains("src/x.rs:1:2") && t.contains("0: frame")
        );
    }
}
