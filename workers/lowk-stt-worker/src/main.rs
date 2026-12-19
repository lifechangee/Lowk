//! Lowk STT worker: local Nemotron streaming (with Silero VAD segmentation) and Whisper
//! utterance correction on the ggml runtime (transcribe.cpp). Speaks the sidecar protocol
//! of `lowk-stt::sidecar` over stdio.
//!
//! stdin frames : `[kind: u8][len: u32 LE][payload]`
//!   kind 1 audio     : `t_mono_ns: u64 LE` + i16 LE mono 16 kHz samples
//!   kind 2 control   : JSON `{"op":"flush"}` | `{"op":"stop"}`
//!   kind 3 utterance : `id: u64 LE`, `lang_len: u8`, lang bytes, i16 LE samples (correct mode)
//! stdout lines : JSON objects with an `ev` field (`ready`, `stt`, `ack`, `corr`, `error`).
//!
//! usage: lowk-stt-worker stream  --model X.gguf --vad V.gguf [--lang auto|ru-RU] [--right 6]
//!                                [--chunk-ms 160] [--hang-ms 480] [--max-utt-s 25]
//!        lowk-stt-worker correct --model W.gguf [--threads N]
//!        lowk-stt-worker warm    --model X.gguf [--vad V.gguf]   (load, warm up, exit: fills the OS
//!                                file cache and the GPU pipeline cache before the first call)
//!        lowk-stt-worker --version
//! QA only: `LOWK_QA_LOAD_DELAY_MS` delays the `ready` event of `stream` (simulates a cold load).
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufReader, Read, Write};
use std::sync::mpsc::{sync_channel, Receiver};
use transcribe_cpp::{
    Backend, Model, ModelOptions, ParakeetStreamOptions, RunOptions, SessionOptions, StreamExtension,
    StreamOptions, WhisperRunOptions,
};

type BoxErr = Box<dyn std::error::Error>;

enum Msg {
    Audio { t_ns: u64, pcm: Vec<f32> },
    Flush,
    Stop,
    Utt { id: u64, lang: String, pcm: Vec<f32> },
}

/// S1: drops U+FFFD (a token boundary inside a multi-byte letter) and control characters.
fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| *c != '\u{FFFD}' && (!c.is_control() || c.is_whitespace()))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// Match the locale pieces recognized by the pinned decoder; retain the last tag.
fn parse_locale_tags(raw: &str) -> (String, Option<String>) {
    let mut output = String::new();
    let mut lang = None;
    let mut rest = raw;
    while let Some(start) = rest.find('<') {
        output.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(end) = rest.find('>') else { break };
        let tag = &rest[1..end];
        let valid = tag.split_once('-').filter(|(l, r)| {
            (2..=3).contains(&l.len())
                && l.bytes().all(|b| b.is_ascii_lowercase())
                && (2..=4).contains(&r.len())
                && r.bytes().all(|b| b.is_ascii_alphabetic())
        });
        if let Some((l, _)) = valid {
            lang = Some(l.to_owned());
        } else {
            output.push_str(&rest[..=end]);
        }
        rest = &rest[end + 1..];
    }
    output.push_str(rest);
    (output, lang)
}

// The language/script policy is the very file the app uses (std only), so the two cannot drift.
#[path = "../../../crates/lowk-types/src/langpolicy.rs"]
#[allow(dead_code)]
mod langpolicy;
use langpolicy::strip_foreign;

fn needs_language_rescue(tag: Option<&str>, allowed: &[String], forced: bool) -> bool {
    !forced
        && !allowed.is_empty()
        && tag.is_some_and(|tag| !allowed.iter().any(|a| a == &langpolicy::primary(tag)))
}

const RESCUE_MAX_DIST: f64 = 0.30;

// Compare lowercase characters after removing punctuation and collapsing whitespace.
fn normalized_distance(original: &str, candidate: &str) -> f64 {
    fn normalize(s: &str) -> Vec<char> {
        let mut result = Vec::new();
        let mut space = false;
        for c in s.chars().flat_map(char::to_lowercase) {
            if c.is_whitespace() {
                space = !result.is_empty();
            } else if !(c.is_ascii_punctuation()
                || matches!(c, '\u{2000}'..='\u{206f}' | '\u{2e00}'..='\u{2e7f}' | '\u{3001}'..='\u{303f}' | '\u{fe10}'..='\u{fe1f}' | '\u{fe30}'..='\u{fe4f}' | '\u{ff01}'..='\u{ff0f}' | '\u{ff1a}'..='\u{ff20}' | '\u{ff3b}'..='\u{ff40}' | '\u{ff5b}'..='\u{ff65}'))
            {
                if space {
                    result.push(' ');
                    space = false;
                }
                result.push(c);
            }
        }
        result
    }
    let a = normalize(original);
    let b = normalize(candidate);
    let max_len = a.len().max(b.len());
    if max_len == 0 {
        return 0.0;
    }
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut current = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            current[j + 1] = (previous[j + 1] + 1)
                .min(current[j] + 1)
                .min(previous[j] + usize::from(ca != cb));
        }
        previous = current;
    }
    previous[b.len()] as f64 / max_len as f64
}

fn use_rescue_candidate(original: &str, candidate: &str, allowed: &[String]) -> bool {
    foreign_count(original, allowed) > 0 || normalized_distance(original, candidate) <= RESCUE_MAX_DIST
}

// Only Latin and Cyrillic have a script preference; ties and other scripts use selection order.
fn pick_rescue(original: &str, candidates: &[(String, String)], allowed: &[String]) -> Option<usize> {
    let (mut latin, mut cyrillic, mut other) = (0, 0, 0);
    for c in original.chars().filter(|c| c.is_alphabetic()) {
        match c {
            '\u{0041}'..='\u{005A}'
            | '\u{0061}'..='\u{007A}'
            | '\u{00C0}'..='\u{024F}'
            | '\u{1E00}'..='\u{1EFF}' => latin += 1,
            '\u{0400}'..='\u{052F}' | '\u{2DE0}'..='\u{2DFF}' | '\u{A640}'..='\u{A69F}' => cyrillic += 1,
            _ => other += 1,
        }
    }
    let script = if latin > cyrillic && latin > other {
        Some(langpolicy::Script::Latin)
    } else if cyrillic > latin && cyrillic > other {
        Some(langpolicy::Script::Cyrillic)
    } else {
        None
    };
    let find = |matching_script: bool| {
        allowed.iter().find_map(|language| {
            if matching_script && !langpolicy::lang(language).is_some_and(|l| Some(l.script) == script) {
                return None;
            }
            candidates
                .iter()
                .position(|(candidate, text)| candidate == language && !text.is_empty())
        })
    };
    script.and_then(|_| find(true)).or_else(|| find(false))
}

fn foreign_count(s: &str, allowed: &[String]) -> usize {
    langpolicy::foreign_letter_count(s, allowed)
}

/// Ukrainian letters are looked up as Russian ones only when Russian is allowed and Ukrainian is not.
fn map_to_russian(allowed: &[String]) -> bool {
    allowed.iter().any(|a| a == "ru") && !allowed.iter().any(|a| a == "uk" || a == "be")
}

/// Cheap Russian look-alike for text shown while an utterance is still running.
fn to_russian_letters(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'і' | 'ї' | 'ў' => 'и',
            'І' | 'Ї' => 'И',
            'є' => 'е',
            'Є' => 'Е',
            'ґ' => 'г',
            'Ґ' => 'Г',
            other => other,
        })
        .collect()
}

fn emit(v: Value) {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{v}");
    let _ = o.flush();
}

fn arg(a: &[String], key: &str) -> Option<String> {
    a.iter()
        .position(|x| x == key)
        .and_then(|i| a.get(i + 1))
        .cloned()
}

fn i16_to_f32(b: &[u8]) -> Vec<f32> {
    b.chunks_exact(2)
        .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)
        .collect()
}

const READER_QUEUE_FRAMES: usize = 15_000;

fn spawn_reader() -> Receiver<Msg> {
    let (tx, rx) = sync_channel(READER_QUEUE_FRAMES);
    std::thread::spawn(move || {
        let mut r = BufReader::with_capacity(1 << 16, std::io::stdin().lock());
        loop {
            let mut h = [0u8; 5];
            if r.read_exact(&mut h).is_err() {
                let _ = tx.send(Msg::Stop);
                return;
            }
            let len = u32::from_le_bytes([h[1], h[2], h[3], h[4]]) as usize;
            let mut p = vec![0u8; len];
            if r.read_exact(&mut p).is_err() {
                let _ = tx.send(Msg::Stop);
                return;
            }
            let m = match h[0] {
                1 if len >= 8 => Msg::Audio {
                    t_ns: u64::from_le_bytes(p[..8].try_into().unwrap()),
                    pcm: i16_to_f32(&p[8..]),
                },
                2 => match serde_json::from_slice::<Value>(&p)
                    .ok()
                    .and_then(|v| v["op"].as_str().map(str::to_owned))
                {
                    Some(op) if op == "flush" => Msg::Flush,
                    Some(op) if op == "stop" => Msg::Stop,
                    _ => continue,
                },
                3 if len >= 9 => {
                    let ll = p[8] as usize;
                    Msg::Utt {
                        id: u64::from_le_bytes(p[..8].try_into().unwrap()),
                        lang: String::from_utf8_lossy(&p[9..9 + ll]).into_owned(),
                        pcm: i16_to_f32(&p[9 + ll..]),
                    }
                }
                _ => continue,
            };
            let stop = matches!(m, Msg::Stop);
            if tx.send(m).is_err() || stop {
                return;
            }
        }
    });
    rx
}

struct Chunk {
    t0: u64,
    t1: u64,
    pcm: Vec<f32>,
}

enum Ev {
    Chunk(Chunk),
    Flush,
    Stop,
}

/// Re-chunks 20 ms frames into `n` sample blocks.
struct Chunker {
    n: usize,
    buf: Vec<f32>,
    t0: u64,
}
impl Chunker {
    fn take(&mut self, all: bool) -> Option<Chunk> {
        if self.buf.len() >= self.n || (all && !self.buf.is_empty()) {
            let k = self.n.min(self.buf.len());
            let pcm: Vec<f32> = self.buf.drain(..k).collect();
            let t0 = self.t0;
            let t1 = t0 + (pcm.len() as u64) * 1_000_000_000 / 16_000;
            self.t0 = t1;
            return Some(Chunk { t0, t1, pcm });
        }
        None
    }
}

fn next_ev(rx: &Receiver<Msg>, ch: &mut Chunker, pending: &mut VecDeque<Ev>) -> Ev {
    loop {
        if let Some(e) = pending.pop_front() {
            return e;
        }
        match rx.recv() {
            Ok(Msg::Audio { t_ns, pcm }) => {
                if ch.buf.is_empty() {
                    ch.t0 = t_ns;
                }
                ch.buf.extend_from_slice(&pcm);
                while let Some(c) = ch.take(false) {
                    pending.push_back(Ev::Chunk(c));
                }
            }
            Ok(Msg::Flush) => {
                while let Some(c) = ch.take(true) {
                    pending.push_back(Ev::Chunk(c));
                }
                pending.push_back(Ev::Flush);
            }
            Ok(Msg::Stop) | Err(_) => return Ev::Stop,
            Ok(Msg::Utt { .. }) => {}
        }
    }
}

fn run_stream(a: &[String]) -> Result<(), BoxErr> {
    let model = arg(a, "--model").ok_or("--model")?;
    let vad_path = arg(a, "--vad").ok_or("--vad")?;
    let lang = arg(a, "--lang").unwrap_or_else(|| "auto".into());
    let right: i32 = arg(a, "--right").and_then(|s| s.parse().ok()).unwrap_or(6);
    let chunk_ms: usize = arg(a, "--chunk-ms").and_then(|s| s.parse().ok()).unwrap_or(160);
    let hang: u32 = arg(a, "--hang-ms")
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(480)
        / chunk_ms as u32;
    let max_utt_ns: u64 = arg(a, "--max-utt-s")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(25)
        * 1_000_000_000;
    // S3: languages the user speaks. Auto language detection drifts into Ukrainian on Russian speech;
    // when Russian is allowed and Ukrainian is not, such an utterance is decoded again with the ru-RU prompt.
    let allowed: Vec<String> = arg(a, "--allowed")
        .map(|v| {
            v.split(',')
                .map(|x| x.trim().to_lowercase())
                .filter(|x| !x.is_empty())
                .collect()
        })
        .unwrap_or_default();
    // Prompts for the re-decode, in order of preference, for the allowed languages we have one for.
    let rescue_langs: Vec<&str> = langpolicy::rescue_tags(&allowed, 4);
    // The guard also runs with a single-language hint: a hint is only a prompt, the model still writes
    // Cyrillic on Russian speech under `en-US` (measured: 163 foreign letters on 20 recordings).
    let guard = !allowed.is_empty();
    let rescue_ru = guard; // keep the audio of the utterance for a possible re-decode
    let thr: f32 = arg(a, "--vad-threshold")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.5);

    let asr = Model::load(&model)?;
    let vad = Model::load(&vad_path)?;
    if let Some(ms) = std::env::var("LOWK_QA_LOAD_DELAY_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
    let mut asr_s = asr.session()?;
    let mut vad_s = vad.vad_session()?;
    let run = RunOptions {
        // no hint = the model's auto language slot
        language: if lang == "auto" { None } else { Some(lang) },
        ..Default::default()
    };
    let so = StreamOptions {
        family: Some(StreamExtension::ParakeetStream(ParakeetStreamOptions {
            att_context_right: Some(right),
        })),
        ..Default::default()
    };
    // Warm-up: compiles the Metal pipelines so the first utterance is not billed for it.
    {
        let mut s = asr_s.stream(&run, &so)?;
        let z = vec![0.0f32; 2560];
        for _ in 0..6 {
            s.feed(&z)?;
        }
        s.finalize()?;
    }
    emit(json!({"ev":"ready","backend":asr.backend()}));

    let rx = spawn_reader();
    let mut ch = Chunker {
        n: chunk_ms * 16,
        buf: vec![],
        t0: 0,
    };
    let mut pending = VecDeque::new();
    let mut preroll: VecDeque<Chunk> = VecDeque::new();
    let mut utt: u64 = 0;
    let mut last_ack = 0u64;
    let (mut vad_t, mut asr_t) = (0f64, 0f64);

    'outer: loop {
        let c = match next_ev(&rx, &mut ch, &mut pending) {
            Ev::Chunk(c) => c,
            Ev::Flush => continue,
            Ev::Stop => break,
        };
        let tv = std::time::Instant::now();
        let probs = vad_s.stream_feed(&c.pcm)?.probs;
        vad_t += tv.elapsed().as_secs_f64();
        if c.t1 - last_ack >= 1_000_000_000 {
            last_ack = c.t1;
            emit(json!({"ev":"ack","t_ns":c.t1,"vad_s":vad_t,"asr_s":asr_t}));
        }
        if !probs.iter().any(|p| *p >= thr) {
            preroll.push_back(c);
            while preroll.len() > 2 {
                preroll.pop_front();
            }
            continue;
        }
        // ---- an utterance starts ----
        utt += 1;
        let mut rev = 0u32;
        let t_start = preroll.front().map_or(c.t0, |p| p.t0);
        let mut t_end = c.t1;
        let mut last = String::new();
        let mut stream = asr_s.stream(&run, &so)?;
        let mut first = vec![];
        first.extend(preroll.drain(..));
        first.push(c);
        let mut silent = 0u32;
        let mut stop_all = false;
        let mut kept: Vec<Chunk> = if rescue_ru {
            first
                .iter()
                .map(|c| Chunk {
                    t0: c.t0,
                    t1: c.t1,
                    pcm: c.pcm.clone(),
                })
                .collect()
        } else {
            vec![]
        };
        let mut todo: VecDeque<Chunk> = first.into();
        loop {
            while let Some(c) = todo.pop_front() {
                t_end = c.t1;
                if rescue_ru && !kept.iter().any(|k| k.t0 == c.t0) {
                    kept.push(Chunk {
                        t0: c.t0,
                        t1: c.t1,
                        pcm: c.pcm.clone(),
                    });
                }
                let ta = std::time::Instant::now();
                let u = stream.feed(&c.pcm)?;
                asr_t += ta.elapsed().as_secs_f64();
                if u.result_changed {
                    let mut t = clean(&stream.text().display());
                    if guard && foreign_count(&t, &allowed) > 0 {
                        if map_to_russian(&allowed) {
                            t = to_russian_letters(&t);
                        }
                        t = strip_foreign(&t, &allowed);
                    }
                    if !t.is_empty() && t != last {
                        last = t.clone();
                        emit(json!({"ev":"stt","kind":"partial","utt":utt,"rev":rev,"text":t,
                                    "t_start_ns":t_start,"t_audio_end_ns":t_end}));
                        rev += 1;
                    }
                }
            }
            if t_end - t_start >= max_utt_ns {
                break;
            }
            match next_ev(&rx, &mut ch, &mut pending) {
                Ev::Chunk(c) => {
                    let tv = std::time::Instant::now();
                    let p = vad_s.stream_feed(&c.pcm)?.probs;
                    vad_t += tv.elapsed().as_secs_f64();
                    if p.iter().any(|x| *x >= thr) {
                        silent = 0;
                    } else {
                        silent += 1;
                    }
                    if c.t1 - last_ack >= 1_000_000_000 {
                        last_ack = c.t1;
                        emit(json!({"ev":"ack","t_ns":c.t1,"vad_s":vad_t,"asr_s":asr_t}));
                    }
                    todo.push_back(c);
                    if silent >= hang {
                        // feed the trailing silence too, then close
                        while let Some(c) = todo.pop_front() {
                            t_end = c.t1;
                            if rescue_ru && !kept.iter().any(|k| k.t0 == c.t0) {
                                kept.push(Chunk {
                                    t0: c.t0,
                                    t1: c.t1,
                                    pcm: c.pcm.clone(),
                                });
                            }
                            stream.feed(&c.pcm)?;
                        }
                        break;
                    }
                }
                Ev::Flush => break,
                Ev::Stop => {
                    stop_all = true;
                    break;
                }
            }
        }
        stream.finalize()?;
        let mut t = clean(&stream.text().full);
        // raw_text is available in the pinned binding even with filtering enabled, so the
        // ordinary streaming text and its token projection stay exactly as before.
        let (_, detected) = parse_locale_tags(&stream.snapshot().raw_text);
        let mut detected = if let Some(forced) = run.language.as_deref() {
            Some((forced.split('-').next().unwrap_or(forced).to_owned(), "forced"))
        } else {
            detected.map(|l| (l, "tag"))
        };
        drop(stream);
        // An untagged utterance keeps today's behaviour: only the foreign-letter guard applies.
        if guard
            && needs_language_rescue(
                detected.as_ref().map(|(l, _)| l.as_str()),
                &allowed,
                run.language.is_some(),
            )
        {
            let mut candidates = Vec::new();
            for l in &rescue_langs {
                let o = RunOptions {
                    language: Some((*l).into()),
                    ..Default::default()
                };
                if let Ok(mut s2) = asr_s.stream(&o, &so) {
                    if kept.iter().all(|c| s2.feed(&c.pcm).is_ok()) && s2.finalize().is_ok() {
                        candidates.push((langpolicy::primary(l), clean(&s2.text().full)));
                    }
                }
            }
            if let Some(index) = pick_rescue(&t, &candidates, &allowed) {
                let (lang, candidate) = &candidates[index];
                let keep_candidate = use_rescue_candidate(&t, candidate, &allowed);
                eprintln!(
                    "[rescue] distance={:.3} kept={} lang={}",
                    normalized_distance(&t, candidate),
                    if keep_candidate { "candidate" } else { "original" },
                    lang
                );
                let source = if keep_candidate {
                    t = candidate.clone();
                    "rescue"
                } else {
                    "rescue_tag"
                };
                detected = Some((lang.clone(), source));
            }
        }
        if guard && foreign_count(&t, &allowed) > 0 {
            // S3: drifted into letters outside the user's languages: decode the same audio again with each
            // allowed language's prompt and keep the cleanest text; whatever is still foreign is dropped.
            let mut best = (foreign_count(&t, &allowed), t.clone());
            for l in &rescue_langs {
                let o = RunOptions {
                    language: Some((*l).into()),
                    ..Default::default()
                };
                if let Ok(mut s2) = asr_s.stream(&o, &so) {
                    let ok = kept.iter().all(|c| s2.feed(&c.pcm).is_ok());
                    if ok && s2.finalize().is_ok() {
                        let again = clean(&s2.text().full);
                        let n = foreign_count(&again, &allowed);
                        if !again.is_empty() && n < best.0 {
                            best = (n, again);
                            detected = Some((l.split('-').next().unwrap_or(l).to_owned(), "rescue"));
                        }
                    }
                }
                if best.0 == 0 {
                    break;
                }
            }
            t = best.1;
            if map_to_russian(&allowed) {
                t = to_russian_letters(&t);
            }
            t = strip_foreign(&t, &allowed);
        }
        if !t.is_empty() {
            let mut event = json!({"ev":"stt","kind":"final","utt":utt,"rev":rev,"text":t,
                        "t_start_ns":t_start,"t_audio_end_ns":t_end});
            if let Some((lang, source)) = detected {
                event["lang"] = json!(lang);
                event["lang_src"] = json!(source);
            }
            emit(event);
        }
        if stop_all {
            break 'outer;
        }
    }
    Ok(())
}

fn run_correct(a: &[String]) -> Result<(), BoxErr> {
    let model = arg(a, "--model").ok_or("--model")?;
    let backend = match arg(a, "--backend").as_deref() {
        Some("cpu") => Backend::Cpu,
        Some("cpu-accel") => Backend::CpuAccel,
        _ => Backend::Auto,
    };
    let m = Model::load_with(
        &model,
        &ModelOptions {
            backend,
            ..Default::default()
        },
    )?;
    let threads: i32 = arg(a, "--threads").and_then(|s| s.parse().ok()).unwrap_or(0);
    let mut s = m.session_with(&SessionOptions {
        n_threads: threads,
        ..Default::default()
    })?;
    emit(json!({"ev":"ready","backend":m.backend()}));
    let rx = spawn_reader();
    let prompt = arg(a, "--prompt");
    while let Ok(msg) = rx.recv() {
        match msg {
            Msg::Utt { id, lang, pcm } => {
                let t = std::time::Instant::now();
                let opts = RunOptions {
                    language: if lang.is_empty() || lang == "auto" {
                        None
                    } else {
                        Some(lang)
                    },
                    family: prompt.as_ref().map(|p| {
                        transcribe_cpp::RunExtension::Whisper(WhisperRunOptions {
                            initial_prompt: Some(p.clone()),
                            ..Default::default()
                        })
                    }),
                    ..Default::default()
                };
                match s.run(&pcm, &opts) {
                    Ok(r) => emit(json!({"ev":"corr","id":id,"text":r.text.trim(),
                                         "ms":t.elapsed().as_millis() as u64,
                                         "lang":r.language})),
                    Err(e) => emit(json!({"ev":"error","id":id,"message":e.to_string()})),
                }
            }
            Msg::Stop => break,
            _ => {}
        }
    }
    Ok(())
}

/// Loads the model(s) once and exits.
fn run_warm(a: &[String]) -> Result<(), BoxErr> {
    let model = arg(a, "--model").ok_or("--model")?;
    let asr = Model::load(&model)?;
    if arg(a, "--vad").is_some() {
        // same warm-up as `stream`: compiles the GPU pipelines
        let right: i32 = arg(a, "--right").and_then(|s| s.parse().ok()).unwrap_or(3);
        let mut s = asr.session()?;
        let run = RunOptions::default();
        let so = StreamOptions {
            family: Some(StreamExtension::ParakeetStream(ParakeetStreamOptions {
                att_context_right: Some(right),
            })),
            ..Default::default()
        };
        let mut st = s.stream(&run, &so)?;
        let z = vec![0.0f32; 2560];
        for _ in 0..6 {
            st.feed(&z)?;
        }
        st.finalize()?;
    }
    emit(json!({"ev":"ready","backend":asr.backend()}));
    Ok(())
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.get(1).map(String::as_str) == Some("--version") {
        println!("lowk-stt-worker {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let r = match a.get(1).map(String::as_str) {
        Some("warm") => run_warm(&a),
        Some("stream") => run_stream(&a),
        Some("correct") => run_correct(&a),
        _ => Err("usage: lowk-stt-worker <stream|correct> --model ...".into()),
    };
    if let Err(e) = r {
        emit(json!({"ev":"error","message":e.to_string(),"fatal":true}));
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s3_foreign_letters_are_detected_stripped_and_mapped() {
        let ruen: Vec<String> = vec!["ru".into(), "en".into()];
        assert!(foreign_count("Підбегум от Sales", &ruen) > 0);
        assert_eq!(foreign_count("Подведём итоги от Sales, ёжик", &ruen), 0);
        assert_eq!(foreign_count("Bułżą rauncie? Ебета.", &ruen), 3);
        assert_eq!(foreign_count("Okay 可 我 أ", &ruen), 3);
        assert_eq!(foreign_count("Schöne Grüße", &["de".into()]), 0);
        assert_eq!(foreign_count("x ł", &[]), 0);
        assert_eq!(
            strip_foreign("Давай Bułżą rauncie? Ебета.", &ruen),
            "Давай rauncie? Ебета."
        );
        assert_eq!(to_russian_letters("Підбегум З фідбиком"), "Пидбегум З фидбиком");
        assert!(map_to_russian(&ruen));
        assert!(!map_to_russian(&["ru".into(), "uk".into()]));
        assert!(!map_to_russian(&["en".into()]));
        // en-only: Cyrillic is foreign, German umlauts are not wanted, Polish selected allows ł
        assert_eq!(foreign_count("Привет hello", &["en".into()]), 6);
        assert_eq!(foreign_count("Bułżą", &["pl".into(), "en".into()]), 0);
    }

    #[test]
    fn untagged_utterance_is_not_rescued() {
        let allowed = vec!["ru".into(), "en".into()];
        assert!(!needs_language_rescue(None, &allowed, false));
    }

    #[test]
    fn language_rescue_decisions() {
        let allowed = vec!["ru".into(), "en".into()];
        for tag in ["uk", "bg", "es", "pl"] {
            assert!(needs_language_rescue(Some(tag), &allowed, false));
            assert!(!needs_language_rescue(Some(tag), &allowed, true));
            assert!(!needs_language_rescue(Some(tag), &[], false));
        }
        for tag in ["ru", "en"] {
            assert!(!needs_language_rescue(Some(tag), &allowed, false));
        }
        let candidates = vec![("en".into(), "hello".into()), ("ru".into(), "text".into())];
        assert_eq!(
            pick_rescue(
                "\u{043f}\u{0440}\u{0438}\u{0432}\u{0435}\u{0442}",
                &candidates,
                &allowed
            ),
            Some(1)
        );
        assert_eq!(pick_rescue("hello", &candidates, &allowed), Some(0));
        assert_eq!(pick_rescue("123", &candidates, &allowed), Some(1));
        assert_eq!(pick_rescue("hello", &[], &allowed), None);
    }

    #[test]
    fn rescue_candidate_distance_guard() {
        let allowed = vec!["en".into()];
        assert!(use_rescue_candidate("hello world", "hello worlds", &allowed));
        assert!(!use_rescue_candidate("hello world", "different words", &allowed));
        assert!(use_rescue_candidate(
            "\u{043f}\u{0440}\u{0438}\u{0432}\u{0435}\u{0442}",
            "different words",
            &allowed
        ));
        assert_eq!(normalized_distance("abcdefghij", "abcxyzghij"), 0.30);
        assert!(use_rescue_candidate("abcdefghij", "abcxyzghij", &allowed));
        assert_eq!(normalized_distance("Hello,   WORLD!", "hello world"), 0.0);
        assert_eq!(normalized_distance("", ""), 0.0);
        assert_eq!(normalized_distance("!!!", " "), 0.0);
        assert_eq!(normalized_distance("hello", ""), 1.0);
        assert_eq!(normalized_distance("", "hello"), 1.0);
        assert!(use_rescue_candidate("", "", &allowed));
        assert!(!use_rescue_candidate("hello", "", &allowed));
        assert!(!use_rescue_candidate("", "hello", &allowed));
    }

    #[test]
    fn locale_tags_are_removed_and_last_language_is_used() {
        assert_eq!(
            parse_locale_tags("<ru-RU>hello <en-US>world"),
            ("hello world".into(), Some("en".into()))
        );
        assert_eq!(parse_locale_tags("hello <unk>"), ("hello <unk>".into(), None));
    }

    #[test]
    fn s1_clean_drops_replacement_and_control_characters() {
        assert_eq!(
            clean("А, о\u{FFFD}кей.  Расскажи\u{7} ко\u{FFFD}"),
            "А, окей. Расскажи ко"
        );
        assert_eq!(clean("  \u{FFFD} "), "");
    }
}
