use crate::state::Shared;
use crate::stuck::{AfterStuck, AFTER_STUCK_ENV, WAIT_ENV};
use lowk_types::*;
use tauri::State;

#[tauri::command]
#[specta::specta]
pub fn settings_get(st: State<'_, Shared>) -> Settings {
    st.settings.get()
}

#[tauri::command]
#[specta::specta]
pub fn settings_warning(st: State<'_, Shared>) -> bool {
    st.settings.load_warning().is_some()
}

#[tauri::command]
#[specta::specta]
pub fn settings_warning_dismiss(st: State<'_, Shared>) {
    st.settings.dismiss_warning();
}

#[tauri::command]
#[specta::specta]
pub fn template_defaults() -> Vec<Template> {
    default_templates()
}

#[tauri::command(async)]
#[specta::specta]
pub fn settings_patch(st: State<'_, Shared>, patch: SettingsPatch) -> Result<Settings> {
    let next = st.settings.patch(patch)?;
    apply_network(&next)?;
    Ok(next)
}

pub fn apply_network(s: &Settings) -> Result<()> {
    if lowk_platform::proxy::set_manual(&s.network.proxy) {
        Ok(())
    } else {
        Err(AppError::new(ErrorCode::InvalidArgument)
            .with_detail("proxy must look like http://<host>:<port> or socks5://<host>:<port>"))
    }
}

#[tauri::command]
#[specta::specta]
pub fn network_status() -> NetworkStatus {
    use lowk_platform::proxy::Source;
    match lowk_platform::proxy::describe_system() {
        Some((url, src)) => NetworkStatus {
            system_proxy: Some(url),
            system_source: match src {
                Source::Env => Some(ProxySource::Env),
                Source::Windows => Some(ProxySource::Windows),
                Source::Macos => Some(ProxySource::Macos),
                Source::Manual => None,
            },
        },
        None => NetworkStatus {
            system_proxy: None,
            system_source: None,
        },
    }
}

#[tauri::command(async)]
#[specta::specta]
pub async fn network_check(proxy: String) -> Result<NetworkCheck> {
    tauri::async_runtime::spawn_blocking(move || lowk_llm::net_check(&proxy, lowk_llm::NET_CHECK_URL))
        .await
        .map_err(|e| AppError::new(ErrorCode::Network).with_detail(e.to_string()))
}

#[tauri::command]
#[specta::specta]
pub fn locale_get() -> String {
    lowk_platform::locale::system()
}

const PROVIDERS: [&str; 3] = lowk_platform::purge::SECRET_PROVIDERS;

fn provider(p: &str) -> Result<&str> {
    PROVIDERS
        .iter()
        .copied()
        .find(|x| *x == p)
        .ok_or_else(|| AppError::new(ErrorCode::InvalidArgument).with_detail("unknown secret provider"))
}

#[tauri::command(async)]
#[specta::specta]
pub fn secret_set(st: State<'_, Shared>, provider_id: String, value: String) -> Result<()> {
    lowk_platform::secrets::set(provider(&provider_id)?, value.trim())?;
    if provider_id == "openrouter" {
        if let Some(svc) = st.m2.read().clone() {
            svc.spawn_provider_probe();
            st.spawn_ask_warmup(None);
            if st.settings.get().embedder.mode == EmbedderMode::Cloud {
                svc.apply_embedder();
            }
        }
    }
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn secret_status(provider_id: String) -> Result<bool> {
    Ok(lowk_platform::secrets::present(provider(&provider_id)?))
}

#[tauri::command(async)]
#[specta::specta]
pub fn secret_delete(provider_id: String) -> Result<()> {
    lowk_platform::secrets::delete(provider(&provider_id)?)
}

#[tauri::command]
#[specta::specta]
pub fn app_quit(st: State<'_, Shared>) {
    st.app.exit(0);
}

#[tauri::command]
#[specta::specta]
pub fn app_relaunch(st: State<'_, Shared>) {
    relaunch(&st.app);
}

const LEAVE_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);
const LAST_WORDS: std::time::Duration = std::time::Duration::from_secs(1);

#[tauri::command]
#[specta::specta]
pub fn stuck_restart(st: State<'_, Shared>) -> Result<()> {
    restart_stuck(&st)
}

pub fn restart_stuck(st: &Shared) -> Result<()> {
    let Some(stuck) = st.session.stuck() else {
        return Err(AppError::new(ErrorCode::InvalidArgument).with_detail("no stuck stop"));
    };
    let after = AfterStuck {
        call: st.session.state().call,
        partly: stuck.lost_lines || !st.session.all_heard(),
    };
    tracing::warn!(lost_lines = stuck.lost_lines, "restarting after a stuck stop");
    relaunch_with(&st.app, Some(&after.note()))?;
    leave_after(LEAVE_LIMIT, || {
        tracing::warn!("the old process did not exit in time, forcing it");
        within(LAST_WORDS, lowk_index::embedder::local::stop_workers);
        die()
    });
    Ok(())
}

fn within(limit: std::time::Duration, work: impl FnOnce() + Send + 'static) {
    let (done, over) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        work();
        let _ = done.send(());
    });
    let _ = over.recv_timeout(limit);
}

#[cfg(not(windows))]
fn die() -> ! {
    // SAFETY: `_exit` takes no pointers and does not return.
    unsafe { libc::_exit(0) }
}

#[cfg(windows)]
fn die() -> ! {
    use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    // OS: `ExitProcess` (behind `_exit`) runs DLL detach, which can hang https://learn.microsoft.com/windows/win32/api/processthreadsapi/nf-processthreadsapi-terminateprocess
    // SAFETY: the pseudo handle of the current process is always valid.
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    std::process::abort()
}

fn leave_after(limit: std::time::Duration, leave: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        std::thread::sleep(limit);
        leave();
    });
}

pub(crate) fn replacement(program: &std::path::Path, note: &str) -> std::process::Command {
    let mut new = lowk_platform::process::command(program);
    new.env(AFTER_STUCK_ENV, note)
        .env(WAIT_ENV, "1")
        .stdin(std::process::Stdio::piped());
    new
}

#[cfg(target_os = "macos")]
fn wait_then(pid: u32, program: &str, args: &[std::ffi::OsString]) -> std::process::Command {
    let mut shell = lowk_platform::process::command("/bin/sh");
    shell
        .arg("-c")
        .arg(format!(
            "while /bin/kill -0 {pid} 2>/dev/null; do sleep 0.1; done; {program} \"$@\""
        ))
        .arg("sh")
        .args(args);
    shell
}

#[cfg(target_os = "macos")]
fn open_args(bundle: &std::path::Path, note: Option<&str>) -> Vec<std::ffi::OsString> {
    let mut open: Vec<std::ffi::OsString> = vec![];
    #[cfg(feature = "qa")]
    for (k, v) in std::env::vars().filter(|(k, _)| k.starts_with("LOWK_")) {
        open.extend(["--env".into(), format!("{k}={v}").into()]);
    }
    if let Some(note) = note {
        open.extend(["--env".into(), format!("{AFTER_STUCK_ENV}={note}").into()]);
    }
    open.push(bundle.into());
    open
}

pub fn relaunch(app: &tauri::AppHandle) {
    if let Err(e) = relaunch_with(app, None) {
        tracing::error!(?e, "the new copy could not be started");
    }
}

fn relaunch_with(app: &tauri::AppHandle, note: Option<&str>) -> Result<()> {
    let failed = |e: std::io::Error| AppError::new(ErrorCode::Io).with_detail(e.to_string());
    let exe = std::env::current_exe().map_err(failed)?;
    #[cfg(target_os = "macos")]
    if let Some(bundle) = exe
        .ancestors()
        .nth(3)
        .filter(|p| p.extension().is_some_and(|e| e == "app"))
    {
        wait_then(std::process::id(), "/usr/bin/open -n", &open_args(bundle, note))
            .spawn()
            .map_err(failed)?;
        app.exit(0);
        return Ok(());
    }
    let Some(note) = note else {
        app.request_restart();
        return Ok(());
    };
    let mut new = replacement(&exe, note).spawn().map_err(failed)?;
    std::mem::forget(new.stdin.take());
    app.exit(0);
    Ok(())
}

#[cfg(any(windows, test))]
fn explorer_arg(p: &std::path::Path) -> String {
    let s = p.display().to_string().replace('/', "\\").replace('"', "");
    if p.is_dir() {
        format!("\"{s}\"")
    } else {
        format!("/select,\"{s}\"")
    }
}

pub(crate) fn reveal(p: &std::path::Path) -> Result<()> {
    if !p.exists() {
        return Err(AppError::new(ErrorCode::NotFound).with_detail(p.display().to_string()));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        lowk_platform::process::command("explorer.exe")
            .raw_arg(explorer_arg(p))
            .spawn()
            .map_err(|e| AppError::new(ErrorCode::Io).with_detail(e.to_string()))?;
    }
    #[cfg(target_os = "macos")]
    {
        let mut c = lowk_platform::process::command("/usr/bin/open");
        if p.is_dir() {
            c.arg(p);
        } else {
            c.arg("-R").arg(p);
        }
        c.spawn()
            .map_err(|e| AppError::new(ErrorCode::Io).with_detail(e.to_string()))?;
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let dir = if p.is_dir() { p } else { p.parent().unwrap_or(p) };
        let _ = lowk_platform::process::command("xdg-open").arg(dir).spawn();
    }
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn path_reveal(path: String) -> Result<()> {
    reveal(&crate::state::resolve_vault_path(&path)?)
}

#[tauri::command(async)]
#[specta::specta]
pub fn logs_reveal() -> Result<()> {
    let l = lowk_platform::dirs::layout().ok_or_else(|| AppError::new(ErrorCode::Io))?;
    let log = l.log_file();
    reveal(if log.exists() { &log } else { &l.data_root })
}

#[tauri::command(async)]
#[specta::specta]
pub fn data_dir_info() -> Result<crate::datadir::DataDirInfo> {
    crate::datadir::info()
}

#[tauri::command(async)]
#[specta::specta]
pub fn data_dir_move(path: Option<String>) -> Result<()> {
    crate::datadir::start_move(path)
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, specta::Type)]
pub struct AboutInfo {
    pub version: String,
    pub commit: String,
    pub build_date: String,
    pub license: String,
    pub source_url: String,
}

pub const SOURCE_URL: &str = "https://github.com/lifechangee/Lowk";

pub fn about_info() -> AboutInfo {
    AboutInfo {
        version: env!("CARGO_PKG_VERSION").into(),
        commit: env!("LOWK_GIT_COMMIT").into(),
        build_date: env!("LOWK_BUILD_DATE").into(),
        license: "AGPL-3.0-or-later".into(),
        source_url: SOURCE_URL.into(),
    }
}

#[tauri::command]
#[specta::specta]
pub fn app_about() -> AboutInfo {
    about_info()
}

pub const THIRD_PARTY: &str = include_str!("../../../../THIRD_PARTY.md");

#[tauri::command]
#[specta::specta]
pub fn licenses_text() -> String {
    THIRD_PARTY.to_string()
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, specta::Type)]
pub struct DiagnosticsSaved {
    pub path: String,
    pub bytes: u32,
}

#[tauri::command(async)]
#[specta::specta]
pub fn diagnostics_save(st: State<'_, Shared>, dest: String) -> Result<DiagnosticsSaved> {
    let mut path = crate::state::resolve_vault_path(&dest)?;
    if path.extension().is_none() {
        path.set_extension("zip");
    }
    let report = lowk_platform::hw::probe_report();
    let recommendation = lowk_platform::hw::recommend(&report);
    let settings = st.settings.get();
    let engines = st.engines.infos(&report, &settings.stt.cloud_vendor);
    let logs = lowk_platform::dirs::logs().unwrap_or_default();
    let read = |n: &str| match std::fs::read(logs.join(n)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        read => Some(read),
    };
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_default();
    let created = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let r = crate::diagnostics::Report {
        version: env!("CARGO_PKG_VERSION").into(),
        commit: env!("LOWK_GIT_COMMIT").into(),
        build_date: env!("LOWK_BUILD_DATE").into(),
        hw: HwProbe {
            report,
            recommendation,
        },
        engines: serde_json::to_value(&engines).unwrap_or_default(),
        settings: serde_json::to_value(&settings).unwrap_or_default(),
        log: read("lowk.log"),
        prev_log: read("lowk.prev.log"),
        home,
        secrets: lowk_platform::secrets::cached_values(),
        created,
    };
    let bytes = crate::diagnostics::write_zip(&path, &r)?;
    Ok(DiagnosticsSaved {
        path: path.display().to_string(),
        bytes: bytes.min(u64::from(u32::MAX)) as u32,
    })
}

#[tauri::command]
#[specta::specta]
pub fn main_open(st: State<'_, Shared>) {
    crate::windows::open_main(&st.app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_arg_quotes_cyrillic_and_spaces() {
        let d = std::env::temp_dir();
        assert_eq!(
            explorer_arg(&d),
            format!("\"{}\"", d.display().to_string().replace('/', "\\"))
        );
        let f = std::path::Path::new("C:/Users/Иван Петров/AppData/Roaming/Lowk/lowk.log");
        assert_eq!(
            explorer_arg(f),
            "/select,\"C:\\Users\\Иван Петров\\AppData\\Roaming\\Lowk\\lowk.log\""
        );
    }

    #[test]
    fn a_hung_clean_up_does_not_hold_the_forced_exit() {
        let (hold, held) = std::sync::mpsc::channel::<()>();
        let t0 = std::time::Instant::now();
        within(std::time::Duration::from_millis(100), move || {
            let _ = held.recv();
        });
        assert!(t0.elapsed() < std::time::Duration::from_secs(5));
        drop(hold);
    }

    #[test]
    fn about_info_is_complete() {
        let a = about_info();
        assert_eq!(a.version, env!("CARGO_PKG_VERSION"));
        assert!(
            !a.commit.is_empty() && !a.build_date.is_empty(),
            "build.rs falls back to `unknown`, never empty"
        );
        assert!(a.build_date == "unknown" || (a.build_date.len() == 10 && a.build_date.starts_with("20")));
        assert!(a.license.starts_with("AGPL-3.0"));
        assert!(a.source_url.starts_with("https://"));
        assert!(licenses_text().contains("Third-party components"));
    }

    #[test]
    fn reveal_of_a_missing_path_is_an_error() {
        assert!(reveal(std::path::Path::new("/definitely/not/here/lowk")).is_err());
    }
}

#[cfg(all(test, target_os = "macos"))]
mod relaunch_tests {
    #[test]
    fn the_new_copy_starts_only_after_the_old_process_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("O'Brien started");
        let mut old = lowk_platform::process::command("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let mut waiter = super::wait_then(old.id(), "/usr/bin/touch", &[marker.clone().into()])
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let early = marker.exists();
        old.kill().unwrap();
        old.wait().unwrap();
        waiter.wait().unwrap();
        assert!(!early, "started beside the old process");
        assert!(marker.exists(), "never started");
    }

    #[test]
    fn open_hands_the_note_to_the_new_copy() {
        let args = super::open_args(std::path::Path::new("/A/Lowk.app"), Some("abc,partly"));
        let tail: Vec<_> = args.iter().rev().take(3).rev().collect();
        assert_eq!(tail, ["--env", "LOWK_AFTER_STUCK=abc,partly", "/A/Lowk.app"]);
    }

    #[test]
    fn the_old_process_is_made_to_leave_only_after_the_limit() {
        let (tx, rx) = std::sync::mpsc::channel();
        let t0 = std::time::Instant::now();
        super::leave_after(std::time::Duration::from_millis(200), move || {
            let _ = tx.send(());
        });
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(t0.elapsed() >= std::time::Duration::from_millis(200));
    }
}
