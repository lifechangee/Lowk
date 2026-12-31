use crate::{SttEngine, SttEngineFactory};
use lowk_platform::download::DownloadSpec;
use lowk_types::*;
use serde_json::Value;

#[path = "cloud_ws.rs"]
mod cloud_ws;
pub use cloud_ws::{CloudEngine, STOP_BUDGET};

pub const SONIOX_ID: &str = "soniox";
pub const DEEPGRAM_ID: &str = "deepgram";
pub(crate) const SONIOX_URL: &str = "wss://stt-rt.soniox.com/transcribe-websocket";
pub(crate) const DEEPGRAM_HOST: &str = "wss://api.deepgram.com/v1/listen";
pub(crate) const SONIOX_MODEL: &str = "stt-rt-v5";
const SAMPLE_NS: u64 = 62_500;
const CLOCK_SLACK_NS: u64 = 100_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vendor {
    Soniox,
    Deepgram,
}

impl Vendor {
    pub fn id(self) -> &'static str {
        match self {
            Vendor::Soniox => SONIOX_ID,
            Vendor::Deepgram => DEEPGRAM_ID,
        }
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Vendor::Soniox => "Soniox",
            Vendor::Deepgram => "Deepgram",
        }
    }
    fn env(self) -> &'static str {
        match self {
            Vendor::Soniox => "SONIOX_API_KEY",
            Vendor::Deepgram => "DEEPGRAM_API_KEY",
        }
    }
}

fn dev_keys_allowed() -> bool {
    cfg!(debug_assertions) || std::env::var_os("LOWK_DEV_KEYS").is_some()
}

pub fn resolve_key(v: Vendor) -> Result<String> {
    if dev_keys_allowed() {
        if let Ok(k) = std::env::var(v.env()) {
            if !k.is_empty() {
                return Ok(k);
            }
        }
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            if let Ok(s) = std::fs::read_to_string(std::path::Path::new(&home).join(".lowk-test-keys")) {
                for l in s.lines() {
                    let l = l.trim().trim_start_matches("export ").trim();
                    if let Some(val) = l.strip_prefix(&format!("{}=", v.env())) {
                        let val = val.trim().trim_matches(|c| c == '"' || c == '\'');
                        if !val.is_empty() {
                            return Ok(val.to_owned());
                        }
                    }
                }
            }
        }
    }
    lowk_platform::secrets::get("stt-cloud")
}

pub struct Parser {
    vendor: Vendor,
    stream: Stream,
    anchors: Vec<(u64, MonoNs)>,
    sent_ns: u64,
    heard_final: MonoNs,
    heard_interim: MonoNs,
    utt_base: u64,
    utt: u64,
    rev: u32,
    text: String,
    last_partial: String,
    t_start: Option<MonoNs>,
    t_end: MonoNs,
    covered: MonoNs,
    lang: Option<String>,
    pub finished: bool,
}

impl Parser {
    pub fn new(vendor: Vendor, stream: Stream, utt_base: u64) -> Self {
        Self {
            vendor,
            stream,
            anchors: Vec::new(),
            sent_ns: 0,
            heard_final: 0,
            heard_interim: 0,
            utt_base,
            utt: 1,
            rev: 0,
            text: String::new(),
            last_partial: String::new(),
            t_start: None,
            t_end: 0,
            covered: 0,
            lang: None,
            finished: false,
        }
    }

    pub fn sent(&mut self, captured: MonoNs, samples: usize) {
        let expected = self.anchors.last().map(|&(at, t)| t + (self.sent_ns - at));
        if expected.is_none_or(|e| e.abs_diff(captured) > CLOCK_SLACK_NS) {
            self.anchors.push((self.sent_ns, captured));
        }
        self.sent_ns += samples as u64 * SAMPLE_NS;
    }

    pub fn covered(&self) -> MonoNs {
        self.covered
    }

    pub fn heard(&self) -> MonoNs {
        self.heard_final.max(self.heard_interim)
    }

    fn hear(&mut self, end: MonoNs, is_final: bool) {
        let mark = if is_final {
            &mut self.heard_final
        } else {
            &mut self.heard_interim
        };
        *mark = end.max(*mark);
    }

    fn start_at(&self, ms: f64) -> MonoNs {
        self.captured_at(ms, |anchor, ns| anchor <= ns)
    }

    fn end_at(&self, ms: f64) -> MonoNs {
        self.captured_at(ms, |anchor, ns| anchor < ns)
    }

    fn captured_at(&self, ms: f64, covers: fn(u64, u64) -> bool) -> MonoNs {
        let ns = (ms.max(0.0) * 1_000_000.0) as u64;
        let anchor = self.anchors.iter().rev().find(|a| covers(a.0, ns));
        anchor
            .or(self.anchors.first())
            .map_or(ns, |&(at, t)| t + ns.saturating_sub(at))
    }

    fn mk(&self, kind: SttKind, text: String, now: MonoNs) -> SttEvent {
        SttEvent {
            stream: self.stream,
            utt: self.utt_base + self.utt,
            rev: self.rev,
            kind,
            text,
            lang: self.lang.clone(),
            lang_src: None,
            t_start_ns: self.t_start.unwrap_or(self.t_end),
            t_audio_end_ns: self.t_end.max(self.t_start.unwrap_or(0)),
            t_emit_ns: now,
        }
    }

    fn close_utt(&mut self, out: &mut Vec<SttEvent>, now: MonoNs) {
        let t = self.text.trim().to_owned();
        if !t.is_empty() || self.rev > 0 {
            out.push(self.mk(SttKind::Final, t, now));
            self.utt += 1;
        }
        self.rev = 0;
        self.text.clear();
        self.last_partial.clear();
        self.t_start = None;
    }

    fn partial(&mut self, interim: &str, out: &mut Vec<SttEvent>, now: MonoNs) {
        let full = format!("{}{}", self.text, interim);
        let full = full.trim().to_owned();
        if full.is_empty() {
            self.last_partial.clear();
            self.t_start = None;
        } else if full != self.last_partial {
            self.last_partial = full.clone();
            out.push(self.mk(SttKind::Partial, full, now));
            self.rev += 1;
        }
    }

    pub fn flush(&mut self, now: MonoNs) -> Vec<SttEvent> {
        let mut out = vec![];
        if !self.last_partial.is_empty() {
            self.text = std::mem::take(&mut self.last_partial);
        }
        self.close_utt(&mut out, now);
        out
    }

    pub fn on_message(&mut self, raw: &str, now: MonoNs) -> Vec<SttEvent> {
        let Ok(v) = serde_json::from_str::<Value>(raw) else {
            return vec![];
        };
        match self.vendor {
            Vendor::Soniox => self.soniox(&v, now),
            Vendor::Deepgram => self.deepgram(&v, now),
        }
    }

    fn soniox(&mut self, v: &Value, now: MonoNs) -> Vec<SttEvent> {
        let mut out = vec![];
        if v["finished"] == true {
            self.finished = true;
        }
        let processed = v["total_audio_proc_ms"]
            .as_f64()
            .filter(|ms| *ms >= 0.0 && *ms * 1_000_000.0 <= self.sent_ns as f64);
        if let Some(ms) = processed {
            self.covered = self.covered.max(self.end_at(ms));
        }
        let mut interim = String::new();
        self.heard_interim = 0;
        for t in v["tokens"].as_array().into_iter().flatten() {
            let text = t["text"].as_str().unwrap_or("");
            let fin = t["is_final"] == true;
            if let Some(e) = t["end_ms"].as_f64() {
                self.t_end = self.t_end.max(self.end_at(e));
            }
            if text == "<end>" || text == "<fin>" {
                if fin {
                    self.close_utt(&mut out, now);
                }
                continue;
            }
            if self.t_start.is_none() {
                if let Some(s) = t["start_ms"].as_f64() {
                    self.t_start = Some(self.start_at(s));
                }
            }
            if let Some(l) = t["language"].as_str() {
                self.lang = Some(l.to_owned());
            }
            if let Some(e) = t["end_ms"].as_f64().filter(|_| !text.is_empty()) {
                self.hear(self.end_at(e), fin);
            }
            if fin {
                self.text.push_str(text);
            } else {
                interim.push_str(text);
            }
        }
        self.partial(&interim, &mut out, now);
        out
    }

    fn deepgram(&mut self, v: &Value, now: MonoNs) -> Vec<SttEvent> {
        let mut out = vec![];
        match v["type"].as_str() {
            Some("Results") => {
                let alt = &v["channel"]["alternatives"][0];
                let tr = alt["transcript"].as_str().unwrap_or("").trim();
                let start = v["start"].as_f64().unwrap_or(0.0);
                let dur = v["duration"].as_f64().unwrap_or(0.0);
                self.covered = self.covered.max(self.end_at((start + dur) * 1000.0));
                let word = |w: Option<&Value>, key: &str| w.and_then(|w| w[key].as_f64());
                let words = alt["words"].as_array();
                let first = word(words.and_then(|w| w.first()), "start").unwrap_or(start);
                let spoken = word(words.and_then(|w| w.last()), "end").unwrap_or(start + dur);
                if !tr.is_empty() {
                    self.t_end = self.t_end.max(self.end_at(spoken * 1000.0));
                    if self.t_start.is_none() {
                        self.t_start = Some(self.start_at(first * 1000.0));
                    }
                }
                if let Some(l) = alt["languages"][0].as_str() {
                    self.lang = Some(l.to_owned());
                }
                self.heard_interim = 0;
                if !tr.is_empty() {
                    self.hear(self.end_at(spoken * 1000.0), v["is_final"] == true);
                }
                if v["is_final"] == true {
                    if !tr.is_empty() {
                        if !self.text.is_empty() {
                            self.text.push(' ');
                        }
                        self.text.push_str(tr);
                    }
                    self.partial("", &mut out, now);
                    if v["speech_final"] == true {
                        self.close_utt(&mut out, now);
                    }
                } else {
                    let sep = if self.text.is_empty() || tr.is_empty() {
                        ""
                    } else {
                        " "
                    };
                    self.partial(&format!("{sep}{tr}"), &mut out, now);
                }
            }
            Some("UtteranceEnd") => self.close_utt(&mut out, now),
            _ => {}
        }
        out
    }
}

pub(crate) fn deepgram_url(langs: &[LangTag]) -> String {
    let lang = match langs {
        [one] => one.as_str(),
        _ => "multi",
    };
    format!(
        "{DEEPGRAM_HOST}?model=nova-3&language={lang}&encoding=linear16&sample_rate=16000&channels=1\
         &interim_results=true&smart_format=true&punctuate=true&endpointing=400&utterance_end_ms=1000"
    )
}

pub fn descriptor(v: Vendor) -> EngineDescriptor {
    let (name, langs): (&str, &[&str]) = match v {
        Vendor::Soniox => (
            "Soniox (cloud)",
            &[
                "ru", "en", "de", "fr", "es", "it", "pt", "uk", "pl", "tr", "ja", "ko", "zh",
            ],
        ),
        Vendor::Deepgram => (
            "Deepgram Nova-3 (cloud)",
            &["ru", "en", "de", "fr", "es", "it", "pt", "nl", "ja", "hi"],
        ),
    };
    EngineDescriptor {
        id: v.id().into(),
        name: name.into(),
        kind: EngineKind::Cloud,
        languages: langs.iter().map(|s| s.to_string()).collect(),
        streaming: StreamingMode::Native,
        size_mb: 0,
        license: "Proprietary service".into(),
    }
}

pub struct CloudFactory(pub Vendor);

impl SttEngineFactory for CloudFactory {
    fn descriptor(&self) -> EngineDescriptor {
        descriptor(self.0)
    }
    fn fitness(&self, _hw: &HwInfo) -> Fitness {
        Fitness::Possible
    }
    fn create(&self, stream: Stream) -> Result<Box<dyn SttEngine>> {
        Ok(Box::new(CloudEngine::new(self.0, stream)))
    }
    fn assets(&self) -> Vec<DownloadSpec> {
        vec![]
    }
    fn needs_key(&self) -> bool {
        true
    }
    fn license_url(&self) -> String {
        match self.0 {
            Vendor::Soniox => "https://soniox.com/terms".into(),
            Vendor::Deepgram => "https://deepgram.com/terms".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: MonoNs = 10_000_000_000;

    fn texts(v: &[SttEvent]) -> Vec<(SttKind, u64, u32, &str)> {
        v.iter()
            .map(|e| (e.kind, e.utt, e.rev, e.text.as_str()))
            .collect()
    }

    #[test]
    fn soniox_partials_endpoint_and_next_utterance() {
        let mut p = Parser::new(Vendor::Soniox, Stream::System, 0);
        p.sent(T0, 0);
        let a = p.on_message(
            r#"{"tokens":[{"text":"Привет","start_ms":100,"end_ms":500,"is_final":true,"language":"ru"},{"text":" как","start_ms":600,"end_ms":800,"is_final":false}]}"#,
            1,
        );
        assert_eq!(texts(&a), vec![(SttKind::Partial, 1, 0, "Привет как")]);
        assert_eq!(a[0].t_start_ns, T0 + 100_000_000);
        assert_eq!(a[0].t_audio_end_ns, T0 + 800_000_000);
        assert_eq!(a[0].lang.as_deref(), Some("ru"));
        let b = p.on_message(
            r#"{"tokens":[{"text":" как дела","start_ms":600,"end_ms":1200,"is_final":true},{"text":"<end>","is_final":true},{"text":"Ок","start_ms":1500,"end_ms":1700,"is_final":false}]}"#,
            2,
        );
        assert_eq!(
            texts(&b),
            vec![
                (SttKind::Final, 1, 1, "Привет как дела"),
                (SttKind::Partial, 2, 0, "Ок")
            ]
        );
    }

    #[test]
    fn soniox_progress_that_makes_no_sense_is_ignored() {
        let mut p = Parser::new(Vendor::Soniox, Stream::System, 0);
        p.sent(T0, 16_000);
        for bad in [r#""soon""#, "-5", "1e18", "null"] {
            p.on_message(&format!(r#"{{"tokens":[],"total_audio_proc_ms":{bad}}}"#), 1);
            assert_eq!(p.covered(), 0, "{bad}");
        }
        p.on_message(r#"{"tokens":[],"total_audio_proc_ms":1000}"#, 1);
        assert_eq!(p.covered(), T0 + 1_000_000_000);
    }

    #[test]
    fn soniox_finished_flag_and_flush() {
        let mut p = Parser::new(Vendor::Soniox, Stream::Me, 7_000_000);
        p.sent(T0, 0);
        p.on_message(
            r#"{"tokens":[{"text":"hi","start_ms":0,"end_ms":200,"is_final":true}]}"#,
            1,
        );
        let f = p.flush(2);
        assert_eq!(texts(&f), vec![(SttKind::Final, 7_000_001, 1, "hi")]);
        p.on_message(r#"{"tokens":[],"finished":true}"#, 3);
        assert!(p.finished);
    }

    #[test]
    fn deepgram_interim_final_speech_final() {
        let mut p = Parser::new(Vendor::Deepgram, Stream::Me, 0);
        p.sent(T0, 0);
        let m = |fin: bool, sf: bool, t: &str, s: f64, d: f64| {
            format!(
                r#"{{"type":"Results","is_final":{fin},"speech_final":{sf},"start":{s},"duration":{d},"channel":{{"alternatives":[{{"transcript":"{t}"}}]}}}}"#
            )
        };
        let a = p.on_message(&m(false, false, "hello wor", 0.0, 0.8), 1);
        assert_eq!(texts(&a), vec![(SttKind::Partial, 1, 0, "hello wor")]);
        let b = p.on_message(&m(true, false, "Hello world.", 0.0, 1.2), 2);
        assert_eq!(texts(&b), vec![(SttKind::Partial, 1, 1, "Hello world.")]);
        let c = p.on_message(&m(false, false, "how are", 1.3, 0.5), 3);
        assert_eq!(texts(&c), vec![(SttKind::Partial, 1, 2, "Hello world. how are")]);
        let d = p.on_message(&m(true, true, "How are you?", 1.3, 1.0), 4);
        assert_eq!(
            texts(&d),
            vec![
                (SttKind::Partial, 1, 3, "Hello world. How are you?"),
                (SttKind::Final, 1, 4, "Hello world. How are you?")
            ]
        );
        assert_eq!(d[1].t_audio_end_ns, T0 + 2_300_000_000);
        let e = p.on_message(&m(false, false, "ok", 3.0, 0.2), 5);
        assert_eq!(texts(&e), vec![(SttKind::Partial, 2, 0, "ok")]);
    }

    #[test]
    fn a_retracted_interim_is_not_saved() {
        let mut p = Parser::new(Vendor::Soniox, Stream::Me, 0);
        p.on_message(r#"{"tokens":[{"text":"um","is_final":false}]}"#, 1);
        p.on_message(r#"{"tokens":[]}"#, 2);
        assert_eq!(texts(&p.flush(3)), vec![(SttKind::Final, 1, 1, "")]);

        let mut p = Parser::new(Vendor::Deepgram, Stream::Me, 0);
        let interim = |t: &str| {
            format!(
                r#"{{"type":"Results","is_final":false,"channel":{{"alternatives":[{{"transcript":"{t}"}}]}}}}"#
            )
        };
        p.on_message(&interim("um"), 1);
        p.on_message(&interim(""), 2);
        assert_eq!(texts(&p.flush(3)), vec![(SttKind::Final, 1, 1, "")]);
    }

    #[test]
    fn an_utterance_that_ends_empty_closes_its_shown_partial() {
        let mut p = Parser::new(Vendor::Soniox, Stream::Me, 0);
        p.on_message(r#"{"tokens":[{"text":"um","is_final":false}]}"#, 1);
        p.on_message(r#"{"tokens":[]}"#, 2);
        let end = p.on_message(r#"{"tokens":[{"text":"<end>","is_final":true}]}"#, 3);
        assert_eq!(texts(&end), vec![(SttKind::Final, 1, 1, "")]);
        assert_eq!(texts(&p.flush(4)), vec![]);

        let mut p = Parser::new(Vendor::Deepgram, Stream::Me, 0);
        let result = |fin: bool, t: &str| {
            format!(
                r#"{{"type":"Results","is_final":{fin},"speech_final":{fin},"channel":{{"alternatives":[{{"transcript":"{t}"}}]}}}}"#
            )
        };
        let gap = r#"{"type":"UtteranceEnd"}"#;
        assert_eq!(texts(&p.on_message(&result(true, ""), 1)), vec![]);
        assert_eq!(texts(&p.on_message(gap, 2)), vec![]);
        p.on_message(&result(false, "um"), 3);
        assert_eq!(
            texts(&p.on_message(&result(true, ""), 4)),
            vec![(SttKind::Final, 1, 1, "")]
        );
        assert_eq!(texts(&p.on_message(gap, 5)), vec![]);
        let next = p.on_message(&result(false, "ok"), 6);
        assert_eq!(texts(&next), vec![(SttKind::Partial, 2, 0, "ok")]);
    }

    #[test]
    fn a_noise_word_that_is_taken_back_does_not_stamp_the_next_speech() {
        let mut p = Parser::new(Vendor::Deepgram, Stream::Me, 0);
        p.sent(T0, 0);
        let result = |fin: bool, start: f64, t: &str| {
            format!(
                r#"{{"type":"Results","is_final":{fin},"speech_final":false,"start":{start},"duration":1.0,"channel":{{"alternatives":[{{"transcript":"{t}"}}]}}}}"#
            )
        };
        p.on_message(&result(false, 1.0, "um"), 1);
        p.on_message(&result(true, 1.0, ""), 2);
        let next = p.on_message(&result(false, 9.0, "ok"), 3);
        assert_eq!(next[0].t_start_ns, T0 + 9_000_000_000);
    }

    #[test]
    fn deepgram_times_are_those_of_the_words_not_of_the_result_window() {
        let mut p = Parser::new(Vendor::Deepgram, Stream::Me, 0);
        p.sent(T0, 0);
        let a = p.on_message(
            r#"{"type":"Results","is_final":true,"speech_final":true,"start":1.0,"duration":4.0,"channel":{"alternatives":[{"transcript":"why now","words":[{"start":3.1,"end":3.4},{"start":3.5,"end":3.9}]}]}}"#,
            1,
        );
        let last = a.last().unwrap();
        assert_eq!(last.t_start_ns, T0 + 3_100_000_000);
        assert_eq!(last.t_audio_end_ns, T0 + 3_900_000_000);
        assert_eq!(p.covered(), T0 + 5_000_000_000);
    }

    #[test]
    fn keys_never_appear_in_urls_or_descriptors() {
        assert!(!deepgram_url(&["ru".into(), "en".into()]).contains("key"));
        assert!(deepgram_url(&["ru".into(), "en".into()]).contains("language=multi"));
        assert!(deepgram_url(&["ru".into()]).contains("language=ru"));
    }
}
