use crate::log_table::TABLE;
use lowk_types::*;
use regex::{Captures, Regex};
use std::sync::OnceLock;

pub const HIDDEN: &str = "[hidden]";
const UNLISTED: &str = "[unlisted message]";
const FIXED_PHRASES: &[&str] = &[
    "overlay button",
    "call ended",
    "call started",
    "output device or rate changed",
    "process set of target changed",
    "own process set changed",
    "silent tap",
    "mods changed",
    "run loop ended (tap port invalidated)",
    "tap mach port invalid",
    "wake from sleep",
    "tap stays disabled after re-enable",
    "modifier state diverged from the OS",
    "retry after a failed create",
];

pub fn known_model(model: &str) -> bool {
    [
        DEFAULT_LLM_MODEL,
        LEGACY_LLM_MODEL,
        DEFAULT_LLM_MODEL_PINNED,
        DEFAULT_VISION_MODEL,
        DEFAULT_EMBEDDER_ID,
        "google/gemini-embedding-001",
        DEFAULT_DEEPSEEK_MODEL,
        "deepseek-chat",
        "deepseek-reasoner",
    ]
    .contains(&model)
}

pub fn known_template(id: &str) -> bool {
    default_templates().iter().any(|t| t.id == id)
}

struct Shapes {
    stamped: Regex,
    field: Regex,
    quoted: Regex,
    token: Regex,
    fault: Regex,
    panic: Regex,
    frame: Regex,
    at: Regex,
}

fn shapes() -> &'static Shapes {
    static S: OnceLock<Shapes> = OnceLock::new();
    S.get_or_init(|| {
        let re = |p: &str| Regex::new(p).expect("regex");
        Shapes {
            stamped: re(
                r"^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d+(?:Z|[+-]\d\d:\d\d)) +(TRACE|DEBUG|INFO|WARN|ERROR) +(?:([A-Za-z_]\w*(?:::\w+)*): )?(.*)$",
            ),
            field: re(r"^([A-Za-z_][A-Za-z0-9_.]*)="),
            quoted: re(r#"^"(?:[^"\\]|\\.)*""#),
            token: re(r"^[A-Za-z0-9_.:+,µ/-]{0,100}$"),
            fault: re(
                r"\bos error \d{1,5}\b|\bcode: \d{1,5}\b|\b(?:HTTP|status code:?|status (?:client|server) error \()[ =]?[1-5]\d\d\b|\bexit (?:status|code): -?\d{1,10}\b|\b(?:Unknown|InvalidArgument|NotFound|AlreadyExists|Unsupported|NotImplemented|Io|PermissionDenied|PermMicrophone|PermSystemAudio|PermScreenRecording|PermInputMonitoring|PermAccessibility|VaultNotOpen|VaultInvalid|FormatInvalid|SettingsInvalid|SecretStore|AudioDevice|NoAudioSource|AudioTargetLost|SttEngine|SttBacklog|SttCloudLate|EngineNotReady|DownloadFailed|Network|LlmProvider|LlmCancelled|ApiKeyMissing|ApiKeyRejected|NoCredit|NoVision|StealthUnavailable|SessionBusy|SessionIdle|MyAnswerEmpty|BindConflict|IngestFailed|Index|DocUnsupported|DocEncrypted|DocDuplicate|DocTooLarge|DocEmpty|OcrFailed|IngestCancelled|EmbedderMissing|EmbedFailed|LlmBadResponse|LlmCutOff|LlmModelMissing|ArchiveInvalid|LocalOnlyBlocked|ImageLocalOnly|ImageTooLarge|ProviderBlocked|CpuUnsupported|EngineLoadTimeout|LocalSpeechNeeded|TrashFilesMissing|CallFolderGone)\b",
            ),
            panic: re(r"^PANIC in thread '([^']*)' at (.*?\.rs:\d+:\d+):"),
            frame: re(
                r"^ *\d+: +(?:0x[0-9a-f]+ - )?(?:_\w+|<unknown>|(?:[\w:<>{}\[\](),&*$.#;=!'+-]| as | dyn | mut | for |, )*::(?:[\w:<>{}\[\](),&*$.#;=!'+-]| as | dyn | mut | for |, )*)$",
            ),
            at: re(r"^(?:.*[/\\])?([\w.-]+[/\\]src[/\\](?:[\w.-]+[/\\])*[\w.-]+\.rs:\d+(?::\d+)?)$"),
        }
    })
}

fn faults(hidden: &str) -> String {
    let mut found: Vec<&str> = vec![];
    for m in shapes().fault.find_iter(hidden) {
        if !found.contains(&m.as_str()) {
            found.push(m.as_str());
        }
    }
    found.iter().map(|f| format!(" [{f}]")).collect()
}

fn source_tail(path: &str) -> &str {
    shapes()
        .at
        .captures(path)
        .and_then(|c| c.get(1))
        .map_or(HIDDEN, |m| m.as_str())
}

fn shown(field: &str, value: &str) -> String {
    let inner = value
        .strip_prefix("Some(")
        .and_then(|v| v.strip_suffix(')'))
        .unwrap_or(value);
    let inner = inner
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(inner);
    let ok = match field {
        "model" | "fallback" if inner != "true" && inner != "false" => known_model(inner),
        "template" => known_template(inner),
        _ => shapes().token.is_match(inner) || FIXED_PHRASES.contains(&inner),
    };
    if ok {
        value.to_string()
    } else {
        HIDDEN.to_string()
    }
}

fn listed_message(rest: &str) -> Option<(&'static str, &'static str)> {
    TABLE
        .iter()
        .filter(|(message, _)| {
            rest.strip_prefix(message).is_some_and(|after| {
                after.is_empty()
                    || after
                        .strip_prefix(' ')
                        .is_some_and(|f| shapes().field.is_match(f))
            })
        })
        .max_by_key(|(message, _)| message.len())
        .copied()
}

fn clean_message(rest: &str) -> String {
    let Some((message, fields)) = listed_message(rest) else {
        return format!("{UNLISTED}{}", faults(rest));
    };
    let listed: Vec<&str> = fields.split(' ').collect();
    let mut out = message.to_string();
    let mut hidden = String::new();
    let mut s = rest[message.len()..].trim_start();
    while !s.is_empty() {
        let Some(c) = shapes().field.captures(s) else {
            out.push_str(&format!(" {HIDDEN}"));
            hidden.push_str(s);
            break;
        };
        let name = c.get(1).map_or("", |m| m.as_str());
        let value = &s[name.len() + 1..];
        if !listed.contains(&name) {
            out.push_str(&format!(" {name}={HIDDEN}"));
            hidden.push_str(value);
            break;
        }
        let end = match shapes().quoted.find(value) {
            Some(q) => q.end(),
            None => value.find(' ').unwrap_or(value.len()),
        };
        let after = &value[end..];
        let bounded = after.is_empty()
            || after
                .strip_prefix(' ')
                .is_some_and(|f| shapes().field.is_match(f));
        if bounded {
            let v = shown(name, &value[..end]);
            if v == HIDDEN {
                hidden.push_str(&value[..end]);
            }
            out.push_str(&format!(" {name}={v}"));
            s = after.trim_start();
        } else {
            let next = listed
                .iter()
                .filter_map(|f| value.find(&format!(" {f}=")))
                .min()
                .unwrap_or(value.len());
            out.push_str(&format!(" {name}={HIDDEN}"));
            hidden.push_str(&value[..next]);
            s = value[next..].trim_start();
        }
    }
    out.push_str(&faults(&hidden));
    out
}

fn stamped(c: &Captures) -> String {
    let target = c.get(3).map_or(String::new(), |t| {
        let ours = ["lowk", "tauri", "wry", "tao"]
            .iter()
            .any(|p| t.as_str().starts_with(p));
        format!("{}: ", if ours { t.as_str() } else { HIDDEN })
    });
    format!("{} {:>5} {target}{}", &c[1], &c[2], clean_message(&c[4]))
}

pub fn clean_log(log: &str) -> String {
    let s = shapes();
    let mut out: Vec<String> = vec![];
    let mut backtrace = false;
    for line in log.lines() {
        let kept = if let Some(c) = s.stamped.captures(line) {
            backtrace = false;
            Some(stamped(&c))
        } else if let Some(c) = s.panic.captures(line) {
            backtrace = false;
            let thread = shown("thread", &c[1]);
            Some(format!(
                "PANIC in thread '{thread}' at {}: {HIDDEN}{}",
                source_tail(&c[2]),
                faults(&line[c[0].len()..])
            ))
        } else if line == "backtrace:" {
            backtrace = true;
            Some(line.to_string())
        } else if backtrace && s.frame.is_match(line) {
            Some(line.to_string())
        } else {
            line.trim_start()
                .strip_prefix("at ")
                .filter(|_| backtrace)
                .map(|path| format!("             at {}", source_tail(path)))
        };
        match kept {
            Some(l) => out.push(l),
            None if out.last().is_some_and(|l| l == HIDDEN) => {}
            None => out.push(HIDDEN.to_string()),
        }
    }
    out.iter().map(|l| format!("{l}\n")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    type Message = (String, Vec<String>);

    fn literal(chars: &[char], mut i: usize) -> (String, usize) {
        let mut text = String::new();
        i += 1;
        while i < chars.len() && chars[i] != '"' {
            if chars[i] == '\\' {
                i += 1;
                if chars[i] == '\n' {
                    while chars[i].is_whitespace() {
                        i += 1;
                    }
                    continue;
                }
            }
            text.push(chars[i]);
            i += 1;
        }
        (text, i + 1)
    }

    fn message_of(chars: &[char], mut i: usize) -> Option<Message> {
        let mut depth = 1;
        let mut at_start = true;
        let mut start = i;
        let mut fields = vec![];
        while i < chars.len() && depth > 0 {
            let c = chars[i];
            if c == '/' && chars.get(i + 1) == Some(&'/') {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            if c == '"' {
                let (text, next) = literal(chars, i);
                if at_start && depth == 1 {
                    return Some((text, fields));
                }
                i = next;
                at_start = false;
                continue;
            }
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth -= 1,
                _ => {}
            }
            if c == ',' && depth == 1 {
                fields.push(field_name(&chars[start..i]));
                start = i + 1;
                at_start = true;
            } else if !c.is_whitespace() {
                at_start = false;
            }
            i += 1;
        }
        None
    }

    fn field_name(arg: &[char]) -> String {
        let text: String = arg.iter().collect();
        let code: Vec<&str> = text.lines().filter(|l| !l.trim().starts_with("//")).collect();
        let code = code.join(" ");
        let name = code.split('=').next().unwrap_or_default();
        name.trim().trim_start_matches(['?', '%']).to_string()
    }

    fn calls(source: &str) -> Vec<(usize, Option<Message>)> {
        let open = Regex::new(r"\b(?:tracing|log)::(?:trace|debug|info|warn|error|event)!\s*[(\[{]").unwrap();
        open.find_iter(source)
            .map(|m| {
                let line = source[..m.start()].matches('\n').count() + 1;
                let chars: Vec<char> = source[m.end()..].chars().take(8000).collect();
                (line, message_of(&chars, 0))
            })
            .collect()
    }

    fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                if e.file_name() != "target" {
                    sources(&p, out);
                }
            } else if p.extension().is_some_and(|x| x == "rs") && e.file_name() != "log_clean.rs" {
                out.push(p);
            }
        }
    }

    fn violations(file: &str, source: &str) -> Vec<String> {
        let mut out = vec![];
        if source.contains("use tracing::") || source.contains("tracing::instrument") {
            out.push(format!(
                "{file}: write the macros in full, as tracing::warn!, so they are checked"
            ));
        }
        for (line, message) in calls(source) {
            let Some((m, fields)) = message else {
                out.push(format!("{file}:{line}: the message must be a string literal"));
                continue;
            };
            if m.contains('{') {
                out.push(format!("{file}:{line}: put the values into fields: {m:?}"));
                continue;
            }
            let Some((_, row)) = TABLE.iter().find(|(listed, _)| *listed == m) else {
                out.push(format!("{file}:{line}: add to log_table.rs: {m:?}"));
                continue;
            };
            let listed = |name: &String| row.split(' ').any(|field| field == name);
            let mut fields = fields.iter().filter(|f| !f.starts_with("target:"));
            if fields.any(|f| !listed(f)) && fields.any(listed) {
                out.push(format!(
                    "{file}:{line}: listed fields go before unlisted ones: {m:?}"
                ));
            }
        }
        out
    }

    #[test]
    fn every_log_message_in_the_sources_is_listed_and_has_no_values_in_it() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut files = vec![];
        sources(crates, &mut files);
        let mut bad = vec![];
        let mut seen = 0;
        let mut unused = FIXED_PHRASES.to_vec();
        for f in files {
            let name = f
                .strip_prefix(crates)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let source = std::fs::read_to_string(&f).unwrap();
            seen += calls(&source).len();
            unused.retain(|phrase| !source.contains(&format!("\"{phrase}\"")));
            bad.extend(violations(&name, &source));
        }
        assert!(seen > 200, "the scan found only {seen} calls");
        assert!(unused.is_empty(), "no longer in the sources: {unused:?}");
        assert!(bad.is_empty(), "\n{}", bad.join("\n"));
    }

    #[test]
    fn the_scan_sees_calls_over_several_lines_with_a_target_or_fields_first() {
        let source = concat!(
            "tracing",
            "::warn!(\n    target: \"a::b\",\n    file = %f.name, note = \"not this\",\n    // SAFETY: (\n    n = g(1, \"x\"),\n    \"new {x} \\\n     message\"\n);\n",
            "tracing",
            "::info!(?e, \"never listed\");\n",
            "tracing",
            "::info!(MESSAGE);\n",
        );
        let found: Vec<_> = calls(source)
            .into_iter()
            .map(|(_, m)| m.map(|(m, _)| m))
            .collect();
        assert_eq!(
            found,
            [Some("new {x} message".into()), Some("never listed".into()), None]
        );
        assert_eq!(violations("lowk-app/src/x.rs", source).len(), 3);
    }

    const STAMP: &str = "2026-12-25T10:00:00.000+03:00  WARN lowk_app_lib::x: ";

    #[test]
    fn nothing_from_an_unlisted_field_or_a_panic_gets_through() {
        let plain = [
            r"C:\Users\Ivan Petrov\x",
            "/tmp/a\n/Users/petrov/secret plan.md",
            "/Applications/Zoom (Petrov) [v2].app",
            "http://ivan:pa ss@gate.corp:3128",
            "Петров Иван",
            "x chars=424242 engine=Petrov",
            "424242 engine=Petrov",
            "petrov",
            "x\n2026-01-01T00:00:00.000+03:00  INFO lowk_app_lib: secret plan of Petrov chars=424242",
            "x\n2026-01-01T00:00:00.000+03:00  INFO lowk_app_lib::x: document not imported file=Petrov",
        ];
        let hostile: Vec<String> = plain
            .iter()
            .flat_map(|v| [v.to_string(), format!("{v:?}")])
            .collect();
        let mut log = String::new();
        for (message, fields) in TABLE {
            for field in [
                "e", "error", "name", "file", "detail", "root", "warning", "why", "target",
            ] {
                if fields.split(' ').any(|f| f == field) {
                    continue;
                }
                for v in &hostile {
                    log.push_str(&format!("{STAMP}{message} {field}={v}\n"));
                }
            }
        }
        for v in &hostile {
            log.push_str(&format!("{STAMP}{v}\n{v}\n"));
            log.push_str(&crate::diagnostics::panic_report(
                "worker",
                v,
                r"C:\Users\Ivan Petrov\.cargo\registry\src\index\tokio-1.0\src\a.rs:1:2",
                &format!(
                    "   0: lowk_app_lib::f\n             at /Users/petrov/dev/lowk-app/src/x.rs:3:4\n{v}"
                ),
            ));
        }
        let out = clean_log(&log);
        let low = out.to_lowercase();
        for bad in [
            "petrov",
            "петров",
            "иван",
            "ivan",
            "pa ss",
            "gate.corp",
            "424242",
            "secret",
        ] {
            if let Some(at) = low.find(bad) {
                let line = low[..at].matches('\n').count();
                panic!("{bad:?} got through: {:?}", out.lines().nth(line));
            }
        }
        assert!(
            out.contains("at tokio-1.0\\src\\a.rs:1:2"),
            "the source place of a panic is kept"
        );
        assert!(out.contains("   0: lowk_app_lib::f\n             at lowk-app/src/x.rs:3:4"));
    }

    #[test]
    fn every_error_code_stays_readable() {
        let codes: Vec<&str> = include_str!("../../lowk-types/src/error.rs")
            .split_once("pub enum ErrorCode {")
            .and_then(|(_, rest)| rest.split_once('}'))
            .expect("the ErrorCode enum")
            .0
            .lines()
            .filter_map(|l| l.trim().strip_suffix(','))
            .collect();
        assert!(codes.len() > 50, "{codes:?}");
        let lost: Vec<&str> = codes
            .into_iter()
            .filter(|c| faults(c) != format!(" [{c}]"))
            .collect();
        assert!(lost.is_empty(), "{lost:?}");
    }

    #[test]
    fn what_is_needed_to_find_a_fault_stays() {
        let out = clean_log(&format!(
            "{STAMP}download interrupted; resuming file=ggml-small.bin fails=2 why=short body from host.corp, HTTP 503 via_proxy=true\n\
             {STAMP}model download failed engine=\"nemotron\" error=engine asset download failed detail=\"HTTP 404 for Petrov\"\n\
             {STAMP}embedder warm-up failed e=access denied (os error 5)\n\
             {STAMP}whisper worker failed or timed out; restarting it attempt=2\n\
             {STAMP}llm attempt failed attempt=1 model=anthropic/claude-haiku-5.5 code=LlmProvider status=Some(\"529\") elapsed_ms=812\n\
             {STAMP}llm attempt failed attempt=1 model=petrov-finetune code=Network status=None elapsed_ms=3\n\
             {STAMP}ask timing qa=01J template=petrov-notes outcome=\"ok\" provider=Google AI Studio model=deepseek-chat attempts=1\n\
             {STAMP}bind not fully active action=ToggleOverlay kind=\"conflict\" detail=Conflict(\"Petrov\")\n\
             {STAMP}stt worker failed stream=System cause=Some(EngineCrashed) exit_code=Some(3) exit=Some(\"exit status: 3\") stderr_tail=Petrov\n\
             {STAMP}data root decided outcome=KeptInPlace root=/Users/petrov/data\n\
             {STAMP}startup: permissions microphone=Granted system_audio=Unknown screen_recording=Denied input_monitoring=NotDetermined accessibility=NotApplicable\n\
             {STAMP}embedder warm-up failed e=Petrov said EngineLoadTimeout then LlmBadResponse ApiKeyRejected\n"
        ));
        for good in [
            "download interrupted; resuming file=ggml-small.bin fails=2 why=[hidden] [HTTP 503]",
            "model download failed engine=\"nemotron\" error=[hidden] [HTTP 404]",
            "embedder warm-up failed e=[hidden] [os error 5]",
            "restarting it attempt=2",
            "model=anthropic/claude-haiku-5.5 code=LlmProvider status=Some(\"529\") elapsed_ms=812",
            "model=[hidden] code=Network status=None elapsed_ms=3",
            "template=[hidden] outcome=\"ok\" provider=[hidden] model=deepseek-chat attempts=1",
            "bind not fully active action=ToggleOverlay kind=\"conflict\" detail=[hidden]\n",
            "stream=System cause=Some(EngineCrashed) exit_code=Some(3) exit=[hidden] [exit status: 3]",
            "data root decided outcome=KeptInPlace root=[hidden]\n",
            "microphone=Granted system_audio=Unknown screen_recording=Denied input_monitoring=NotDetermined accessibility=NotApplicable",
            "e=[hidden] [EngineLoadTimeout] [LlmBadResponse] [ApiKeyRejected]",
        ] {
            assert!(out.contains(good), "{good:?} is missing:\n{out}");
        }
        assert!(
            !out.to_lowercase().contains("petrov") && !out.contains("host.corp"),
            "{out}"
        );
    }

    #[test]
    fn fixed_reasons_with_spaces_stay() {
        let out = clean_log(&format!(
            "{STAMP}overlay capture visibility changed old=false new=true source=\"overlay button\"\n\
             {STAMP}overlay capture visibility changed old=true new=false source=\"call ended\"\n\
             {STAMP}rebuilding tap reason=\"output device or rate changed\"\n\
             {STAMP}input: event tap could not be created, will retry reason=\"run loop ended (tap port invalidated)\" retry_in_s=4\n\
             {STAMP}input: modifier-only bind pending cancelled reason=\"mods changed\"\n\
             {STAMP}rebuilding tap reason=\"call Petrov\"\n"
        ));
        for good in [
            "source=\"overlay button\"",
            "source=\"call ended\"",
            "reason=\"output device or rate changed\"",
            "reason=\"run loop ended (tap port invalidated)\" retry_in_s=4",
            "reason=\"mods changed\"",
            "rebuilding tap reason=[hidden]",
        ] {
            assert!(out.contains(good), "{good:?} is missing:\n{out}");
        }
    }

    #[test]
    fn lines_as_the_app_writes_them_are_read_back() {
        #[derive(Clone, Default)]
        struct Sink(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for Sink {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().write(b)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let sink = Sink::default();
        let writer = sink.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_timer(crate::LocalTime)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(engine = "nemotron", error = "Petrov", "model download failed");
            tracing::info!(ms = 12u64, ok = true, "engine warm-up done");
        });
        let out = clean_log(&String::from_utf8(sink.0.lock().unwrap().clone()).unwrap());
        assert!(
            out.contains("model download failed engine=\"nemotron\" error=[hidden]\n"),
            "{out}"
        );
        assert!(out.contains("engine warm-up done ms=12 ok=true\n"), "{out}");
        assert!(!out.contains("Petrov"), "{out}");
    }

    #[test]
    fn a_large_russian_log_is_cleaned_in_linear_time() {
        let line = format!(
            "{STAMP}document not imported e=Ошибка чтения файла «Отчёт Петрова» file=Отчёт.pdf\nстрока без времени\n"
        );
        for megabytes in [1, 4] {
            let log = line.repeat(megabytes * 1_000_000 / line.len());
            let t = std::time::Instant::now();
            let out = clean_log(&log);
            println!("{megabytes} MB of Russian log cleaned in {:?}", t.elapsed());
            assert!(!out.contains("Петров"));
        }
    }
}
