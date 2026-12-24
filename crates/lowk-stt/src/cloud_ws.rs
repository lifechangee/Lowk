use super::{deepgram_url, descriptor, resolve_key, Parser, Vendor, SONIOX_MODEL, SONIOX_URL};
use crate::diag::StreamStats;
use crate::sidecar::pcm_i16;
use crate::{SttConfig, SttEngine};
use lowk_types::*;
use serde_json::{json, Value};
use std::net::TcpStream;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tungstenite::client::IntoClientRequest;
use tungstenite::{stream::MaybeTlsStream, Message, WebSocket};

const POLL: Duration = Duration::from_millis(20);
const MAX_RECONNECTS: u32 = 3;
const KEEPALIVE: Duration = Duration::from_secs(4);

struct Link {
    vendor: Vendor,
    stream: Stream,
    langs: Vec<LangTag>,
    key: String,
    url: String,
    keepalive: Duration,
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
        }
    }
}

enum Out {
    Audio(MonoNs, Vec<f32>),
    Flush,
    Stop,
}

pub struct CloudEngine {
    desc: EngineDescriptor,
    vendor: Vendor,
    stream: Stream,
    stats: Arc<StreamStats>,
    tx: Option<SyncSender<Out>>,
    th: Option<JoinHandle<()>>,
}

type Ws = WebSocket<MaybeTlsStream<TcpStream>>;

fn set_timeout(ws: &mut Ws, d: Option<Duration>) {
    match ws.get_mut() {
        MaybeTlsStream::Plain(s) => {
            let _ = s.set_read_timeout(d);
        }
        MaybeTlsStream::Rustls(s) => {
            let _ = s.get_mut().set_read_timeout(d);
        }
        _ => {}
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
}

impl<E: ToString> From<E> for Failure {
    fn from(e: E) -> Self {
        Self {
            message: e.to_string(),
            fatal: false,
        }
    }
}

fn refused(code: u64) -> bool {
    (400..=403).contains(&code)
}

fn handshake_failure<R: tungstenite::handshake::HandshakeRole>(e: tungstenite::HandshakeError<R>) -> Failure {
    let fatal = matches!(
        &e,
        tungstenite::HandshakeError::Failure(tungstenite::Error::Http(r))
            if refused(r.status().as_u16().into())
    );
    Failure {
        message: e.to_string(),
        fatal,
    }
}

fn connect(url: &str, auth: Option<(&str, String)>) -> std::result::Result<Ws, Failure> {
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
    let (mut ws, _) = tungstenite::client_tls_with_config(
        req,
        tcp,
        None,
        Some(tungstenite::Connector::Rustls(tls_config())),
    )
    .map_err(handshake_failure)?;
    set_timeout(&mut ws, Some(POLL));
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
    sent_first: bool,
    last_tx: Instant,
}

fn open(link: &Link, utt_base: u64) -> std::result::Result<Conn, Failure> {
    let &Link {
        vendor,
        stream,
        ref key,
        ref langs,
        ..
    } = link;
    let (mut ws, first) = match vendor {
        Vendor::Soniox => {
            let mut ws = connect(&link.url, None)?;
            let cfg = soniox_config(key, langs);
            ws.send(Message::text(cfg.to_string()))?;
            (ws, false)
        }
        Vendor::Deepgram => (
            connect(&link.url, Some(("Authorization", format!("Token {key}"))))?,
            false,
        ),
    };
    set_timeout(&mut ws, Some(POLL));
    Ok(Conn {
        ws,
        parser: Parser::new(vendor, stream, utt_base),
        sent_first: first,
        last_tx: Instant::now(),
    })
}

fn is_timeout(e: &tungstenite::Error) -> bool {
    matches!(e, tungstenite::Error::Io(io) if matches!(io.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
}

fn pump(c: &mut Conn, sink: &Arc<dyn SttSink>, stats: &StreamStats, failure: &mut Option<Failure>) -> bool {
    loop {
        match c.ws.read() {
            Ok(Message::Text(t)) => {
                if let Some(v) = serde_json::from_str::<Value>(&t)
                    .ok()
                    .filter(|v| v["error_code"].is_number())
                {
                    *failure = Some(Failure {
                        message: format!(
                            "{} {}",
                            v["error_code"],
                            v["error_message"].as_str().unwrap_or("")
                        ),
                        fatal: v["error_code"].as_u64().is_some_and(refused),
                    });
                    return false;
                }
                for ev in c.parser.on_message(&t, now_mono_ns()) {
                    stats.note_event(&ev);
                    sink.emit(ev);
                }
                if c.parser.finished {
                    return false;
                }
            }
            Ok(Message::Close(_)) => return false,
            Ok(_) => {}
            Err(e) if is_timeout(&e) => return true,
            Err(e) => {
                *failure = Some(e.into());
                return false;
            }
        }
    }
}

fn run(link: Link, sink: Arc<dyn SttSink>, rx: Receiver<Out>, stats: Arc<StreamStats>) {
    let &Link {
        vendor,
        stream,
        ref key,
        ..
    } = &link;
    let mut reconnects = 0u32;
    let mut utt_base = 0u64;
    'conn: loop {
        let mut conn = match open(&link, utt_base) {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!(vendor = vendor.id(), error = %e.message.replace(key.as_str(), "***"), "cloud stt connect failed");
                reconnects += 1;
                let recoverable = !e.fatal && reconnects <= MAX_RECONNECTS;
                sink.error(SttError {
                    stream,
                    message: if e.fatal {
                        format!("{}: {}", vendor.id(), e.message.replace(key.as_str(), "***"))
                    } else {
                        format!("{}: connect failed", vendor.id())
                    },
                    recoverable,
                    code: None,
                });
                if !recoverable {
                    while let Ok(m) = rx.recv() {
                        if matches!(m, Out::Stop) {
                            return;
                        }
                    }
                    return;
                }
                std::thread::sleep(Duration::from_secs(1));
                while let Ok(m) = rx.try_recv() {
                    if matches!(m, Out::Stop) {
                        return;
                    }
                }
                continue;
            }
        };
        let mut buf = Vec::new();
        let mut failure = None;
        loop {
            match rx.recv_timeout(POLL) {
                Ok(Out::Audio(t, pcm)) => {
                    if conn.parser.t0.is_none() {
                        conn.parser.t0 = Some(t);
                    }
                    buf.clear();
                    pcm_i16(&pcm, &mut buf);
                    while let Ok(Out::Audio(_, more)) = rx.try_recv() {
                        pcm_i16(&more, &mut buf);
                    }
                    conn.sent_first = true;
                    if conn.ws.send(Message::binary(buf.clone())).is_err() {
                        break;
                    }
                    conn.last_tx = Instant::now();
                }
                Ok(Out::Flush) => {
                    let m = match vendor {
                        Vendor::Soniox => json!({"type":"finalize"}),
                        Vendor::Deepgram => json!({"type":"Finalize"}),
                    };
                    let _ = conn.ws.send(Message::text(m.to_string()));
                }
                Ok(Out::Stop) | Err(RecvTimeoutError::Disconnected) => {
                    let _ = match vendor {
                        Vendor::Soniox => conn.ws.send(Message::text("")),
                        Vendor::Deepgram => conn
                            .ws
                            .send(Message::text(json!({"type":"CloseStream"}).to_string())),
                    };
                    let t0 = Instant::now();
                    while t0.elapsed() < Duration::from_secs(6)
                        && pump(&mut conn, &sink, &stats, &mut failure)
                    {}
                    for ev in conn.parser.flush(now_mono_ns()) {
                        stats.note_event(&ev);
                        sink.emit(ev);
                    }
                    let _ = conn.ws.close(None);
                    return;
                }
                Err(RecvTimeoutError::Timeout) => {
                    if conn.last_tx.elapsed() > link.keepalive {
                        let m = match vendor {
                            Vendor::Soniox => json!({"type":"keepalive"}),
                            Vendor::Deepgram => json!({"type":"KeepAlive"}),
                        };
                        let _ = conn.ws.send(Message::text(m.to_string()));
                        conn.last_tx = Instant::now();
                    }
                }
            }
            if !pump(&mut conn, &sink, &stats, &mut failure) {
                break;
            }
        }
        utt_base += 1_000_000;
        for ev in conn.parser.flush(now_mono_ns()) {
            sink.emit(ev);
        }
        reconnects += 1;
        stats.restarts.store(reconnects, Ordering::Relaxed);
        let fatal = failure.as_ref().is_some_and(|f| f.fatal);
        let reason = failure.map_or_else(|| "connection closed".into(), |f| f.message);
        tracing::warn!(vendor = vendor.id(), reason = %reason.replace(key.as_str(), "***"), "cloud stt connection ended");
        sink.error(SttError {
            stream,
            message: format!("{}: {reason}", vendor.id()),
            recoverable: !fatal && reconnects <= MAX_RECONNECTS,
            code: None,
        });
        if fatal || reconnects > MAX_RECONNECTS {
            while let Ok(m) = rx.recv() {
                if matches!(m, Out::Stop) {
                    break;
                }
            }
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
        while let Ok(m) = rx.try_recv() {
            if matches!(m, Out::Stop) {
                return;
            }
        }
        continue 'conn;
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
        let link = Link::new(v, s, langs, key);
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
            let _ = tx.send(Out::Flush);
        }
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Out::Stop);
        }
        if let Some(h) = self.th.take() {
            let _ = h.join();
        }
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
            let mut ws = connect("ws://stt.mock.test:4443/v1/listen", None).unwrap();
            let Message::Text(t) = ws.read().unwrap() else {
                panic!("text")
            };
            assert_eq!(t.as_str(), "hello");
            assert_eq!(p.seen(), vec!["stt.mock.test:4443".to_string()], "{kind:?}");
            let mut ws = connect(&format!("ws://{backend}/x"), None).unwrap();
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
