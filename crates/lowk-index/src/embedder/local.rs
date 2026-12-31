use super::Embedder;
use lowk_platform::download::{DownloadSpec, ModelStore};
use lowk_types::{
    AppError, EmbedderInfo, EngineProgress, ErrorCode, InstallPhase, Result, DEFAULT_EMBEDDER_ID,
};
use parking_lot::Mutex;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const GEMMA_ENGINE_ID: &str = "embedder";
pub const GEMMA_FILE: &str = "embeddinggemma-2-Q8_0.gguf";
const GEMMA_REV: &str = "58faf90940886df2d62be555c8765d00dac362c5";
pub const GEMMA_LICENSE_URL: &str = "https://ai.google.dev/gemma/apache_2";
pub const INDEX_DIM: usize = 512;

pub fn gemma_assets() -> Vec<DownloadSpec> {
    vec![DownloadSpec {
        file: GEMMA_FILE.into(),
        url: format!(
            "https://huggingface.co/ggml-org/embeddinggemma-2-GGUF/resolve/{GEMMA_REV}/{GEMMA_FILE}"
        ),
        sha256: "2188ac1deca4b77dffefd603c2776a9d76d9d74ec01841392982ebb840b09135".into(),
        size_bytes: 309_855_456,
        license: "Apache-2.0".into(),
        license_url: GEMMA_LICENSE_URL.into(),
    }]
}

pub fn gemma_info(installed: bool, installing: bool) -> EmbedderInfo {
    let a = &gemma_assets()[0];
    EmbedderInfo {
        id: DEFAULT_EMBEDDER_ID.into(),
        name: "EmbeddingGemma 2 (Q8_0)".into(),
        dim: INDEX_DIM as u32,
        size_mb: a.size_mb(),
        installed,
        installing,
        license: a.license.clone(),
        license_url: a.license_url.clone(),
    }
}

pub fn model_path(store: &ModelStore) -> PathBuf {
    store.path(GEMMA_ENGINE_ID, GEMMA_FILE)
}

pub fn is_installed(store: &ModelStore) -> bool {
    store.installed(GEMMA_ENGINE_ID, &gemma_assets())
}

pub fn install(
    store: &ModelStore,
    cancel: &AtomicBool,
    on: &mut dyn FnMut(EngineProgress),
) -> Result<PathBuf> {
    let specs = gemma_assets();
    let r = store.install(
        GEMMA_ENGINE_ID,
        &specs,
        cancel,
        &mut |file, phase, done, total| {
            on(EngineProgress {
                engine: GEMMA_ENGINE_ID.into(),
                file: file.into(),
                phase,
                done_bytes: done,
                total_bytes: total,
                message: None,
            })
        },
    );
    if let Err(e) = &r {
        on(EngineProgress {
            engine: GEMMA_ENGINE_ID.into(),
            file: GEMMA_FILE.into(),
            phase: InstallPhase::Failed,
            done_bytes: 0,
            total_bytes: specs[0].size_bytes,
            message: Some(format!("{:?}", e.code)),
        });
    }
    r.map(|()| model_path(store))
}

pub fn find_worker() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "lowk-embed-worker.exe"
    } else {
        "lowk-embed-worker"
    };
    if let Ok(p) = std::env::var("LOWK_EMBED_WORKER") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    let mut c: Vec<PathBuf> = vec![];
    if let Some(d) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        c.push(d.join(name));
    }
    if let Some(d) = lowk_platform::dirs::engines() {
        c.push(d.join(name));
    }
    #[cfg(debug_assertions)]
    c.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../workers/lowk-embed-worker/target/release")
            .join(name),
    );
    c.into_iter().find(|p| p.is_file())
}

type SharedChild = Arc<Mutex<Child>>;

static LIVE: Mutex<Vec<SharedChild>> = Mutex::new(vec![]);
static HELD: AtomicBool = AtomicBool::new(false);

struct Proc {
    child: SharedChild,
    port: u16,
}

fn end(child: &SharedChild) {
    let mut c = child.lock();
    let _ = c.kill();
    let _ = c.wait();
}

impl Drop for Proc {
    fn drop(&mut self) {
        LIVE.lock().retain(|c| !Arc::ptr_eq(c, &self.child));
        end(&self.child);
    }
}

pub fn stop_workers() {
    let live = {
        let mut g = LIVE.lock();
        HELD.store(true, Ordering::SeqCst);
        std::mem::take(&mut *g)
    };
    live.iter().for_each(end);
}

pub fn allow_workers() {
    HELD.store(false, Ordering::SeqCst);
}

fn start_worker(cmd: &mut Command) -> Result<SharedChild> {
    let mut live = LIVE.lock();
    if HELD.load(Ordering::SeqCst) {
        return Err(AppError::new(ErrorCode::EmbedFailed).with_detail("workers are stopped"));
    }
    let child = cmd
        .spawn()
        .map_err(|e| AppError::new(ErrorCode::EmbedderMissing).with_detail(e.to_string()))?;
    let child = Arc::new(Mutex::new(child));
    live.push(child.clone());
    Ok(child)
}

fn worker_exit_error(st: &std::process::ExitStatus, stderr_tail: &str) -> AppError {
    tracing::warn!(exit = %st, stderr_tail, "embed worker exited while starting");
    let code = lowk_platform::process::exit_cause(st).unwrap_or(ErrorCode::EmbedFailed);
    AppError::new(code).with_detail(format!("worker exited: {st}"))
}

const QUERY_LOCK_BUDGET: Duration = Duration::from_millis(300);
const BATCH_TIMEOUT: Duration = Duration::from_secs(180);
const LATE_QUERIES_BEFORE_RESTART: u32 = 3;

fn post(
    agent: &ureq::Agent,
    port: u16,
    texts: &[String],
    limit: Duration,
) -> std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    let body = serde_json::json!({ "input": texts, "encoding_format": "float" });
    agent
        .post(&format!("http://127.0.0.1:{port}/v1/embeddings"))
        .header("Content-Type", "application/json")
        .config()
        .timeout_global(Some(limit))
        .build()
        .send(body.to_string())
}

fn failed(e: ureq::Error) -> AppError {
    let late = matches!(e, ureq::Error::Timeout(_));
    let err = AppError::new(ErrorCode::EmbedFailed).with_detail(e.to_string());
    if late {
        err.with_param("late", true)
    } else {
        err
    }
}

fn spawn(worker: &Path, model: &Path, agent: &ureq::Agent) -> Result<Proc> {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .map_err(|e| AppError::new(ErrorCode::EmbedFailed).with_detail(e.to_string()))?;
    let mut cmd = lowk_platform::process::command(worker);
    cmd.args(["-m"])
        .arg(model)
        .args(["--embedding", "--host", "127.0.0.1", "--port"])
        .arg(port.to_string())
        .args([
            "-c",
            "4096",
            "-b",
            "4096",
            "-ub",
            "4096",
            "-np",
            "1",
            "-ngl",
            "99",
            "--no-webui",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let child = start_worker(&mut cmd)?;
    let tail = child
        .lock()
        .stderr
        .take()
        .map(|e| lowk_platform::process::tail_stderr(e, 20))
        .unwrap_or_default();
    let p = Proc { child, port };
    let deadline = Instant::now() + Duration::from_secs(180);
    loop {
        let exited = p.child.lock().try_wait();
        if let Ok(Some(st)) = exited {
            return Err(worker_exit_error(&st, &lowk_platform::process::tail_text(&tail)));
        }
        let ok = agent
            .get(&format!("http://127.0.0.1:{port}/health"))
            .call()
            .map(|r| r.status().as_u16() == 200)
            .unwrap_or(false);
        if ok {
            return Ok(p);
        }
        if Instant::now() > deadline {
            tracing::warn!(stderr_tail = %lowk_platform::process::tail_text(&tail), "embed worker not ready in time");
            return Err(AppError::new(ErrorCode::EmbedFailed).with_detail("worker did not become ready"));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

pub struct LocalEmbedder {
    worker: PathBuf,
    model: PathBuf,
    dim: usize,
    id: String,
    proc: Arc<Mutex<Option<Proc>>>,
    agent: ureq::Agent,
    query_limit: Duration,
    late_in_a_row: AtomicU32,
}

impl LocalEmbedder {
    pub fn new(worker: PathBuf, model: PathBuf, dim: usize) -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .timeout_global(Some(BATCH_TIMEOUT))
            .http_status_as_error(false)
            .build()
            .into();
        Self {
            worker,
            model,
            dim,
            id: format!("{DEFAULT_EMBEDDER_ID}:{dim}"),
            proc: Default::default(),
            agent,
            query_limit: super::QUERY_TIMEOUT,
            late_in_a_row: AtomicU32::new(0),
        }
    }

    fn revive(&self) {
        let (worker, model, agent) = (self.worker.clone(), self.model.clone(), self.agent.clone());
        let proc = self.proc.clone();
        let started = std::thread::Builder::new()
            .name("lowk-embed-revive".into())
            .spawn(move || {
                let Some(mut guard) = proc.try_lock() else { return };
                if guard.is_none() {
                    match spawn(&worker, &model, &agent) {
                        Ok(p) => {
                            let warm = post(&agent, p.port, &["warm up".into()], BATCH_TIMEOUT)
                                .and_then(|mut r| r.body_mut().read_to_vec());
                            if let Err(e) = warm {
                                tracing::warn!(%e, "embed worker warm-up failed");
                            }
                            *guard = Some(p);
                        }
                        Err(e) => tracing::warn!(code = ?e.code, "embed worker restart failed"),
                    }
                }
            });
        if let Err(e) = started {
            tracing::warn!(%e, "embed worker restart not started");
        }
    }

    fn call(&self, port: u16, texts: &[String], limit: Duration) -> Result<Vec<Vec<f32>>> {
        let mut resp = post(&self.agent, port, texts, limit).map_err(failed)?;
        let status = resp.status().as_u16();
        let text = resp.body_mut().read_to_string().map_err(failed)?;
        if status != 200 {
            return Err(AppError::new(ErrorCode::EmbedFailed)
                .with_param("status", status)
                .with_detail(text.chars().take(200).collect::<String>()));
        }
        let v: serde_json::Value = serde_json::from_str(&text)
            .map_err(|e| AppError::new(ErrorCode::EmbedFailed).with_detail(e.to_string()))?;
        let mut rows: Vec<(usize, Vec<f32>)> = v["data"]
            .as_array()
            .ok_or_else(|| AppError::new(ErrorCode::EmbedFailed).with_detail("no data array"))?
            .iter()
            .enumerate()
            .filter_map(|(i, d)| {
                let idx = d["index"].as_u64().map(|x| x as usize).unwrap_or(i);
                let e = d["embedding"].as_array()?;
                Some((
                    idx,
                    e.iter().filter_map(|x| x.as_f64().map(|f| f as f32)).collect(),
                ))
            })
            .collect();
        rows.sort_by_key(|r| r.0);
        if rows.len() != texts.len()
            || rows
                .iter()
                .any(|r| r.1.len() < self.dim || r.1.iter().any(|x| !x.is_finite()))
        {
            return Err(AppError::new(ErrorCode::EmbedFailed).with_detail("unexpected embeddings shape"));
        }
        Ok(rows.into_iter().map(|r| super::truncate(r.1, self.dim)).collect())
    }
}

impl Embedder for LocalEmbedder {
    fn id(&self) -> &str {
        &self.id
    }
    fn dim(&self) -> usize {
        self.dim
    }
    fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        let busy = || AppError::new(ErrorCode::EmbedFailed).with_detail("embedder busy or not running");
        let mut guard = self.proc.try_lock_for(QUERY_LOCK_BUDGET).ok_or_else(busy)?;
        let result = match guard.as_ref().map(|p| p.port) {
            Some(port) => self.call(port, &[text.to_string()], self.query_limit),
            None => Err(busy()),
        };
        let restart = match &result {
            Ok(_) => {
                self.late_in_a_row.store(0, Ordering::SeqCst);
                false
            }
            Err(e) => {
                !e.params.contains_key("late")
                    || self.late_in_a_row.fetch_add(1, Ordering::SeqCst) + 1 >= LATE_QUERIES_BEFORE_RESTART
            }
        };
        if restart {
            self.late_in_a_row.store(0, Ordering::SeqCst);
            *guard = None;
            drop(guard);
            self.revive();
        }
        result?.pop().ok_or_else(busy)
    }
    fn embed_docs(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(vec![]);
        }
        let mut guard = self.proc.lock();
        for attempt in 0..2 {
            if guard.is_none() {
                *guard = Some(spawn(&self.worker, &self.model, &self.agent)?);
            }
            let port = guard.as_ref().map(|p| p.port).unwrap_or(0);
            match self.call(port, texts, BATCH_TIMEOUT) {
                Ok(v) => return Ok(v),
                Err(e) => {
                    tracing::warn!(attempt, error = ?e.code, "embedder worker call failed");
                    *guard = None;
                    if attempt == 1 {
                        return Err(e);
                    }
                }
            }
        }
        Err(AppError::new(ErrorCode::EmbedFailed))
    }
}

#[cfg(all(test, unix))]
mod tests {
    static WORKERS: super::Mutex<()> = super::Mutex::new(());

    #[test]
    fn stopping_ends_live_workers_and_refuses_new_ones() {
        let _one = WORKERS.lock();
        let sleeper = || super::start_worker(lowk_platform::process::command("sleep").arg("30"));
        let live = sleeper().unwrap();
        super::stop_workers();
        assert!(live.lock().try_wait().unwrap().is_some());
        assert!(sleeper().is_err());
        super::allow_workers();
        let again = super::Proc {
            child: sleeper().unwrap(),
            port: 0,
        };
        let child = again.child.clone();
        drop(again);
        assert!(child.lock().try_wait().unwrap().is_some());
    }

    #[cfg(unix)]
    #[test]
    fn worker_killed_by_illegal_instruction_names_the_cpu() {
        let st = lowk_platform::process::command("sh")
            .args(["-c", "kill -ILL $$"])
            .status()
            .unwrap();
        assert_eq!(super::worker_exit_error(&st, "x").code, ErrorCode::CpuUnsupported);
        let ok = lowk_platform::process::command("sh")
            .args(["-c", "exit 3"])
            .status()
            .unwrap();
        assert_eq!(super::worker_exit_error(&ok, "").code, ErrorCode::EmbedFailed);
    }

    use super::*;

    #[test]
    fn missing_worker_is_embedder_missing() {
        let _one = WORKERS.lock();
        let e = LocalEmbedder::new(PathBuf::from("/nonexistent/worker"), PathBuf::from("m"), 2);
        assert_eq!(
            e.embed_docs(&["a".into()]).unwrap_err().code,
            ErrorCode::EmbedderMissing
        );
    }

    #[test]
    fn a_query_does_not_wait_behind_a_running_batch() {
        let e = LocalEmbedder::new(PathBuf::from("x"), PathBuf::from("m"), 2);
        let batch = e.proc.lock();
        let t0 = Instant::now();
        let r = std::thread::scope(|s| s.spawn(|| e.embed_query("q")).join().unwrap());
        assert_eq!(r.unwrap_err().code, ErrorCode::EmbedFailed);
        assert!(t0.elapsed() < Duration::from_secs(3));
        drop(batch);
    }

    #[cfg(unix)]
    #[test]
    fn a_query_that_finds_the_worker_dead_restarts_it_without_waiting() {
        use std::os::unix::fs::PermissionsExt;
        let _one = WORKERS.lock();
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("worker");
        let started = dir.path().join("started");
        std::fs::write(&script, format!("#!/bin/sh\ntouch {}\n", started.display())).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let e = LocalEmbedder::new(script, PathBuf::from("m"), 2);
        assert_eq!(e.embed_query("q").unwrap_err().code, ErrorCode::EmbedFailed);
        let t0 = Instant::now();
        while !started.exists() {
            assert!(t0.elapsed() < Duration::from_secs(10), "worker never restarted");
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(e.proc.lock());
    }

    #[cfg(unix)]
    #[test]
    fn a_hung_worker_does_not_hold_a_query() {
        let _one = WORKERS.lock();
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = silent.local_addr().unwrap().port();
        let e = std::sync::Arc::new(LocalEmbedder::new(PathBuf::from("/nonexistent"), "m".into(), 2));
        let child = start_worker(lowk_platform::process::command("sleep").arg("60")).unwrap();
        *e.proc.lock() = Some(Proc { child, port });
        let (tx, rx) = std::sync::mpsc::channel();
        let q = e.clone();
        std::thread::spawn(move || tx.send(q.embed_query("q").map_err(|x| x.code)));
        let got = rx
            .recv_timeout(Duration::from_secs(20))
            .expect("query still waiting");
        assert_eq!(got.unwrap_err(), ErrorCode::EmbedFailed);
    }

    fn serve(l: std::net::TcpListener, seen: std::sync::mpsc::Sender<String>) {
        use std::io::{Read, Write};
        std::thread::spawn(move || {
            for s in l.incoming() {
                let (mut s, seen) = (s.unwrap(), seen.clone());
                std::thread::spawn(move || {
                    let mut req = Vec::new();
                    let mut b = [0u8; 4096];
                    loop {
                        let n = s.read(&mut b).unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        req.extend_from_slice(&b[..n]);
                        let text = String::from_utf8_lossy(&req).into_owned();
                        let health = text.starts_with("GET /health") && text.ends_with("\r\n\r\n");
                        if !health && !text.ends_with('}') {
                            continue;
                        }
                        req.clear();
                        let slow = text.contains("slow");
                        if slow {
                            std::thread::sleep(Duration::from_millis(900));
                        }
                        if !health {
                            let _ = seen.send(text);
                        }
                        let v = if slow { "[1,0]" } else { "[0,1]" };
                        let body = format!(r#"{{"data":[{{"index":0,"embedding":{v}}}]}}"#);
                        let _ = write!(
                            s,
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        );
                    }
                });
            }
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_slow_worker_is_killed_only_after_three_late_answers_in_a_row() {
        let _one = WORKERS.lock();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        serve(l, std::sync::mpsc::channel().0);
        let mut e = LocalEmbedder::new(PathBuf::from("/nonexistent"), "m".into(), 2);
        e.query_limit = Duration::from_millis(300);
        let child = start_worker(lowk_platform::process::command("sleep").arg("60")).unwrap();
        *e.proc.lock() = Some(Proc {
            child: child.clone(),
            port,
        });
        let alive = || child.lock().try_wait().unwrap().is_none();
        for round in 0..2 {
            for _ in 0..2 {
                assert!(e.embed_query("slow").is_err());
                assert!(alive(), "round {round}");
                std::thread::sleep(Duration::from_millis(100));
                assert_eq!(
                    e.embed_query("next").unwrap(),
                    vec![0.0, 1.0],
                    "the late answer to the earlier query is not this one"
                );
                assert!(e.embed_query("slow").is_err());
                assert!(alive());
                assert_eq!(e.embed_query("next").unwrap(), vec![0.0, 1.0]);
            }
        }
        for _ in 0..2 {
            assert!(e.embed_query("slow").is_err());
            assert!(alive());
        }
        assert!(e.embed_query("slow").is_err());
        assert!(!alive());

        let refused = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let child = start_worker(lowk_platform::process::command("sleep").arg("60")).unwrap();
        *e.proc.lock() = Some(Proc {
            child: child.clone(),
            port: refused,
        });
        assert!(e.embed_query("next").is_err());
        assert!(
            child.lock().try_wait().unwrap().is_some(),
            "any other error restarts at once"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_restarted_worker_is_warmed_before_anyone_asks() {
        use std::os::unix::fs::PermissionsExt;
        let _one = WORKERS.lock();
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("worker");
        let args = dir.path().join("args");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho \"$@\" > {0}.new\nmv {0}.new {0}\nexec sleep 30\n",
                args.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let e = LocalEmbedder::new(script, PathBuf::from("m"), 2);
        assert!(e.embed_query("q").is_err());
        let t0 = Instant::now();
        while !args.exists() {
            assert!(t0.elapsed() < Duration::from_secs(10), "worker never restarted");
            std::thread::sleep(Duration::from_millis(20));
        }
        let line = std::fs::read_to_string(&args).unwrap();
        let port = line
            .split_whitespace()
            .skip_while(|a| *a != "--port")
            .nth(1)
            .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        serve(
            std::net::TcpListener::bind(format!("127.0.0.1:{port}")).unwrap(),
            tx,
        );
        let warmed = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("no warm-up request");
        assert!(warmed.contains("warm up"));
        drop(e.proc.lock());
    }

    #[test]
    fn a_query_without_a_worker_fails_at_once() {
        let _one = WORKERS.lock();
        let e = LocalEmbedder::new(PathBuf::from("/nonexistent/worker"), PathBuf::from("m"), 2);
        assert_eq!(e.embed_query("q").unwrap_err().code, ErrorCode::EmbedFailed);
    }

    #[test]
    fn worker_that_exits_is_a_clean_error() {
        let _one = WORKERS.lock();
        let e = LocalEmbedder::new(PathBuf::from("/usr/bin/false"), PathBuf::from("m"), 2);
        assert_eq!(
            e.embed_docs(&["a".into()]).unwrap_err().code,
            ErrorCode::EmbedFailed
        );
    }

    #[test]
    fn parses_openai_style_vectors() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut req = Vec::new();
            let mut b = [0u8; 4096];
            loop {
                let n = s.read(&mut b).unwrap_or(0);
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&b[..n]);
                let text = String::from_utf8_lossy(&req);
                if let Some(end) = text.find("\r\n\r\n") {
                    let len = text[..end]
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    if req.len() >= end + 4 + len {
                        break;
                    }
                }
            }
            let body = r#"{"data":[{"index":1,"embedding":[0,1,5]},{"index":0,"embedding":[1,0,5]}]}"#;
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        });
        let e = LocalEmbedder::new(PathBuf::from("x"), PathBuf::from("m"), 2);
        let v = e.call(port, &["a".into(), "b".into()], BATCH_TIMEOUT).unwrap();
        assert_eq!(v, vec![vec![1.0, 0.0], vec![0.0, 1.0]]);
    }
}

#[cfg(test)]
mod net_tests {
    use super::*;

    #[test]
    #[ignore = "needs network, downloads 310 MB"]
    fn downloads_embeddinggemma_over_https() {
        let st = ModelStore::new(std::env::temp_dir().join(format!("lowk-gemma-net-{}", std::process::id())));
        let specs = gemma_assets();
        st.install("e", &specs, &AtomicBool::new(false), &mut |_, _, _, _| {})
            .unwrap();
        assert!(st.verify("e", &specs));
        let _ = std::fs::remove_dir_all(st.root());
    }
}
