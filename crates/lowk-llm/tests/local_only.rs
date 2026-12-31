use lowk_llm::{ChatClient, ChatLedger, ChatOptions, LlmConfig, OpenAiClient, ProviderKind};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::Duration;

fn ask(base_url: String) {
    let mut c = LlmConfig::new(ProviderKind::Custom, base_url, "m");
    c.local_only = true;
    c.max_retries = 0;
    c.connect_timeout = Duration::from_millis(300);
    let mut ledger = ChatLedger::new();
    ledger.append_user("private");
    let asked = OpenAiClient::new(c).stream_ex(&ledger, &ChatOptions::default(), &mut |_| {}, &|| true);
    assert!(asked.is_err());
}

#[test]
fn a_local_only_request_follows_no_redirect() {
    let elsewhere = TcpListener::bind("127.0.0.1:0").unwrap();
    elsewhere.set_nonblocking(true).unwrap();
    let to = format!("http://{}/v1/chat/completions", elsewhere.local_addr().unwrap());
    let here = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", here.local_addr().unwrap());
    let (answered, done) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut s, _) = here.accept().unwrap();
        let mut b = [0u8; 4096];
        let _ = s.read(&mut b);
        let _ = write!(
            s,
            "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let _ = answered.send(());
    });
    ask(base);
    done.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(elsewhere.accept().is_err(), "the redirect was followed");
}

#[test]
fn a_local_only_request_goes_past_the_proxy() {
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    proxy.set_nonblocking(true).unwrap();
    assert!(lowk_platform::proxy::set_manual(&format!(
        "http://{}",
        proxy.local_addr().unwrap()
    )));
    ask("http://10.255.255.1:9/v1".into());
    assert!(proxy.accept().is_err(), "the request went to the proxy");
}
