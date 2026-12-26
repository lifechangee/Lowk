use lowk_types::{AppError, ErrorCode};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime, UtcOffset};

pub(crate) fn err(code: ErrorCode, detail: impl Into<String>) -> AppError {
    AppError::new(code).with_detail(detail)
}

pub(crate) fn hash_bytes(b: &[u8]) -> String {
    blake3::hash(b).to_hex().to_string()
}

pub fn atomic_write(path: &Path, data: &[u8]) -> lowk_types::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| err(ErrorCode::InvalidArgument, "path has no parent"))?;
    fs::create_dir_all(dir)?;
    write_in_place(path, data)
}

pub(crate) fn write_in_place(path: &Path, data: &[u8]) -> lowk_types::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| err(ErrorCode::InvalidArgument, "path has no parent"))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.{}.tmp", lowk_types::Ulid::new()));
    let res = (|| -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        retry_io(|| fs::rename(&tmp, path), windows_file_in_use, IN_USE_BACKOFF)
    })();
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

pub(crate) fn rename_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    retry_io(|| fs::rename(from, to), windows_file_in_use, IN_USE_BACKOFF * 4)
}

const IN_USE_RETRIES: u32 = 5;
const IN_USE_BACKOFF: std::time::Duration = std::time::Duration::from_millis(10);

fn windows_file_in_use(e: &std::io::Error) -> bool {
    cfg!(windows) && (e.kind() == std::io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(32))
}

pub(crate) fn read_in_use(path: &Path) -> std::io::Result<Vec<u8>> {
    retry_io(|| fs::read(path), windows_file_in_use, IN_USE_BACKOFF)
}

fn retry_io<T>(
    op: impl Fn() -> std::io::Result<T>,
    retryable: impl Fn(&std::io::Error) -> bool,
    backoff: std::time::Duration,
) -> std::io::Result<T> {
    let mut attempt = 0;
    loop {
        match op() {
            Err(e) if attempt < IN_USE_RETRIES && retryable(&e) => {
                attempt += 1;
                std::thread::sleep(backoff * attempt);
            }
            done => return done,
        }
    }
}

const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
    "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

pub fn sanitize_name(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    out = out.trim_matches(|c: char| c == '.' || c == ' ').to_string();
    if out.chars().count() > 120 {
        out = out.chars().take(120).collect::<String>().trim_end().to_string();
    }
    let stem = out.split('.').next().unwrap_or("").to_ascii_uppercase();
    if out.is_empty() {
        out = "Untitled".into();
    } else if RESERVED.contains(&stem.as_str()) {
        out.push('_');
    }
    out
}

pub(crate) fn unique_path(dir: &Path, base: &str, ext: &str) -> PathBuf {
    let mk = |n: u32| {
        let name = if n == 1 {
            base.to_string()
        } else {
            format!("{base} ({n})")
        };
        if ext.is_empty() {
            dir.join(name)
        } else {
            dir.join(format!("{name}.{ext}"))
        }
    };
    (1..).map(mk).find(|p| !p.exists()).expect("unbounded range")
}

pub(crate) fn rel_string(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .unwrap_or(p)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

pub(crate) fn parse_rfc3339(s: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(s, &Rfc3339).ok()
}

pub(crate) fn fmt_rfc3339(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap_or_default()
}

pub fn now_in_offset_of(like: &str) -> String {
    let off = parse_rfc3339(like).map(|t| t.offset()).unwrap_or(UtcOffset::UTC);
    fmt_rfc3339(OffsetDateTime::now_utc().to_offset(off))
}

pub(crate) fn add_secs(t: &str, secs: u64) -> String {
    match parse_rfc3339(t) {
        Some(d) => fmt_rfc3339(d + Duration::seconds(secs as i64)),
        None => t.to_string(),
    }
}

pub(crate) fn diff_secs(a: &str, b: &str) -> Option<u64> {
    let (a, b) = (parse_rfc3339(a)?, parse_rfc3339(b)?);
    u64::try_from((b - a).whole_seconds()).ok()
}

pub(crate) fn file_stamp(started: &str, offset_secs: i32) -> String {
    let Some(t) = parse_rfc3339(started) else {
        return "0000-00-00 0000".into();
    };
    let Ok(offset) = UtcOffset::from_whole_seconds(offset_secs) else {
        return "0000-00-00 0000".into();
    };
    let format = time::format_description::parse_borrowed::<2>("[year]-[month]-[day] [hour][minute]")
        .expect("valid filename timestamp format");
    t.to_offset(offset)
        .format(&format)
        .unwrap_or_else(|_| "0000-00-00 0000".into())
}

pub(crate) fn file_stamp_existing(started: &str, offset_secs: i32) -> String {
    file_stamp(started, offset_secs)
}

#[cfg(test)]
mod tests {
    use super::{file_stamp, file_stamp_existing, retry_io, IN_USE_RETRIES};
    use std::cell::Cell;
    use std::io::{Error, ErrorKind};
    use std::time::Duration;

    #[test]
    fn filename_stamp_uses_fixed_local_offset() {
        assert_eq!(file_stamp("2026-11-04T13:05:00Z", 3 * 60 * 60), "2026-11-04 1605");
        assert_eq!(
            file_stamp_existing("2026-11-04T17:18:00Z", 3 * 60 * 60),
            "2026-11-04 2018"
        );
    }

    #[test]
    fn an_operation_is_retried_while_the_error_is_transient_and_then_gives_up() {
        let calls = Cell::new(0);
        let flaky = || {
            calls.set(calls.get() + 1);
            if calls.get() < 3 {
                Err(Error::from(ErrorKind::PermissionDenied))
            } else {
                Ok(7)
            }
        };
        let retry = |e: &Error| e.kind() == ErrorKind::PermissionDenied;
        assert_eq!(retry_io(flaky, retry, Duration::ZERO).unwrap(), 7);
        assert_eq!(calls.get(), 3);

        calls.set(0);
        let always = || -> std::io::Result<()> {
            calls.set(calls.get() + 1);
            Err(Error::from(ErrorKind::PermissionDenied))
        };
        assert!(retry_io(always, retry, Duration::ZERO).is_err());
        assert_eq!(calls.get(), IN_USE_RETRIES + 1);

        calls.set(0);
        assert!(retry_io(always, |_| false, Duration::ZERO).is_err());
        assert_eq!(calls.get(), 1);
    }
}
