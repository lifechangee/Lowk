use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::mpsc::channel;
use std::sync::Mutex;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::CloseFrame;

type Peer = WebSocket<TcpStream>;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[derive(Default)]
struct Rec {
    events: Mutex<Vec<SttEvent>>,
    errors: Mutex<Vec<SttError>>,
    recovered: AtomicUsize,
}

impl SttSink for Rec {
    fn emit(&self, ev: SttEvent) {
        self.events.lock().unwrap().push(ev);
    }
    fn error(&self, e: SttError) {
        self.errors.lock().unwrap().push(e);
    }
    fn recovered(&self, _: Stream) {
        self.recovered.fetch_add(1, Ordering::SeqCst);
    }
}

impl Rec {
    fn texts(&self) -> Vec<String> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .map(|e| e.text.clone())
            .collect()
    }
    fn recoverable(&self) -> Vec<bool> {
        self.errors
            .lock()
            .unwrap()
            .iter()
            .map(|e| e.recoverable)
            .collect()
    }
}

fn listen(serve: impl Fn(usize, TcpStream) + Send + Sync + 'static) -> (String, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("ws://{}/", l.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let serve = Arc::new(serve);
    let n = count.clone();
    std::thread::spawn(move || {
        for c in l.incoming().map_while(std::io::Result::ok) {
            let (i, serve) = (n.fetch_add(1, Ordering::SeqCst), serve.clone());
            std::thread::spawn(move || serve(i, c));
        }
    });
    (url, count)
}

fn mock(serve: impl Fn(usize, Peer) + Send + Sync + 'static) -> (String, Arc<AtomicUsize>) {
    listen(move |i, c| {
        if let Ok(ws) = tungstenite::accept(c) {
            serve(i, ws);
        }
    })
}

fn say(ws: &mut Peer, v: Value) {
    let _ = ws.send(Message::text(v.to_string()));
}

fn fail(mut ws: Peer, code: u16, kind: &str) {
    say(
        &mut ws,
        json!({"tokens": [], "error_code": code, "error_type": kind, "error_message": kind}),
    );
    let _ = ws.close(None);
    while ws.read().is_ok() {}
}

fn words(text: &str, start_ms: u64, end_ms: u64) -> Value {
    json!({"tokens": [
        {"text": text, "start_ms": start_ms, "end_ms": end_ms, "is_final": true},
        {"text": "<end>", "is_final": true},
    ]})
}

fn hear(ws: &mut Peer) -> tungstenite::Result<Message> {
    loop {
        let m = ws.read()?;
        if let Message::Text(t) = &m {
            let v: Value = serde_json::from_str(t).unwrap_or_default();
            if v["type"] == "ping" {
                say(ws, json!({"type": "pong", "id": v["id"]}));
                continue;
            }
        }
        return Ok(m);
    }
}

fn drain(mut ws: Peer) {
    while let Ok(m) = hear(&mut ws) {
        if matches!(&m, Message::Text(t) if t.is_empty()) {
            say(&mut ws, json!({"tokens": [], "finished": true}));
        }
    }
}

struct Rig {
    tx: Option<SyncSender<Out>>,
    sink: Arc<Rec>,
    done: Receiver<()>,
    stats: Arc<StreamStats>,
}

fn link(vendor: Vendor, url: String) -> Link {
    Link {
        url,
        keepalive: ms(100),
        backoff: ms(20),
        backoff_cap: ms(200),
        healthy: ms(5000),
        write: ms(500),
        ping: ms(100),
        pong_wait: ms(3000),
        rate: 1000.0,
        ..Link::new(vendor, Stream::Me, vec![], "k".into())
    }
}

fn start(link: Link) -> Rig {
    let (tx, rx) = sync_channel(1000);
    let sink = Arc::new(Rec::default());
    let (done_tx, done) = channel();
    let s: Arc<dyn SttSink> = sink.clone();
    let stats = Arc::new(StreamStats::default());
    let st = stats.clone();
    std::thread::spawn(move || {
        run(link, s, rx, st);
        let _ = done_tx.send(());
    });
    Rig {
        tx: Some(tx),
        sink,
        done,
        stats,
    }
}

impl Rig {
    fn audio(&self, t_ms: u64, samples: usize) {
        let tx = self.tx.as_ref().unwrap();
        tx.send(Out::Audio(1_000_000_000 + t_ms * 1_000_000, vec![0.5; samples]))
            .unwrap();
    }

    fn stop(&mut self, within: Duration) -> bool {
        if let Some(tx) = self.tx.take() {
            let _ = tx.try_send(Out::Stop);
        }
        self.done.recv_timeout(within).is_ok()
    }
}

#[test]
fn a_silent_soniox_stream_is_kept_open() {
    let got = Arc::new(Mutex::new(Vec::new()));
    let seen = got.clone();
    let (url, connections) = mock(move |_, mut ws| {
        let _ = ws.get_ref().set_read_timeout(Some(ms(600)));
        loop {
            match hear(&mut ws) {
                Ok(Message::Text(t)) if t.is_empty() => say(&mut ws, json!({"finished": true})),
                Ok(Message::Text(t)) => seen.lock().unwrap().push(t.to_string()),
                Ok(_) => {}
                Err(e) if is_timeout(&e) => return fail(ws, 408, "request_timeout"),
                Err(_) => return,
            }
        }
    });
    let mut rig = start(link(Vendor::Soniox, url));
    wait_until("keepalives past the server's idle limit", || {
        got.lock().unwrap().len() >= 15
    });
    assert_eq!(got.lock().unwrap()[14], r#"{"type":"keepalive"}"#);
    assert_eq!(rig.sink.recoverable(), Vec::<bool>::new());
    assert_eq!(connections.load(Ordering::SeqCst), 1);
    assert!(rig.stop(ms(3000)));
}

#[test]
fn a_request_timeout_is_not_fatal() {
    let (url, _) = mock(|i, mut ws| {
        let _ = ws.read();
        if i == 0 {
            return fail(ws, 408, "request_timeout");
        }
        say(&mut ws, words("back", 0, 100));
        drain(ws);
    });
    let mut rig = start(link(Vendor::Soniox, url));
    wait_until("text after the timeout", || !rig.sink.texts().is_empty());
    assert_eq!(rig.sink.recoverable(), vec![true]);
    assert_eq!(rig.sink.texts(), vec!["back"]);
    assert!(rig.stop(ms(3000)));
}

#[test]
fn a_silent_reconnect_reports_recovery() {
    let (url, _) = mock(|i, mut ws| {
        let _ = ws.read();
        if i == 0 {
            return fail(ws, 503, "service_unavailable");
        }
        drain(ws);
    });
    let mut rig = start(link(Vendor::Soniox, url));
    wait_until("the recovery", || rig.sink.recovered.load(Ordering::SeqCst) == 1);
    assert_eq!(rig.sink.recoverable(), vec![true]);
    assert!(rig.sink.texts().is_empty());
    assert!(rig.stop(ms(3000)));
}

#[test]
fn authorisation_and_payment_errors_are_fatal() {
    for (code, kind) in [
        (401, "unauthenticated"),
        (402, "organization_balance_exhausted"),
        (403, "permission_denied"),
    ] {
        let (url, connections) = mock(move |_, mut ws| {
            let _ = ws.read();
            fail(ws, code, kind);
        });
        let mut rig = start(link(Vendor::Soniox, url));
        wait_until("the error", || !rig.sink.recoverable().is_empty());
        std::thread::sleep(ms(300));
        assert_eq!(rig.sink.recoverable(), vec![false], "{code}");
        assert_eq!(connections.load(Ordering::SeqCst), 1, "{code}");
        assert!(rig.stop(ms(1000)));
    }
}

#[test]
fn a_key_refused_at_the_handshake_is_fatal() {
    let (url, connections) = listen(|_, mut c| {
        let _ = c.read(&mut [0u8; 4096]);
        let _ = c.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n");
    });
    let mut rig = start(link(Vendor::Deepgram, url));
    wait_until("the error", || !rig.sink.recoverable().is_empty());
    std::thread::sleep(ms(300));
    assert_eq!(rig.sink.recoverable(), vec![false]);
    assert_eq!(connections.load(Ordering::SeqCst), 1);
    assert!(rig.stop(ms(1000)));
}

fn why(rig: &Rig) -> Vec<(Option<ErrorCode>, Option<String>)> {
    let errors = rig.sink.errors.lock().unwrap();
    errors.iter().map(|e| (e.code, e.service.clone())).collect()
}

#[test]
fn a_refusal_names_the_service_and_says_key_or_money() {
    for (status, code) in [
        (401, Some(ErrorCode::ApiKeyRejected)),
        (402, Some(ErrorCode::NoCredit)),
        (403, None),
    ] {
        let (url, _) = mock(move |_, mut ws| {
            let _ = ws.read();
            fail(ws, status, "refused");
        });
        let mut rig = start(link(Vendor::Soniox, url));
        wait_until("the error", || !why(&rig).is_empty());
        assert!(rig.stop(ms(1000)));
        assert_eq!(why(&rig), vec![(code, Some("Soniox".to_string()))], "{status}");

        let (url, _) = listen(move |_, mut c| {
            let _ = c.read(&mut [0u8; 4096]);
            let _ = write!(c, "HTTP/1.1 {status} Refused\r\nContent-Length: 0\r\n\r\n");
        });
        let mut rig = start(link(Vendor::Deepgram, url));
        wait_until("the error", || !why(&rig).is_empty());
        assert!(rig.stop(ms(1000)));
        assert_eq!(
            why(&rig),
            vec![(code, Some("Deepgram".to_string()))],
            "handshake {status}"
        );
    }
}

fn wait_until(what: &str, ready: impl Fn() -> bool) {
    let t0 = Instant::now();
    while !ready() {
        assert!(t0.elapsed() < Duration::from_secs(8), "{what}");
        std::thread::sleep(ms(5));
    }
}

fn count_audio(mut ws: Peer, samples: &AtomicUsize) {
    while let Ok(m) = hear(&mut ws) {
        match m {
            Message::Binary(b) => {
                samples.fetch_add(b.len() / 2, Ordering::SeqCst);
            }
            Message::Text(t) if t.is_empty() => say(&mut ws, json!({"tokens": [], "finished": true})),
            _ => {}
        }
    }
}

#[test]
fn reconnects_start_again_after_a_connection_has_worked() {
    let (url, connections) = listen(|i, c| {
        if i != 6 && i != 13 {
            return;
        }
        let Ok(mut ws) = tungstenite::accept(c) else {
            return;
        };
        let _ = ws.read();
        say(&mut ws, words(if i == 6 { "first" } else { "second" }, 0, 100));
        if i == 6 {
            let _ = ws.close(None);
            while ws.read().is_ok() {}
        } else {
            drain(ws);
        }
    });
    let mut rig = start(link(Vendor::Soniox, url));
    wait_until("both texts", || rig.sink.texts() == ["first", "second"]);
    assert_eq!(connections.load(Ordering::SeqCst), 14);
    assert_eq!(rig.sink.recoverable(), vec![true, true]);
    assert!(rig.stop(ms(3000)));
}

#[test]
fn audio_over_a_gap_is_kept_up_to_a_limit_and_the_rest_counted() {
    let up = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let samples = Arc::new(AtomicUsize::new(0));
    let (online, got) = (up.clone(), samples.clone());
    let (url, connections) = listen(move |_, c| {
        if !online.load(Ordering::SeqCst) {
            return;
        }
        if let Ok(ws) = tungstenite::accept(c) {
            count_audio(ws, &got);
        }
    });
    let mut rig = start(Link {
        gap_samples: 16_000,
        ..link(Vendor::Soniox, url)
    });
    wait_until("a failed attempt", || connections.load(Ordering::SeqCst) > 4);
    for i in 0..30 {
        rig.audio(i * 100, 1600);
    }
    std::thread::sleep(ms(400));
    up.store(true, Ordering::SeqCst);
    wait_until("the kept second", || samples.load(Ordering::SeqCst) >= 16_000);
    assert!(rig.stop(ms(3000)));
    assert_eq!(samples.load(Ordering::SeqCst), 16_000);
    assert_eq!(rig.stats.dropped_frames.load(Ordering::Relaxed), 20);
}

#[test]
fn a_busy_server_is_retried_less_and_less_often() {
    let times = Arc::new(Mutex::new(Vec::new()));
    let (seen, t0) = (times.clone(), Instant::now());
    let (url, _) = mock(move |_, mut ws| {
        seen.lock().unwrap().push(t0.elapsed().as_millis());
        let _ = ws.read();
        fail(ws, 503, "service_unavailable");
    });
    let mut rig = start(Link {
        backoff: ms(100),
        backoff_cap: ms(10_000),
        ..link(Vendor::Soniox, url)
    });
    wait_until("five attempts", || times.lock().unwrap().len() >= 5);
    let t = times.lock().unwrap().clone();
    assert!(t[4] - t[0] >= 1500, "attempts at {t:?}");
    assert_eq!(rig.sink.recoverable(), vec![true]);
    assert!(rig.stop(ms(1000)));
}

#[test]
fn stop_does_not_wait_for_the_backoff() {
    let (url, connections) = listen(|_, _| {});
    let mut rig = start(Link {
        backoff: ms(30_000),
        backoff_cap: ms(30_000),
        ..link(Vendor::Soniox, url)
    });
    wait_until("a failed attempt", || connections.load(Ordering::SeqCst) == 1);
    std::thread::sleep(ms(100));
    assert!(rig.stop(ms(500)));
}

#[test]
fn timestamps_follow_capture_time_over_a_pause() {
    let samples = Arc::new(AtomicUsize::new(0));
    let got = samples.clone();
    let (url, _) = mock(move |_, mut ws| {
        while let Ok(m) = hear(&mut ws) {
            let Message::Binary(b) = m else { continue };
            if got.fetch_add(b.len() / 2, Ordering::SeqCst) + b.len() / 2 == 32_000 {
                say(&mut ws, words("before", 500, 1000));
                say(&mut ws, words("after", 1200, 1500));
                say(&mut ws, json!({"tokens": [], "finished": true}));
            }
        }
    });
    let mut rig = start(link(Vendor::Soniox, url));
    rig.audio(0, 16_000);
    rig.audio(10_000, 16_000);
    wait_until("both texts", || rig.sink.texts().len() == 2);
    let at: Vec<(u64, u64)> = rig
        .sink
        .events
        .lock()
        .unwrap()
        .iter()
        .map(|e| {
            let ms = |ns: u64| (ns - 1_000_000_000) / 1_000_000;
            (ms(e.t_start_ns), ms(e.t_audio_end_ns))
        })
        .collect();
    assert_eq!(at, vec![(500, 1000), (10_200, 10_500)]);
    assert!(rig.stop(ms(3000)));
    assert_eq!(samples.load(Ordering::SeqCst), 32_000);
}

#[test]
fn a_peer_that_stops_reading_does_not_hang_stop() {
    let (url, _) = mock(|i, mut ws| {
        if i == 0 {
            say(
                &mut ws,
                json!({"tokens": [{"text": "half", "start_ms": 0, "end_ms": 100, "is_final": false}]}),
            );
        }
        std::thread::sleep(ms(60_000));
    });
    let mut rig = start(Link {
        gap_samples: usize::MAX,
        stop_budget: ms(6000),
        ..link(Vendor::Soniox, url)
    });
    wait_until("the partial", || !rig.sink.texts().is_empty());
    for i in 0..40 {
        rig.audio(i * 25_000, 400_000);
    }
    std::thread::sleep(ms(500));
    assert!(rig.stop(ms(10_000)), "stop hangs");
    let events = rig.sink.events.lock().unwrap();
    let kept = events.iter().filter(|e| e.kind == SttKind::Final);
    assert_eq!(kept.map(|e| e.text.as_str()).collect::<Vec<_>>(), ["half"]);
}

#[test]
fn silence_the_service_has_covered_is_not_a_backlog() {
    let (url, _) = mock(|_, mut ws| {
        while let Ok(m) = hear(&mut ws) {
            if matches!(m, Message::Binary(_)) {
                let empty = json!({"type": "Results", "is_final": false, "start": 0.0, "duration": 5.0,
                    "channel": {"alternatives": [{"transcript": ""}]}});
                say(&mut ws, empty);
            }
        }
    });
    let mut rig = start(link(Vendor::Deepgram, url));
    rig.audio(0, 80_000);
    wait_until("the covered silence", || {
        rig.stats.acked_ns.load(Ordering::Relaxed) == 6_000_000_000
    });
    assert!(rig.sink.texts().is_empty());
    rig.stop(ms(3000));
}

#[test]
fn silence_soniox_has_covered_is_not_a_backlog() {
    let (url, _) = mock(|_, mut ws| {
        while let Ok(m) = hear(&mut ws) {
            if matches!(m, Message::Binary(_)) {
                say(&mut ws, json!({"tokens": [], "total_audio_proc_ms": 5000}));
            }
        }
    });
    let mut rig = start(link(Vendor::Soniox, url));
    rig.audio(0, 80_000);
    wait_until("the covered silence", || {
        rig.stats.acked_ns.load(Ordering::Relaxed) == 6_000_000_000
    });
    assert!(rig.sink.texts().is_empty());
    rig.stop(ms(3000));
}

#[test]
fn audio_after_a_fatal_error_is_not_a_backlog() {
    let (url, _) = mock(|_, mut ws| {
        let _ = ws.read();
        let _ = ws.close(Some(CloseFrame {
            code: CloseCode::Policy,
            reason: "no".into(),
        }));
        while ws.read().is_ok() {}
    });
    let mut rig = start(link(Vendor::Soniox, url));
    rig.audio(0, 1600);
    wait_until("the error", || !rig.sink.recoverable().is_empty());
    std::thread::sleep(ms(100));
    rig.stats.note_pushed(62_000_000_000);
    assert_eq!(rig.stats.backlog_ms(), 0);
    rig.stop(ms(3000));
}

#[test]
fn stop_does_not_send_a_long_backlog_to_a_slow_peer_to_the_end() {
    let (url, _) = mock(|_, mut ws| {
        say(&mut ws, words("here", 0, 100));
        while ws.read().is_ok() {
            std::thread::sleep(ms(150));
        }
    });
    let mut rig = start(Link {
        gap_samples: usize::MAX,
        stop_budget: ms(500),
        ..link(Vendor::Soniox, url)
    });
    wait_until("the text", || !rig.sink.texts().is_empty());
    for i in 0..60 {
        rig.audio(i * 25_000, 400_000);
    }
    assert!(rig.stop(ms(4_000)), "stop waits for the whole backlog");
    assert!(rig.stats.dropped_frames.load(Ordering::Relaxed) > 0);
}

#[test]
fn a_close_reason_is_reported_and_a_policy_refusal_is_fatal() {
    for (code, recoverable) in [(CloseCode::Policy, false), (CloseCode::Error, true)] {
        let (url, connections) = mock(move |_, mut ws| {
            let _ = ws.read();
            let _ = ws.close(Some(CloseFrame {
                code,
                reason: "DATA-0000".into(),
            }));
            while ws.read().is_ok() {}
        });
        let mut rig = start(link(Vendor::Deepgram, url));
        rig.audio(0, 1600);
        wait_until("the error", || !rig.sink.recoverable().is_empty());
        std::thread::sleep(ms(300));
        assert_eq!(rig.sink.recoverable(), vec![recoverable], "{code}");
        let message = rig.sink.errors.lock().unwrap()[0].message.clone();
        assert!(message.contains("DATA-0000"), "{message}");
        assert_eq!(connections.load(Ordering::SeqCst) == 1, !recoverable, "{code}");
        assert!(rig.stop(ms(3000)));
    }
}

fn lossy(first: impl Fn(&mut Peer) + Send + Sync + 'static) -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let samples = Arc::new(AtomicUsize::new(0));
    let got = samples.clone();
    let (url, connections) = mock(move |i, mut ws| {
        if i > 0 {
            return count_audio(ws, &got);
        }
        first(&mut ws);
        std::thread::sleep(ms(60_000));
    });
    (url, samples, connections)
}

fn read_audio(ws: &mut Peer, samples: usize) {
    let mut got = 0;
    while got < samples {
        let Ok(m) = ws.read() else { return };
        if let Message::Binary(b) = m {
            got += b.len() / 2;
        }
    }
}

fn silent_link(url: String) -> Link {
    Link {
        pong_wait: ms(500),
        write: ms(30_000),
        ..link(Vendor::Soniox, url)
    }
}

#[test]
fn audio_swallowed_by_a_dead_link_is_sent_again() {
    let (url, samples, _) = lossy(|_| {});
    let mut rig = start(silent_link(url));
    for i in 0..10 {
        rig.audio(i * 100, 1600);
    }
    wait_until("the audio on a new connection", || {
        samples.load(Ordering::SeqCst) >= 16_000
    });
    std::thread::sleep(ms(200));
    assert_eq!(samples.load(Ordering::SeqCst), 16_000);
    assert_eq!(rig.stats.dropped_frames.load(Ordering::Relaxed), 0);
    assert!(rig.stop(ms(3000)));
}

#[test]
fn audio_that_already_came_back_as_text_is_not_sent_again() {
    let (url, samples, _) = lossy(|ws| {
        read_audio(ws, 16_000);
        say(ws, words("one", 0, 450));
    });
    let mut rig = start(silent_link(url));
    for i in 0..10 {
        rig.audio(i * 100, 1600);
    }
    wait_until("the rest on a new connection", || {
        samples.load(Ordering::SeqCst) >= 8_800
    });
    std::thread::sleep(ms(200));
    assert_eq!(samples.load(Ordering::SeqCst), 16_000 - 7_200);
    assert_eq!(rig.sink.texts(), vec!["one"]);
    assert!(rig.stop(ms(3000)));
}

#[test]
fn audio_confirmed_by_pongs_is_not_sent_again() {
    let deaf = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let pings = Arc::new(AtomicUsize::new(0));
    let (stop, answered) = (deaf.clone(), pings.clone());
    let (url, samples, _) = lossy(move |ws| {
        while !stop.load(Ordering::SeqCst) {
            let Ok(m) = ws.read() else { return };
            let Message::Text(t) = m else { continue };
            let v: Value = serde_json::from_str(&t).unwrap_or_default();
            if v["type"] == "ping" {
                say(ws, json!({"type": "pong", "id": v["id"]}));
                answered.fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    let mut rig = start(silent_link(url));
    for i in 0..10 {
        rig.audio(i * 100, 1600);
    }
    wait_until("pongs after the audio", || pings.load(Ordering::SeqCst) >= 6);
    deaf.store(true, Ordering::SeqCst);
    std::thread::sleep(ms(300));
    for i in 10..20 {
        rig.audio(i * 100, 1600);
    }
    wait_until("the unconfirmed part", || {
        samples.load(Ordering::SeqCst) >= 16_000
    });
    std::thread::sleep(ms(200));
    assert_eq!(samples.load(Ordering::SeqCst), 16_000);
    assert!(rig.stop(ms(3000)));
}

#[test]
fn a_backlog_is_sent_no_faster_than_the_vendors_accept() {
    let arrived = Arc::new(Mutex::new(Vec::new()));
    let seen = arrived.clone();
    let (url, _) = mock(move |_, mut ws| {
        while let Ok(m) = hear(&mut ws) {
            match m {
                Message::Binary(b) => seen.lock().unwrap().push((Instant::now(), b.len() / 2)),
                Message::Text(t) if t.is_empty() => say(&mut ws, json!({"finished": true})),
                _ => {}
            }
        }
    });
    let mut rig = start(Link {
        rate: Link::new(Vendor::Soniox, Stream::Me, vec![], "k".into()).rate,
        ..link(Vendor::Soniox, url)
    });
    for i in 0..40 {
        rig.audio(i * 100, 1600);
    }
    let total = || arrived.lock().unwrap().iter().map(|a| a.1).sum::<usize>();
    wait_until("four seconds of audio", || total() == 64_000);
    let at = arrived.lock().unwrap().clone();
    let took = at[at.len() - 1].0 - at[0].0;
    let audio = Duration::from_secs_f64((64_000 - at[at.len() - 1].1) as f64 / 16_000.0);
    assert!(took >= audio.mul_f64(0.78), "{took:?} for {audio:?} of audio");
    assert!(took < audio.mul_f64(1.3), "{took:?} for {audio:?} of audio");
    assert!(rig.stop(ms(3000)));
}

#[test]
fn stop_during_an_outage_tries_once_more_and_counts_what_is_lost() {
    for comes_back in [true, false] {
        let up = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let samples = Arc::new(AtomicUsize::new(0));
        let (online, got) = (up.clone(), samples.clone());
        let (url, connections) = listen(move |_, c| {
            if !online.load(Ordering::SeqCst) {
                return;
            }
            if let Ok(ws) = tungstenite::accept(c) {
                count_audio(ws, &got);
            }
        });
        let mut rig = start(Link {
            backoff: ms(30_000),
            backoff_cap: ms(30_000),
            ..link(Vendor::Soniox, url)
        });
        wait_until("a failed attempt", || connections.load(Ordering::SeqCst) == 1);
        for i in 0..10 {
            rig.audio(i * 100, 1600);
        }
        std::thread::sleep(ms(200));
        up.store(comes_back, Ordering::SeqCst);
        assert!(rig.stop(ms(4000)));
        assert_eq!(connections.load(Ordering::SeqCst), 2, "{comes_back}");
        let (sent, lost) = if comes_back { (16_000, 0) } else { (0, 10) };
        wait_until("the audio", || samples.load(Ordering::SeqCst) == sent);
        assert_eq!(rig.stats.dropped_frames.load(Ordering::Relaxed), lost);
    }
}

#[test]
fn stop_does_not_wait_for_a_connect_in_flight() {
    let (url, connections) = listen(|_, c| {
        std::thread::sleep(ms(60_000));
        drop(c);
    });
    let mut rig = start(Link {
        stop_budget: ms(500),
        ..link(Vendor::Soniox, url)
    });
    wait_until("the connect", || connections.load(Ordering::SeqCst) == 1);
    rig.audio(0, 1600);
    assert!(rig.stop(ms(2500)), "stop waits for the handshake");
    assert_eq!(rig.stats.dropped_frames.load(Ordering::Relaxed), 1);
}

#[test]
fn the_whole_stop_has_one_deadline() {
    let (url, _) = mock(|_, mut ws| {
        say(&mut ws, words("here", 0, 100));
        while hear(&mut ws).is_ok() {}
    });
    let mut rig = start(Link {
        stop_budget: ms(3000),
        rate: 1.25,
        ..link(Vendor::Soniox, url)
    });
    wait_until("the text", || !rig.sink.texts().is_empty());
    for i in 0..100 {
        rig.audio(i * 100, 1600);
    }
    assert!(rig.stop(ms(4500)), "stop has more than one wait");
    assert!(rig.stats.dropped_frames.load(Ordering::Relaxed) > 0);
}

#[test]
fn a_bare_close_in_mid_call_does_not_confirm_the_audio() {
    let (url, samples, _) = lossy(|ws| {
        read_audio(ws, 16_000);
        let _ = ws.close(None);
        while ws.read().is_ok() {}
    });
    let mut rig = start(Link {
        stop_budget: ms(6000),
        ..link(Vendor::Deepgram, url)
    });
    for i in 0..10 {
        rig.audio(i * 100, 1600);
    }
    wait_until("the audio on a new connection", || {
        samples.load(Ordering::SeqCst) >= 16_000
    });
    assert!(rig.stop(ms(10_000)));
}

fn talks_but_never_pongs(mut ws: Peer, reads: bool) {
    let _ = ws.get_ref().set_read_timeout(Some(ms(100)));
    for i in 0..300 {
        if reads {
            let _ = ws.read();
        } else {
            std::thread::sleep(ms(100));
        }
        say(&mut ws, words("still here", i * 100, i * 100 + 50));
    }
}

#[test]
fn a_late_pong_is_not_death_while_results_still_arrive() {
    let (url, connections) = mock(|_, ws| talks_but_never_pongs(ws, true));
    let mut rig = start(Link {
        pong_wait: ms(500),
        ..link(Vendor::Soniox, url)
    });
    wait_until("the first words", || !rig.sink.texts().is_empty());
    std::thread::sleep(ms(1800));
    assert_eq!(connections.load(Ordering::SeqCst), 1);
    assert_eq!(rig.sink.recoverable(), Vec::<bool>::new());
    assert!(rig.stop(ms(10_000)));
}

#[test]
fn a_link_that_only_talks_back_does_not_live_for_ever() {
    let (url, connections) = mock(|_, ws| talks_but_never_pongs(ws, false));
    let mut rig = start(Link {
        pong_wait: ms(500),
        ..link(Vendor::Soniox, url)
    });
    wait_until("a new connection", || connections.load(Ordering::SeqCst) >= 2);
    assert!(rig.stop(ms(10_000)));
}
#[test]
fn stop_keeps_the_last_third_for_the_final_words() {
    let (url, _) = mock(|_, mut ws| {
        say(&mut ws, words("here", 0, 100));
        while let Ok(m) = hear(&mut ws) {
            if matches!(&m, Message::Text(t) if t.is_empty()) {
                std::thread::sleep(ms(300));
                say(&mut ws, words("last words", 100, 200));
                say(&mut ws, json!({"finished": true}));
            }
        }
    });
    let mut rig = start(Link {
        stop_budget: ms(3000),
        rate: 1.25,
        ..link(Vendor::Soniox, url)
    });
    wait_until("the text", || !rig.sink.texts().is_empty());
    for i in 0..100 {
        rig.audio(i * 100, 1600);
    }
    assert!(rig.stop(ms(6000)));
    assert!(rig.sink.texts().contains(&"last words".to_string()));
}

fn stop_with_a_blocked_write(write: Duration, then: fn(&mut Peer)) -> (Duration, Vec<String>) {
    let asked_to_stop = Arc::new(AtomicBool::new(false));
    let stopping = asked_to_stop.clone();
    let (url, connections) = listen(move |_, c| {
        std::thread::sleep(ms(300));
        if let Ok(mut ws) = tungstenite::accept(c) {
            while !stopping.load(Ordering::SeqCst) {
                std::thread::sleep(ms(10));
            }
            then(&mut ws);
            std::thread::sleep(ms(60_000));
        }
    });
    let link = Link {
        gap_samples: usize::MAX,
        write,
        ..link(Vendor::Soniox, url)
    };
    let (caller, idle, budget) = (link.caller.clone(), link.stop_idle, link.stop_budget);
    let (tx, rx) = sync_channel(1000);
    let sink = Arc::new(Rec::default());
    let heard = sink.clone();
    let th = std::thread::spawn(move || run(link, heard, rx, Arc::default()));
    for i in 0..40 {
        let at = 1_000_000_000 + i * 25_000_000_000;
        tx.send(Out::Audio(at, vec![0.5; 400_000])).unwrap();
    }
    wait_until("the connect", || connections.load(Ordering::SeqCst) == 1);
    std::thread::sleep(ms(1000));
    let asked = Instant::now();
    asked_to_stop.store(true, Ordering::SeqCst);
    caller.stop(Some(tx), Some(th), idle, budget);
    (asked.elapsed(), sink.texts())
}

#[test]
fn a_write_that_blocks_after_stop_ends_with_the_stop_budget() {
    let (write, allowed) = if cfg!(windows) {
        (WRITE, STOP_BUDGET + 2 * WRITE + ms(2000))
    } else {
        (ms(30_000), STOP_BUDGET + ms(2000))
    };
    let (took, _) = stop_with_a_blocked_write(write, |_| {});
    assert!(took < allowed, "stop took {took:?}");
}

#[test]
fn words_that_arrive_while_a_write_is_blocked_at_stop_still_reach_the_call() {
    let (write, then): (_, fn(&mut Peer)) = if cfg!(windows) {
        (WRITE, |ws| {
            std::thread::sleep(ms(1000));
            say(ws, words("at three", 0, 100));
            std::thread::sleep(ms(1000));
            say(ws, words("at five", 100, 200));
        })
    } else {
        (ms(30_000), |ws| {
            std::thread::sleep(ms(3000));
            say(ws, words("at three", 0, 100));
            std::thread::sleep(ms(2500));
            say(ws, words("at five", 100, 200));
        })
    };
    let (_, mut texts) = stop_with_a_blocked_write(write, then);
    if cfg!(windows) {
        texts.truncate(2);
    }
    assert_eq!(texts, ["at three", "at five"]);
}

#[test]
fn a_server_that_never_stops_talking_cannot_hold_stop() {
    let (took, _) = stop_with_a_blocked_write(ms(30_000), |ws| {
        for i in 0..4000 {
            say(ws, words("again", i * 10, i * 10 + 5));
            std::thread::sleep(ms(5));
        }
    });
    assert!(took < STOP_BUDGET + ms(2000), "stop took {took:?}");
}

#[test]
fn audio_sent_but_not_confirmed_when_stop_gives_up_is_counted() {
    let samples = Arc::new(AtomicUsize::new(0));
    let got = samples.clone();
    let (url, _) = mock(move |_, ws| count_without_finishing(ws, &got));
    let mut rig = start(Link {
        stop_budget: ms(500),
        ping: ms(60_000),
        ..link(Vendor::Soniox, url)
    });
    for i in 0..10 {
        rig.audio(i * 100, 1600);
    }
    wait_until("the audio", || samples.load(Ordering::SeqCst) == 16_000);
    assert!(rig.stop(ms(4000)));
    assert_eq!(rig.stats.dropped_frames.load(Ordering::Relaxed), 10);
}

fn count_without_finishing(mut ws: Peer, samples: &AtomicUsize) {
    while let Ok(m) = hear(&mut ws) {
        if let Message::Binary(b) = m {
            samples.fetch_add(b.len() / 2, Ordering::SeqCst);
        }
    }
}

#[test]
fn an_aborted_stream_never_sends_what_it_was_holding() {
    let up = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let samples = Arc::new(AtomicUsize::new(0));
    let (online, got) = (up.clone(), samples.clone());
    let (url, connections) = listen(move |_, c| {
        if !online.load(Ordering::SeqCst) {
            return;
        }
        if let Ok(ws) = tungstenite::accept(c) {
            count_audio(ws, &got);
        }
    });
    let link = Link {
        backoff: ms(30_000),
        backoff_cap: ms(30_000),
        ..link(Vendor::Soniox, url)
    };
    let caller = link.caller.clone();
    let mut rig = start(link);
    wait_until("a failed attempt", || connections.load(Ordering::SeqCst) == 1);
    for i in 0..10 {
        rig.audio(i * 100, 1600);
    }
    std::thread::sleep(ms(200));
    up.store(true, Ordering::SeqCst);
    caller.aborted.store(true, Ordering::SeqCst);
    assert!(rig.stop(ms(4000)));
    std::thread::sleep(ms(200));
    assert_eq!(samples.load(Ordering::SeqCst), 0);
}

#[test]
fn abort_returns_at_once_while_a_write_is_blocked_and_ends_the_stream() {
    let (url, connections) = listen(|_, c| {
        if let Ok(_ws) = tungstenite::accept(c) {
            std::thread::sleep(ms(60_000));
        }
    });
    let (write, ends_within) = if cfg!(windows) {
        (WRITE, WRITE + ms(2000))
    } else {
        (ms(30_000), ms(2000))
    };
    let link = Link {
        gap_samples: usize::MAX,
        write,
        ..link(Vendor::Soniox, url)
    };
    let caller = link.caller.clone();
    let (tx, rx) = sync_channel(1000);
    let sink = Arc::new(Rec::default());
    let heard = sink.clone();
    let (done_tx, done) = channel();
    let th = std::thread::spawn(move || {
        run(link, heard, rx, Arc::default());
        let _ = done_tx.send(());
    });
    for i in 0..40 {
        let at = 1_000_000_000 + i * 25_000_000_000;
        tx.send(Out::Audio(at, vec![0.5; 400_000])).unwrap();
    }
    wait_until("the connect", || connections.load(Ordering::SeqCst) == 1);
    std::thread::sleep(ms(1000));
    let mut engine = CloudEngine {
        desc: descriptor(Vendor::Soniox),
        vendor: Vendor::Soniox,
        stream: Stream::Me,
        stats: Arc::default(),
        tx: Some(tx),
        th: Some(th),
        caller,
    };
    let asked = Instant::now();
    engine.abort().unwrap();
    assert!(asked.elapsed() < ms(500), "abort took {:?}", asked.elapsed());
    assert!(
        done.recv_timeout(ends_within).is_ok(),
        "the stream is still alive"
    );
    assert!(sink.recoverable().is_empty());
}

#[test]
fn an_aborted_stream_still_hands_over_what_it_had_recognised() {
    let (url, _) = mock(|_, mut ws| {
        say(
            &mut ws,
            json!({"tokens": [{"text": "half a sentence", "start_ms": 0, "end_ms": 100, "is_final": false}]}),
        );
        while hear(&mut ws).is_ok() {}
    });
    let link = link(Vendor::Soniox, url);
    let caller = link.caller.clone();
    let mut rig = start(link);
    wait_until("the partial", || !rig.sink.texts().is_empty());
    caller.abort();
    assert!(rig.stop(ms(3000)));
    let events = rig.sink.events.lock().unwrap();
    let last = events.last().unwrap();
    assert_eq!(
        (last.kind, last.text.as_str()),
        (SttKind::Final, "half a sentence")
    );
}

fn words_after_the_end(delay: Option<Duration>) -> (String, Arc<AtomicUsize>) {
    mock(move |_, mut ws| {
        while let Ok(m) = hear(&mut ws) {
            if let (true, Some(delay)) = (matches!(&m, Message::Text(t) if t.is_empty()), delay) {
                std::thread::sleep(delay);
                say(&mut ws, words("late words", 0, 100));
                say(&mut ws, json!({"finished": true}));
            }
        }
    })
}

fn patient_link(url: String) -> Link {
    Link {
        stop_idle: ms(300),
        stop_budget: ms(3000),
        ping: ms(60_000),
        ..link(Vendor::Soniox, url)
    }
}

impl Rec {
    fn lost_the_end(&self) -> usize {
        self.errors
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.code == Some(ErrorCode::SttCloudLate) && !e.recoverable)
            .count()
    }
}

#[test]
fn stop_waits_longer_while_audio_is_unconfirmed_and_reports_no_loss_when_it_arrives() {
    let (url, _) = words_after_the_end(Some(ms(1000)));
    let mut rig = start(patient_link(url));
    rig.audio(0, 1600);
    assert!(rig.stop(ms(2500)));
    assert_eq!(rig.sink.texts(), ["late words"]);
    assert_eq!(rig.sink.lost_the_end(), 0);
}

#[test]
fn stop_that_gives_up_on_audio_says_so_once() {
    let (url, _) = words_after_the_end(None);
    let mut rig = start(Link {
        stop_budget: ms(800),
        ..patient_link(url)
    });
    for i in 0..10 {
        rig.audio(i * 100, 1600);
    }
    assert!(rig.stop(ms(2500)));
    assert_eq!(rig.sink.lost_the_end(), 1);
}

#[test]
fn stop_with_nothing_outstanding_does_not_wait_for_the_long_budget() {
    let (url, connections) = words_after_the_end(None);
    let mut rig = start(Link {
        stop_budget: ms(30_000),
        ..patient_link(url)
    });
    wait_until("the connection", || connections.load(Ordering::SeqCst) == 1);
    std::thread::sleep(ms(200));
    assert!(rig.stop(ms(1500)));
    assert_eq!(rig.sink.lost_the_end(), 0);
}

fn reconnecting(second_wait: Duration, answers: bool) -> (String, Arc<AtomicUsize>) {
    listen(move |i, c| {
        if i == 1 {
            std::thread::sleep(second_wait);
        }
        if i > 1 {
            std::thread::sleep(ms(60_000));
        }
        if i == 1 && !answers {
            return;
        }
        let Ok(mut ws) = tungstenite::accept(c) else {
            return;
        };
        while let Ok(m) = hear(&mut ws) {
            if i == 0 && matches!(m, Message::Binary(_)) {
                return;
            }
            if matches!(&m, Message::Text(t) if t.is_empty()) {
                say(&mut ws, words("late words", 0, 100));
                say(&mut ws, json!({"finished": true}));
            }
        }
    })
}

#[test]
fn stop_during_a_reconnect_waits_for_it_and_delivers_the_queued_audio() {
    let (url, connections) = reconnecting(ms(800), true);
    let mut rig = start(patient_link(url));
    rig.audio(0, 1600);
    wait_until("the reconnect", || connections.load(Ordering::SeqCst) == 2);
    assert!(rig.stop(ms(2500)));
    assert_eq!(rig.sink.texts(), ["late words"]);
    assert_eq!(rig.sink.lost_the_end(), 0);
}

#[test]
fn stop_with_the_network_gone_ends_soon_after_the_try_fails_and_reports_the_loss_once() {
    let (url, connections) = reconnecting(ms(800), false);
    let mut rig = start(Link {
        stop_budget: ms(30_000),
        ..patient_link(url)
    });
    rig.audio(0, 1600);
    wait_until("the reconnect", || connections.load(Ordering::SeqCst) == 2);
    assert!(rig.stop(ms(2500)));
    assert_eq!(rig.sink.lost_the_end(), 1);
}
