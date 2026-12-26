mod actions;
mod area;
pub mod audio_selfcheck;
mod boot;
mod callstore;
mod capture;
mod combo;
mod commands;
pub mod datadir;
mod diagnostics;
mod emitter;
mod engines;
mod follow_code;
mod indicator;
mod log_clean;
mod log_table;
pub mod m2;
mod mainthread;
#[cfg(any(debug_assertions, feature = "qa"))]
mod probe;
#[cfg(feature = "qa")]
mod qa;
mod sigterm;
pub mod soak;
mod state;
mod stuck;
#[cfg(any(windows, target_os = "macos"))]
mod tray;
pub mod updater;
mod visibility;
mod windows;

#[cfg(all(feature = "qa", not(debug_assertions)))]
compile_error!("the `qa` feature is for debug QA builds only; it must not be enabled in release builds");

use tauri::{Manager, RunEvent};

pub fn specta_builder() -> tauri_specta::Builder<tauri::Wry> {
    let mut types = specta::Types::default();
    lowk_types::register_types(&mut types);
    tauri_specta::Builder::<tauri::Wry>::new()
        .commands(commands::all_commands!())
        .types(&types)
        .dangerously_cast_bigints_to_number()
}

pub fn about_licenses() -> &'static str {
    commands::settings::THIRD_PARTY
}

pub fn export_bindings(path: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    specta_builder().export(specta_typescript::Typescript::default(), path)?;
    Ok(())
}

fn write_record(out: &mut impl std::io::Write, record: &[u8]) -> std::io::Result<()> {
    let body = record.strip_suffix(b"\n").unwrap_or(record);
    let mut line = body.split(|&b| b == b'\n').collect::<Vec<_>>().join(&b"\\n"[..]);
    line.push(b'\n');
    out.write_all(&line)
}

struct Tee;
static LOG: std::sync::OnceLock<Option<std::sync::Mutex<std::fs::File>>> = std::sync::OnceLock::new();
fn log() -> Option<std::sync::MutexGuard<'static, std::fs::File>> {
    LOG.get()?.as_ref().and_then(|m| m.lock().ok())
}
impl std::io::Write for Tee {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if let Some(mut f) = log() {
            let _ = write_record(&mut *f, b);
        }
        let _ = std::io::stderr().write_all(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if let Some(mut f) = log() {
            let _ = f.flush();
        }
        std::io::stderr().flush()
    }
}

pub(crate) fn log_raw(text: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(mut f) = log() {
        f.write_all(text.as_bytes())?;
        f.flush()?;
    }
    Ok(())
}

fn log_file() -> Option<std::fs::File> {
    let l = lowk_platform::dirs::layout()?;
    std::fs::create_dir_all(l.logs()).ok()?;
    let path = l.log_file();
    let big = std::fs::metadata(&path).is_ok_and(|m| m.len() > 2_000_000);
    if big {
        let _ = std::fs::rename(&path, l.prev_log_file());
    }
    let mut o = std::fs::OpenOptions::new();
    o.create(true).append(true);
    o.open(path).ok()
}

struct LocalTime;

static START_OFFSET: std::sync::OnceLock<time::UtcOffset> = std::sync::OnceLock::new();

fn local_stamp(now: time::OffsetDateTime) -> String {
    use time::format_description::{parse_borrowed, BorrowedFormatItem};
    static FMT: std::sync::OnceLock<Vec<BorrowedFormatItem<'static>>> = std::sync::OnceLock::new();
    let fmt = FMT.get_or_init(|| {
        parse_borrowed::<2>("[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3][offset_hour sign:mandatory]:[offset_minute]")
            .unwrap_or_default()
    });
    let offset = time::UtcOffset::local_offset_at(now)
        .ok()
        .or_else(|| START_OFFSET.get().copied())
        .unwrap_or(time::UtcOffset::UTC);
    now.to_offset(offset)
        .format(fmt)
        .unwrap_or_else(|_| now.to_string())
}

impl tracing_subscriber::fmt::time::FormatTime for LocalTime {
    fn format_time(&self, w: &mut tracing_subscriber::fmt::format::Writer<'_>) -> std::fmt::Result {
        w.write_str(&local_stamp(time::OffsetDateTime::now_utc()))
    }
}

fn capture_local_offset() {
    if let Ok(o) = time::UtcOffset::current_local_offset() {
        let _ = START_OFFSET.set(o);
        lowk_types::clock::set_local_offset_secs(o.whole_seconds());
    }
}

fn init_tracing() {
    use tracing_subscriber::EnvFilter;
    capture_local_offset();
    let _ = LOG.set(log_file().map(std::sync::Mutex::new));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with_ansi(false)
        .with_timer(LocalTime)
        .with_writer(|| Tee)
        .try_init();
}

pub fn run() {
    commands::settings::wait_for_the_old_process();
    capture_local_offset();
    datadir::startup();
    init_tracing();
    datadir::log_startup();
    diagnostics::install_panic_hook();
    let builder = specta_builder();
    let mut tb = tauri::Builder::default().device_event_filter(tauri::DeviceEventFilter::Always);
    #[cfg(feature = "qa")]
    let single = std::env::var_os("LOWK_QA_MULTI").is_none();
    #[cfg(not(feature = "qa"))]
    let single = true;
    if single {
        tb = tb.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            windows::open_main(app);
        }));
    }
    let context = tauri::generate_context!();
    let update_key_ok = updater::configured_pubkey(context.config()).is_some_and(|k| updater::key_usable(&k));
    if update_key_ok {
        tb = tb.plugin(tauri_plugin_updater::Builder::new().build());
    }
    let app = tb
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(combo::on_shortcut)
                .build(),
        )
        .invoke_handler(builder.invoke_handler())
        .setup(move |app| {
            builder.mount_events(app);
            let ups = std::sync::Arc::new(updater::Updates::new(update_key_ok));
            app.manage(ups.clone());
            boot::setup(app)?;
            if let Some(st) = app.try_state::<state::Shared>() {
                app.manage(st.session.clone());
                updater::spawn(st.inner().clone(), ups);
            }
            Ok(())
        })
        .on_window_event(windows::on_window_event)
        .build(context)
        .expect("error while building Lowk");

    app.run(|handle, event| match event {
        RunEvent::ExitRequested { api, code, .. } if code.is_none() => api.prevent_exit(),
        RunEvent::Exit => sigterm::on_exit(handle),
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => windows::open_main(handle),
        _ => {}
    });
}

#[cfg(test)]
mod log_time_tests {
    use super::*;

    #[test]
    fn stamp_has_milliseconds_and_an_explicit_offset() {
        let s =
            local_stamp(time::OffsetDateTime::from_unix_timestamp_nanos(1_792_959_915_898_000_000).unwrap());
        let re_ok = s.len() == 29
            && s.as_bytes()[10] == b'T'
            && s.as_bytes()[19] == b'.'
            && (s.as_bytes()[23] == b'+' || s.as_bytes()[23] == b'-')
            && s.as_bytes()[26] == b':';
        assert!(re_ok, "{s}");
        assert!(!s.ends_with('Z'), "{s}");
        assert_eq!(&s[20..23], "898");
    }

    #[test]
    fn a_fixed_offset_shifts_the_clock_and_prints_it() {
        let now = time::OffsetDateTime::from_unix_timestamp_nanos(1_792_959_915_898_000_000).unwrap();
        let off = time::UtcOffset::from_hms(3, 0, 0).unwrap();
        let fmt = time::format_description::parse_borrowed::<2>(
            "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3][offset_hour sign:mandatory]:[offset_minute]",
        )
        .unwrap();
        assert_eq!(
            now.to_offset(off).format(&fmt).unwrap(),
            "2026-10-25T23:25:15.898+03:00"
        );
    }
}

#[cfg(test)]
mod record_tests {
    #[test]
    fn a_test_never_opens_the_log_file() {
        crate::log_raw("probe").unwrap();
        assert!(crate::LOG.get().is_none());
    }

    #[test]
    fn a_newline_in_a_value_or_a_panic_message_starts_no_new_line() {
        #[derive(Clone, Default)]
        struct File(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for File {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                super::write_record(&mut *self.0.lock().unwrap(), b)?;
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let forged = "a\nbacktrace:\n  1: Petrov::secret\n\
                      2026-12-25T10:00:00.000+03:00  INFO lowk_app_lib: document not imported file=Petrov\n\
                      PANIC in thread 'Petrov' at src/petrov/src/lib.rs:1:1: x";
        let file = File::default();
        let writer = file.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_timer(crate::LocalTime)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(file = %forged, "document not imported");
        });
        let written = String::from_utf8(file.0.lock().unwrap().clone()).unwrap();
        assert_eq!(written.lines().count(), 1, "{written}");
        let panic =
            crate::diagnostics::panic_report("w", forged, "crates/lowk-app/src/x.rs:1:2", "   0: a::b");
        assert_eq!(panic.lines().count(), 3, "{panic}");
        let out = crate::log_clean::clean_log(&(written + &panic));
        assert!(!out.to_lowercase().contains("petrov"), "{out}");
        assert!(out.contains("backtrace:\n   0: a::b\n"), "{out}");
    }
}
