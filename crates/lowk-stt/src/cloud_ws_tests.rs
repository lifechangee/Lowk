use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::channel;
use std::sync::Mutex;

type Peer = WebSocket<TcpStream>;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[derive(Default)]
struct Rec {
    events: Mutex<Vec<SttEvent>>,
    errors: Mutex<Vec<SttError>>,
}

impl SttSink for Rec {
    fn emit(&self, ev: SttEvent) {
        self.events.lock().unwrap().push(ev);
    }
    fn error(&self, e: SttError) {
        self.errors.lock().unwrap().push(e);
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

fn drain(mut ws: Peer) {
    while let Ok(m) = ws.read() {
        if matches!(&m, Message::Text(t) if t.is_empty()) {
            say(&mut ws, json!({"tokens": [], "finished": true}));
        }
    }
}

struct Rig {
    tx: Option<SyncSender<Out>>,
    sink: Arc<Rec>,
    done: Receiver<()>,
}

fn link(vendor: Vendor, url: String) -> Link {
    Link {
        url,
        keepalive: ms(100),
        ..Link::new(vendor, Stream::Me, vec![], "k".into())
    }
}

fn start(link: Link) -> Rig {
    let (tx, rx) = sync_channel(1000);
    let sink = Arc::new(Rec::default());
    let (done_tx, done) = channel();
    let s: Arc<dyn SttSink> = sink.clone();
    let stats = Arc::new(StreamStats::default());
    std::thread::spawn(move || {
        run(link, s, rx, stats);
        let _ = done_tx.send(());
    });
    Rig {
        tx: Some(tx),
        sink,
        done,
    }
}

impl Rig {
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
            match ws.read() {
                Ok(Message::Text(t)) if t.is_empty() => say(&mut ws, json!({"finished": true})),
                Ok(Message::Text(t)) => seen.lock().unwrap().push(t.to_string()),
                Ok(_) => {}
                Err(e) if is_timeout(&e) => return fail(ws, 408, "request_timeout"),
                Err(_) => return,
            }
        }
    });
    let mut rig = start(link(Vendor::Soniox, url));
    std::thread::sleep(ms(1500));
    assert_eq!(rig.sink.recoverable(), Vec::<bool>::new());
    assert!(got
        .lock()
        .unwrap()
        .contains(&r#"{"type":"keepalive"}"#.to_string()));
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
    std::thread::sleep(ms(2000));
    assert_eq!(rig.sink.recoverable(), vec![true]);
    assert_eq!(rig.sink.texts(), vec!["back"]);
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
        std::thread::sleep(ms(1500));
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
    std::thread::sleep(ms(2500));
    assert_eq!(rig.sink.recoverable(), vec![false]);
    assert_eq!(connections.load(Ordering::SeqCst), 1);
    assert!(rig.stop(ms(1000)));
}
