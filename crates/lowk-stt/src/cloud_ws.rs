use super::{deepgram_url, descriptor, resolve_key, Parser, Vendor, SAMPLE_NS, SONIOX_MODEL, SONIOX_URL};
use crate::diag::StreamStats;
use crate::sidecar::pcm_i16;
use crate::{SttConfig, SttEngine};
use lowk_types::*;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tungstenite::client::IntoClientRequest;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::{stream::MaybeTlsStream, Message, WebSocket};

const POLL: Duration = Duration::from_millis(20);
const KEEPALIVE: Duration = Duration::from_secs(4);
const BACKOFF: Duration = Duration::from_millis(500);
const BACKOFF_CAP: Duration = Duration::from_secs(10);
const HEALTHY: Duration = Duration::from_secs(10);
const GAP_SAMPLES: usize = 30 * 16_000;
pub const STOP_BUDGET: Duration = Duration::from_secs(15);
const STOP_IDLE: Duration = Duration::from_secs(6);
const WRITE: Duration = Duration::from_secs(5);
const PING: Duration = Duration::from_secs(2);
const PONG_WAIT: Duration = Duration::from_secs(5);
const PONG_WAITS_BEFORE_GIVING_UP: u32 = 6;
const RATE: f64 = 1.25;
const STOP_MARGIN: Duration = Duration::from_millis(500);
const MESSAGE_SAMPLES: usize = 3_200;
const PACE_SLACK: Duration = Duration::from_millis(100);

#[derive(Clone)]
struct Link {
    vendor: Vendor,
    stream: Stream,
    langs: Vec<LangTag>,
    key: String,
    url: String,
    keepalive: Duration,
    backoff: Duration,
    backoff_cap: Duration,
    healthy: Duration,
    gap_samples: usize,
    stop_budget: Duration,
    stop_idle: Duration,
    write: Duration,
    ping: Duration,
    pong_wait: Duration,
    rate: f64,
    caller: Arc<Caller>,
}

impl Link {
    fn new(vendor: Vendor, stream: Stream, langs: Vec<LangTag>, key: String) -> Self {
        Self {
            url: match vendor {
                Vendor::Soniox => SONIOX_URL.into(),
                Vendor::Deepgram => deepgram_url(&langs),
            },
            vendor,
            stream,
            langs,
            key,
            keepalive: KEEPALIVE,
            backoff: BACKOFF,
            backoff_cap: BACKOFF_CAP,
            healthy: HEALTHY,
            gap_samples: GAP_SAMPLES,
            stop_budget: STOP_BUDGET,
            stop_idle: STOP_IDLE,
            write: WRITE,
            ping: PING,
            pong_wait: PONG_WAIT,
            rate: RATE,
            caller: Arc::default(),
        }
    }
}

enum Out {
    Audio(MonoNs, Vec<f32>),
    Flush,
    Stop,
}

#[derive(Clone, Copy, Default)]
enum Owed {
    #[default]
    Nothing,
    Audio,
    Words(Instant),
}

#[derive(Default)]
struct Caller {
    owed: Mutex<Owed>,
    stopped_at: OnceLock<Instant>,
    aborted: AtomicBool,
    socket: Mutex<Option<TcpStream>>,
}

impl Caller {
    fn aborted(&self) -> bool {
        self.aborted.load(Ordering::SeqCst)
    }

    fn abort(&self) {
        self.aborted.store(true, Ordering::SeqCst);
        if let Some(s) = self.socket.lock().unwrap().as_ref() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }

    fn owe(&self, audio: bool) {
        let mut owed = self.owed.lock().unwrap();
        if audio {
            *owed = Owed::Audio;
        } else if matches!(*owed, Owed::Audio) {
            *owed = Owed::Words(Instant::now());
        }
    }

    fn forget_owed(&self) {
        *self.owed.lock().unwrap() = Owed::Nothing;
    }

    fn stop_end(&self, asked: Instant, idle: Duration, budget: Duration) -> Instant {
        let quick = asked + idle.min(budget);
        let longest = asked + budget;
        match *self.owed.lock().unwrap() {
            Owed::Nothing => quick,
            Owed::Audio => longest,
            Owed::Words(since) => quick.max(since + budget / 3).min(longest),
        }
    }

    fn stop(
        &self,
        tx: Option<SyncSender<Out>>,
        th: Option<JoinHandle<()>>,
        idle: Duration,
        budget: Duration,
    ) {
        let asked = *self.stopped_at.get_or_init(Instant::now);
        if let Some(tx) = tx {
            let _ = tx.try_send(Out::Stop);
        }
        let Some(th) = th else { return };
        for (cut, after) in [(Shutdown::Write, 1), (Shutdown::Both, 2)] {
            while !th.is_finished()
                && Instant::now() < self.stop_end(asked, idle, budget) + STOP_MARGIN * after
            {
                std::thread::sleep(POLL);
            }
            if th.is_finished() {
                break;
            }
            if let Some(s) = self.socket.lock().unwrap().as_ref() {
                let _ = s.shutdown(cut);
            }
        }
        let _ = th.join();
    }
}

pub struct CloudEngine {
    desc: EngineDescriptor,
    vendor: Vendor,
    stream: Stream,
    stats: Arc<StreamStats>,
    tx: Option<SyncSender<Out>>,
    th: Option<JoinHandle<()>>,
    caller: Arc<Caller>,
}

type Ws = WebSocket<MaybeTlsStream<TcpStream>>;

fn socket(ws: &Ws) -> Option<&TcpStream> {
    match ws.get_ref() {
        MaybeTlsStream::Plain(s) => Some(s),
        MaybeTlsStream::Rustls(s) => Some(s.get_ref()),
        _ => None,
    }
}

fn set_timeout(ws: &Ws, d: Option<Duration>) {
    if let Some(s) = socket(ws) {
        let _ = s.set_read_timeout(d);
    }
}

fn tls_config() -> Arc<rustls::ClientConfig> {
    static CFG: std::sync::OnceLock<Arc<rustls::ClientConfig>> = std::sync::OnceLock::new();
    CFG.get_or_init(|| {
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        Arc::new(
            rustls::ClientConfig::builder_with_provider(lowk_platform::tls::provider())
                .with_safe_default_protocol_versions()
                .expect("tls versions")
                .with_root_certificates(roots)
                .with_no_client_auth(),
        )
    })
    .clone()
}

#[derive(Debug)]
struct Failure {
    message: String,
    fatal: bool,
    code: Option<ErrorCode>,
}

impl<E: ToString> From<E> for Failure {
    fn from(e: E) -> Self {
        Self {
            message: e.to_string(),
            fatal: false,
            code: None,
        }
    }
}

fn refused(code: u64) -> bool {
    (400..=403).contains(&code)
}

fn refusal_code(status: u64) -> Option<ErrorCode> {
    match status {
        401 => Some(ErrorCode::ApiKeyRejected),
        402 => Some(ErrorCode::NoCredit),
        _ => None,
    }
}

fn handshake_failure<R: tungstenite::handshake::HandshakeRole>(e: tungstenite::HandshakeError<R>) -> Failure {
    let status = match &e {
        tungstenite::HandshakeError::Failure(tungstenite::Error::Http(r)) => u64::from(r.status().as_u16()),
        _ => 0,
    };
    Failure {
        message: e.to_string(),
        fatal: refused(status),
        code: refusal_code(status),
    }
}

fn connect(url: &str, auth: Option<(&str, String)>, write: Duration) -> std::result::Result<Ws, Failure> {
    let mut req = url.into_client_request()?;
    if let Some((k, v)) = auth {
        req.headers_mut().insert(
            tungstenite::http::HeaderName::from_bytes(k.as_bytes())?,
            v.parse().map_err(|_| "bad header")?,
        );
    }
    let host = req.uri().host().ok_or("no host")?.to_owned();
    let tcp = lowk_platform::proxy::connect(
        &host,
        req.uri().port_u16().unwrap_or(443),
        Duration::from_secs(10),
    )?;
    let _ = tcp.set_nodelay(true);
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(10)));
    tcp.set_write_timeout(Some(write))?;
    let (ws, _) = tungstenite::client_tls_with_config(
        req,
        tcp,
        None,
        Some(tungstenite::Connector::Rustls(tls_config())),
    )
    .map_err(handshake_failure)?;
    set_timeout(&ws, Some(POLL));
    Ok(ws)
}

impl CloudEngine {
    pub fn new(vendor: Vendor, stream: Stream) -> Self {
        Self {
            desc: descriptor(vendor),
            vendor,
            stream,
            stats: Arc::new(StreamStats::default()),
            tx: None,
            th: None,
            caller: Arc::default(),
        }
    }
}

pub(crate) fn soniox_config(key: &str, langs: &[LangTag]) -> serde_json::Value {
    let hints: Vec<&str> = langs.iter().map(String::as_str).collect();
    json!({
        "api_key": key, "model": SONIOX_MODEL, "audio_format": "pcm_s16le",
        "sample_rate": 16000, "num_channels": 1, "language_hints": hints,
        "enable_language_identification": true, "enable_endpoint_detection": true,
    })
}

struct Conn {
    ws: Ws,
    parser: Parser,
    opened: Instant,
    answered: bool,
    last_tx: Instant,
    closed: bool,
    last_ping: Instant,
    last_rx: Instant,
    ping_id: u32,
    pings: VecDeque<(u32, MonoNs, Instant)>,
    sent_to: MonoNs,
    ponged_to: MonoNs,
    due: Instant,
}

fn open(link: &Link, utt_base: u64) -> std::result::Result<Conn, Failure> {
    let &Link {
        vendor,
        stream,
        ref key,
        ref langs,
        ..
    } = link;
    let ws = match vendor {
        Vendor::Soniox => {
            let mut ws = connect(&link.url, None, link.write)?;
            let cfg = soniox_config(key, langs);
            ws.send(Message::text(cfg.to_string()))?;
            ws
        }
        Vendor::Deepgram => connect(
            &link.url,
            Some(("Authorization", format!("Token {key}"))),
            link.write,
        )?,
    };
    set_timeout(&ws, Some(POLL));
    Ok(Conn {
        ws,
        parser: Parser::new(vendor, stream, utt_base),
        opened: Instant::now(),
        answered: false,
        last_tx: Instant::now(),
        closed: false,
        last_ping: Instant::now(),
        last_rx: Instant::now(),
        ping_id: 0,
        pings: VecDeque::new(),
        sent_to: 0,
        ponged_to: 0,
        due: Instant::now(),
    })
}

fn is_timeout(e: &tungstenite::Error) -> bool {
    matches!(e, tungstenite::Error::Io(io) if matches!(io.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
}

impl Conn {
    fn ping(&mut self, vendor: Vendor) -> tungstenite::Result<()> {
        self.ping_id += 1;
        self.ws.send(match vendor {
            Vendor::Soniox => Message::text(json!({"type":"ping","id":self.ping_id}).to_string()),
            Vendor::Deepgram => Message::Ping(self.ping_id.to_be_bytes().to_vec().into()),
        })?;
        self.last_ping = Instant::now();
        self.pings.push_back((self.ping_id, self.sent_to, self.last_ping));
        Ok(())
    }

    fn pace(&mut self, bytes: usize, rate: f64) {
        let audio = Duration::from_secs_f64(bytes as f64 / 32_000.0 / rate);
        let now = Instant::now();
        self.due = self.due.max(now.checked_sub(PACE_SLACK).unwrap_or(now)) + audio;
    }

    fn ponged(&mut self, id: u32, queue: &mut Queue) {
        while let Some(&(sent, mark, _)) = self.pings.front() {
            if sent > id {
                break;
            }
            self.pings.pop_front();
            queue.confirm(self.ponged_to);
            self.ponged_to = mark;
        }
    }

    fn works(&self) -> bool {
        self.answered || self.pings.len() < self.ping_id as usize
    }

    fn dead(&self, wait: Duration) -> bool {
        self.pings.front().is_some_and(|ping| {
            let unanswered = ping.2.elapsed();
            (unanswered > wait && self.last_rx.elapsed() > wait)
                || unanswered > wait * PONG_WAITS_BEFORE_GIVING_UP
        })
    }

    fn complete(&self) -> bool {
        self.parser.finished || self.closed
    }
}

fn pump(
    c: &mut Conn,
    queue: &mut Queue,
    sink: &Arc<dyn SttSink>,
    stats: &StreamStats,
    failure: &mut Option<Failure>,
) -> bool {
    loop {
        let message = c.ws.read();
        if message.is_ok() {
            c.last_rx = Instant::now();
        }
        match message {
            Ok(Message::Text(t)) => {
                let v = serde_json::from_str::<Value>(&t).unwrap_or_default();
                if v["type"] == "pong" {
                    c.ponged(v["id"].as_u64().unwrap_or(0) as u32, queue);
                    continue;
                }
                if v["error_code"].is_number() {
                    *failure = Some(Failure {
                        message: format!(
                            "{} {}",
                            v["error_code"],
                            v["error_message"].as_str().unwrap_or("")
                        ),
                        fatal: v["error_code"].as_u64().is_some_and(refused),
                        code: v["error_code"].as_u64().and_then(refusal_code),
                    });
                    return false;
                }
                c.answered = true;
                for ev in c.parser.on_message(&t, now_mono_ns()) {
                    stats.note_event(&ev);
                    sink.emit(ev);
                }
                stats.note_acked(c.parser.covered());
                queue.confirm(c.parser.heard());
                if c.parser.finished {
                    return false;
                }
            }
            Ok(Message::Pong(p)) => {
                if let Ok(id) = p.as_ref().try_into() {
                    c.ponged(u32::from_be_bytes(id), queue);
                }
            }
            Ok(Message::Close(frame)) => {
                c.closed = frame.as_ref().is_none_or(|f| f.code == CloseCode::Normal);
                *failure = frame.filter(|f| f.code != CloseCode::Normal).map(|f| Failure {
                    message: format!("closed {} {}", f.code, f.reason),
                    fatal: f.code == CloseCode::Policy,
                    code: None,
                });
                return false;
            }
            Ok(_) => {}
            Err(e) if is_timeout(&e) => return true,
            Err(e) => {
                *failure = Some(e.into());
                return false;
            }
        }
    }
}

#[derive(Default)]
struct Queue {
    frames: VecDeque<(MonoNs, Vec<f32>)>,
    unconfirmed: VecDeque<(MonoNs, Vec<f32>)>,
    samples: usize,
    gave_up: usize,
}

impl Queue {
    fn push(&mut self, t: MonoNs, pcm: Vec<f32>, cap: usize, stats: &StreamStats) {
        self.samples += pcm.len();
        self.frames.push_back((t, pcm));
        self.cap(cap, stats);
    }

    fn cap(&mut self, cap: usize, stats: &StreamStats) {
        while self.samples > cap {
            let Some((_, old)) = self.frames.pop_front() else {
                break;
            };
            self.samples -= old.len();
            stats.dropped_frames.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn message(&self) -> (usize, Vec<u8>) {
        let (mut frames, mut bytes) = (0, Vec::new());
        for (_, pcm) in &self.frames {
            pcm_i16(pcm, &mut bytes);
            frames += 1;
            if bytes.len() >= MESSAGE_SAMPLES * 2 {
                break;
            }
        }
        (frames, bytes)
    }

    fn sent(&mut self, frames: usize, parser: &mut Parser) -> MonoNs {
        let mut end = 0;
        for (t, pcm) in self.frames.drain(..frames) {
            self.samples -= pcm.len();
            parser.sent(t, pcm.len());
            end = t + pcm.len() as u64 * SAMPLE_NS;
            self.unconfirmed.push_back((t, pcm));
        }
        end
    }

    fn confirm(&mut self, upto: MonoNs) {
        while let Some((t, pcm)) = self.unconfirmed.front_mut() {
            let done = (upto.saturating_sub(*t) / SAMPLE_NS) as usize;
            if done < pcm.len() {
                pcm.drain(..done);
                *t += done as u64 * SAMPLE_NS;
                break;
            }
            self.unconfirmed.pop_front();
        }
    }

    fn requeue(&mut self, cap: usize, stats: &StreamStats) {
        while let Some(frame) = self.unconfirmed.pop_back() {
            self.samples += frame.1.len();
            self.frames.push_front(frame);
        }
        self.cap(cap, stats);
    }

    fn owes(&self) -> bool {
        !self.frames.is_empty() || !self.unconfirmed.is_empty()
    }

    fn drop_unsent(&mut self, stats: &StreamStats) {
        self.gave_up += self.frames.len();
        stats
            .dropped_frames
            .fetch_add(self.frames.len() as u64, Ordering::Relaxed);
        self.frames.clear();
        self.samples = 0;
    }

    fn abandon(&mut self, stats: &StreamStats) {
        self.drop_unsent(stats);
        self.gave_up += self.unconfirmed.len();
        stats
            .dropped_frames
            .fetch_add(self.unconfirmed.len() as u64, Ordering::Relaxed);
        self.unconfirmed.clear();
    }
}

struct Feed {
    rx: Receiver<Out>,
    queue: Queue,
    flush: bool,
    stop: bool,
    stop_idle: Duration,
    stop_budget: Duration,
    asked: Option<Instant>,
    failed_in_stop: bool,
    caller: Arc<Caller>,
}

impl Feed {
    fn take(&mut self, wait: Duration, cap: usize, stats: &StreamStats) {
        if self.caller.aborted() {
            self.queue.abandon(stats);
            self.stop = true;
            return;
        }
        if self.stop {
            return;
        }
        let first = match self.rx.recv_timeout(wait) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(Out::Stop),
        };
        for m in first.into_iter().chain(self.rx.try_iter()) {
            match m {
                Out::Audio(t, pcm) => self.queue.push(t, pcm, cap, stats),
                Out::Flush => self.flush = true,
                Out::Stop => self.stop = true,
            }
        }
        if self.stop && self.asked.is_none() {
            let asked = self.caller.stopped_at.get().copied();
            self.asked = Some(asked.unwrap_or_else(Instant::now));
        }
    }

    fn owe_while_offline(&self) {
        if self.failed_in_stop || self.queue.frames.is_empty() {
            self.caller.forget_owed();
        } else {
            self.caller.owe(true);
        }
    }

    fn deadline(&self) -> Option<Instant> {
        if self.caller.aborted() {
            return Some(Instant::now());
        }
        let asked = self.asked?;
        Some(self.caller.stop_end(asked, self.stop_idle, self.stop_budget))
    }

    fn time_is_up(&self) -> bool {
        self.deadline().is_some_and(|end| Instant::now() >= end)
    }

    fn hold(&mut self, wait: Duration, cap: usize, stats: &StreamStats) {
        let until = Instant::now() + wait;
        while !self.stop && Instant::now() < until {
            self.take(until.saturating_duration_since(Instant::now()), cap, stats);
        }
        self.flush = false;
    }
}

fn dial(
    link: &Link,
    utt_base: u64,
    feed: &mut Feed,
    stats: &StreamStats,
) -> Option<std::result::Result<Conn, Failure>> {
    let (tx, opened) = channel();
    let (to, gap) = (link.clone(), link.gap_samples);
    std::thread::spawn(move || {
        let _ = tx.send(open(&to, utt_base));
    });
    loop {
        feed.owe_while_offline();
        if feed.time_is_up() {
            return None;
        }
        match opened.recv_timeout(POLL) {
            Ok(result) => return Some(result),
            Err(RecvTimeoutError::Timeout) => feed.take(Duration::ZERO, gap, stats),
            Err(RecvTimeoutError::Disconnected) => return Some(Err("connect failed".into())),
        }
    }
}

enum Ended {
    Stopped,
    Lost(Option<Failure>),
}

fn serve(
    link: &Link,
    conn: &mut Conn,
    feed: &mut Feed,
    sink: &Arc<dyn SttSink>,
    stats: &StreamStats,
    broken: &mut bool,
) -> Ended {
    let mut failure = None;
    loop {
        let wait = if feed.queue.frames.is_empty() {
            POLL
        } else {
            conn.due.saturating_duration_since(Instant::now()).min(POLL)
        };
        feed.take(wait, link.gap_samples, stats);
        if link.caller.aborted() {
            return Ended::Lost(None);
        }
        link.caller.owe(feed.queue.owes());
        if let Some(end) = feed.deadline() {
            let left = end.saturating_duration_since(Instant::now());
            if left <= link.stop_budget / 3 {
                feed.queue.drop_unsent(stats);
            }
        }
        if !feed.queue.frames.is_empty() {
            if Instant::now() >= conn.due {
                let (frames, bytes) = feed.queue.message();
                conn.pace(bytes.len(), link.rate);
                if let Err(e) = conn.ws.send(Message::binary(bytes)) {
                    return lost(conn, &mut feed.queue, sink, stats, e);
                }
                conn.sent_to = feed.queue.sent(frames, &mut conn.parser);
                conn.last_tx = Instant::now();
            }
        } else if feed.stop {
            finalize(link, conn, feed, sink, stats);
            return Ended::Stopped;
        } else if std::mem::take(&mut feed.flush) {
            let m = match link.vendor {
                Vendor::Soniox => json!({"type":"finalize"}),
                Vendor::Deepgram => json!({"type":"Finalize"}),
            };
            if let Err(e) = conn.ws.send(Message::text(m.to_string())) {
                return lost(conn, &mut feed.queue, sink, stats, e);
            }
        } else if conn.last_tx.elapsed() > link.keepalive {
            let m = match link.vendor {
                Vendor::Soniox => json!({"type":"keepalive"}),
                Vendor::Deepgram => json!({"type":"KeepAlive"}),
            };
            if let Err(e) = conn.ws.send(Message::text(m.to_string())) {
                return lost(conn, &mut feed.queue, sink, stats, e);
            }
            conn.last_tx = Instant::now();
        }
        if conn.last_ping.elapsed() >= link.ping {
            if let Err(e) = conn.ping(link.vendor) {
                return lost(conn, &mut feed.queue, sink, stats, e);
            }
        }
        let open = pump(conn, &mut feed.queue, sink, stats, &mut failure);
        if *broken && conn.works() {
            *broken = false;
            sink.recovered(link.stream);
        }
        if !open {
            return Ended::Lost(failure);
        }
        if conn.dead(link.pong_wait) {
            return Ended::Lost(Some("the server stopped answering".into()));
        }
    }
}

fn lost(
    conn: &mut Conn,
    queue: &mut Queue,
    sink: &Arc<dyn SttSink>,
    stats: &StreamStats,
    e: tungstenite::Error,
) -> Ended {
    let mut said = None;
    pump(conn, queue, sink, stats, &mut said);
    Ended::Lost(said.filter(|f| f.fatal).or_else(|| Some(e.into())))
}

fn hand_over(conn: &mut Conn, sink: &Arc<dyn SttSink>, stats: &StreamStats) {
    for ev in conn.parser.flush(now_mono_ns()) {
        stats.note_event(&ev);
        sink.emit(ev);
    }
}

fn finalize(link: &Link, conn: &mut Conn, feed: &mut Feed, sink: &Arc<dyn SttSink>, stats: &StreamStats) {
    let end = match link.vendor {
        Vendor::Soniox => Message::text(""),
        Vendor::Deepgram => Message::text(json!({"type":"CloseStream"}).to_string()),
    };
    if conn.ws.send(end).is_ok() {
        let mut failure = None;
        while !feed.time_is_up() && pump(conn, &mut feed.queue, sink, stats, &mut failure) {
            link.caller.owe(feed.queue.owes());
        }
    }
    hand_over(conn, sink, stats);
    if conn.complete() {
        feed.queue.unconfirmed.clear();
    }
    feed.queue.abandon(stats);
    let _ = conn.ws.close(None);
}

fn run(link: Link, sink: Arc<dyn SttSink>, rx: Receiver<Out>, stats: Arc<StreamStats>) {
    let mut feed = Feed {
        rx,
        queue: Queue::default(),
        flush: false,
        stop: false,
        stop_idle: link.stop_idle,
        stop_budget: link.stop_budget,
        asked: None,
        failed_in_stop: false,
        caller: link.caller.clone(),
    };
    talk(&link, &mut feed, &sink, &stats);
    if feed.queue.gave_up > 0 && !link.caller.aborted() {
        sink.error(SttError {
            stream: link.stream,
            message: format!("{}: stopped before the end of the audio", link.vendor.id()),
            recoverable: false,
            code: Some(ErrorCode::SttCloudLate),
            service: Some(link.vendor.name().into()),
        });
    }
}

fn talk(link: &Link, feed: &mut Feed, sink: &Arc<dyn SttSink>, stats: &StreamStats) {
    let &Link {
        vendor,
        stream,
        ref key,
        ..
    } = link;
    let mut attempts = 0u32;
    let mut utt_base = 0u64;
    let mut last_try = false;
    let mut broken = false;
    loop {
        let Some(opened) = dial(link, utt_base, feed, stats) else {
            feed.queue.abandon(stats);
            return;
        };
        let failure = match opened {
            Ok(mut conn) => {
                *link.caller.socket.lock().unwrap() = socket(&conn.ws).and_then(|s| s.try_clone().ok());
                let ended = serve(link, &mut conn, feed, sink, stats, &mut broken);
                *link.caller.socket.lock().unwrap() = None;
                let Ended::Lost(failure) = ended else { return };
                if conn.answered || conn.opened.elapsed() >= link.healthy {
                    attempts = 0;
                }
                utt_base += 1_000_000;
                broken &= !conn.works();
                hand_over(&mut conn, sink, stats);
                if link.caller.aborted() {
                    feed.queue.abandon(stats);
                    return;
                }
                if conn.parser.finished {
                    feed.queue.unconfirmed.clear();
                }
                link.caller.forget_owed();
                feed.queue.requeue(link.gap_samples, stats);
                failure.unwrap_or_else(|| "connection closed".into())
            }
            Err(e) if e.fatal => e,
            Err(e) => {
                feed.failed_in_stop |= feed.stop;
                tracing::warn!(vendor = vendor.id(), error = %e.message.replace(key.as_str(), "***"), "cloud stt connect failed");
                "connect failed".into()
            }
        };
        let reason = failure.message.replace(key.as_str(), "***");
        tracing::warn!(vendor = vendor.id(), %reason, "cloud stt connection ended");
        if failure.fatal || !broken {
            broken = true;
            sink.error(SttError {
                stream,
                message: format!("{}: {reason}", vendor.id()),
                recoverable: !failure.fatal,
                code: failure.code,
                service: Some(vendor.name().into()),
            });
        }
        if failure.fatal {
            stats.note_acked(MonoNs::MAX);
            while !matches!(feed.rx.recv(), Ok(Out::Stop) | Err(_)) {}
            return;
        }
        let wait = link
            .backoff
            .saturating_mul(1 << attempts.min(16))
            .min(link.backoff_cap);
        attempts += 1;
        stats.restarts.fetch_add(1, Ordering::Relaxed);
        feed.hold(wait, link.gap_samples, stats);
        if feed.stop && (feed.queue.frames.is_empty() || std::mem::replace(&mut last_try, true)) {
            feed.queue.abandon(stats);
            return;
        }
    }
}

impl SttEngine for CloudEngine {
    fn descriptor(&self) -> &EngineDescriptor {
        &self.desc
    }

    fn start(&mut self, cfg: &SttConfig, sink: Arc<dyn SttSink>) -> Result<()> {
        let key = resolve_key(self.vendor)?;
        let (tx, rx) = sync_channel(1000);
        self.tx = Some(tx);
        let (v, s, langs, st) = (self.vendor, self.stream, cfg.langs.clone(), self.stats.clone());
        self.caller = Arc::new(Caller::default());
        let link = Link {
            caller: self.caller.clone(),
            ..Link::new(v, s, langs, key)
        };
        self.th = Some(
            std::thread::Builder::new()
                .name(format!("lowk-stt-{}-{s:?}", v.id()))
                .spawn(move || run(link, sink, rx, st))
                .map_err(|e| AppError::new(ErrorCode::SttEngine).with_detail(e.to_string()))?,
        );
        Ok(())
    }

    fn push(&mut self, f: &Frame16k) -> Result<()> {
        let Some(tx) = &self.tx else { return Ok(()) };
        self.stats
            .note_pushed(f.t_mono_ns + (f.pcm.len() as u64) * 1_000_000_000 / 16_000);
        tx.try_send(Out::Audio(f.t_mono_ns, f.pcm.clone())).map_err(|_| {
            self.stats.dropped_frames.fetch_add(1, Ordering::Relaxed);
            AppError::new(ErrorCode::SttBacklog)
        })
    }

    fn flush(&mut self) -> Result<()> {
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(Out::Flush);
        }
        Ok(())
    }

    fn abort(&mut self) -> Result<()> {
        self.caller.abort();
        self.tx = None;
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        self.caller
            .stop(self.tx.take(), self.th.take(), STOP_IDLE, STOP_BUDGET);
        Ok(())
    }

    fn backlog_ms(&self) -> u32 {
        self.stats.backlog_ms()
    }

    fn stats(&self) -> Option<StreamDiag> {
        Some(self.stats.diag(self.stream))
    }
}

impl Drop for CloudEngine {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

#[cfg(test)]
mod lang_tests {
    use super::*;

    #[test]
    fn soniox_gets_the_call_languages_as_hints() {
        let l = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            soniox_config("k", &l(&["ru", "en"]))["language_hints"],
            json!(["ru", "en"])
        );
        assert_eq!(soniox_config("k", &l(&["pl"]))["language_hints"], json!(["pl"]));
    }

    #[test]
    fn deepgram_single_language_else_multi() {
        assert!(deepgram_url(&["pl".into()]).contains("language=pl"));
        assert!(deepgram_url(&["en".into()]).contains("language=en"));
        assert!(deepgram_url(&["ru".into(), "en".into()]).contains("language=multi"));
    }
}

#[cfg(test)]
mod proxy_tests {
    use super::*;
    use lowk_platform::proxy::{
        self,
        mock::{Kind, MockProxy},
    };
    use std::net::TcpListener;

    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn ws_server() -> std::net::SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(c) = c else { continue };
                if let Ok(mut ws) = tungstenite::accept(c) {
                    let _ = ws.send(Message::text("hello"));
                    let _ = ws.flush();
                }
            }
        });
        addr
    }

    #[test]
    fn websocket_stt_connects_through_the_proxy() {
        let _g = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let backend = ws_server();
        for kind in [Kind::HttpConnect, Kind::Socks5] {
            let p = MockProxy::start(kind, backend);
            assert!(proxy::set_manual(&p.url()));
            let mut ws = connect("ws://stt.mock.test:4443/v1/listen", None, WRITE).unwrap();
            let Message::Text(t) = ws.read().unwrap() else {
                panic!("text")
            };
            assert_eq!(t.as_str(), "hello");
            assert_eq!(p.seen(), vec!["stt.mock.test:4443".to_string()], "{kind:?}");
            let mut ws = connect(&format!("ws://{backend}/x"), None, WRITE).unwrap();
            assert!(matches!(ws.read().unwrap(), Message::Text(_)));
            assert_eq!(p.seen().len(), 1, "{kind:?}: loopback went direct");
        }
        assert!(proxy::set_manual(""));
    }

    #[test]
    fn model_download_goes_through_the_proxy() {
        let _g = TURN.lock().unwrap_or_else(|e| e.into_inner());
        use lowk_platform::download::{hex, DownloadSpec, ModelStore};
        use sha2::{Digest, Sha256};
        use std::io::{BufRead, BufReader, Write};
        let body = vec![7u8; 4096];
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let backend = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut s) = c else { continue };
                let mut r = BufReader::new(s.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                }
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n");
                let _ = s.write_all(&[7u8; 4096]);
            }
        });
        let p = MockProxy::start(Kind::HttpConnect, backend);
        assert!(proxy::set_manual(&p.url()));
        let dir = std::env::temp_dir().join(format!("lowk-proxy-dl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let spec = DownloadSpec {
            file: "m.bin".into(),
            url: "http://models.mock.test:8080/m.bin".into(),
            sha256: hex(&Sha256::digest(&body)),
            size_bytes: body.len() as u64,
            license: "MIT".into(),
            license_url: String::new(),
        };
        let store = ModelStore::new(dir.clone());
        store
            .install(
                "e",
                &[spec],
                &std::sync::atomic::AtomicBool::new(false),
                &mut |_, _, _, _| {},
            )
            .unwrap();
        assert_eq!(p.seen(), vec!["models.mock.test:8080".to_string()]);
        assert!(proxy::set_manual(""));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
#[path = "cloud_ws_tests.rs"]
mod loop_tests;
