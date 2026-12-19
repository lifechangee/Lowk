use std::ffi::OsStr;
use std::process::Command;

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const BELOW_NORMAL_PRIORITY: u32 = 0x0000_4000;

pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut c = Command::new(program);
    hide_window(&mut c);
    c
}

#[cfg(windows)]
pub fn background_command(program: impl AsRef<OsStr>) -> Command {
    use std::os::windows::process::CommandExt;
    let mut c = Command::new(program);
    c.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY);
    c
}

#[cfg(not(windows))]
pub fn background_command(program: impl AsRef<OsStr>) -> Command {
    Command::new(program)
}

pub fn hide_window(c: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

const STATUS_ILLEGAL_INSTRUCTION: u32 = 0xC000_001D;

pub fn classify_exit(code: Option<i32>, signal: Option<i32>) -> Option<lowk_types::ErrorCode> {
    if code.is_some_and(|c| c as u32 == STATUS_ILLEGAL_INSTRUCTION) || signal == Some(4) {
        Some(lowk_types::ErrorCode::CpuUnsupported)
    } else {
        None
    }
}

pub fn exit_cause(st: &std::process::ExitStatus) -> Option<lowk_types::ErrorCode> {
    #[cfg(unix)]
    let signal = {
        use std::os::unix::process::ExitStatusExt;
        st.signal()
    };
    #[cfg(not(unix))]
    let signal = None;
    classify_exit(st.code(), signal)
}

pub type StderrTail = std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<String>>>;

pub fn tail_stderr(stderr: impl std::io::Read + Send + 'static, keep: usize) -> StderrTail {
    use std::io::BufRead;
    let tail: StderrTail = Default::default();
    let t = tail.clone();
    std::thread::spawn(move || {
        for l in std::io::BufReader::new(stderr).lines().map_while(Result::ok) {
            let mut g = t.lock().unwrap_or_else(|p| p.into_inner());
            if g.len() >= keep {
                g.pop_front();
            }
            g.push_back(l);
        }
    });
    tail
}

pub fn tail_text(t: &StderrTail) -> String {
    t.lock()
        .unwrap_or_else(|p| p.into_inner())
        .iter()
        .cloned()
        .collect::<Vec<_>>()
        .join(" | ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn illegal_instruction_is_named() {
        use lowk_types::ErrorCode;
        assert_eq!(
            classify_exit(Some(0xC000_001Du32 as i32), None),
            Some(ErrorCode::CpuUnsupported)
        );
        assert_eq!(classify_exit(None, Some(4)), Some(ErrorCode::CpuUnsupported));
        assert_eq!(classify_exit(Some(3), None), None);
        assert_eq!(classify_exit(Some(0), None), None);
    }

    #[test]
    fn stderr_tail_keeps_the_last_lines() {
        let t = tail_stderr(std::io::Cursor::new(b"a\nb\nc\nd\n".to_vec()), 2);
        for _ in 0..100 {
            if tail_text(&t) == "c | d" {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(tail_text(&t), "c | d");
    }

    #[test]
    fn flag_values_match_win32() {
        assert_eq!(CREATE_NO_WINDOW, 0x0800_0000);
        assert_eq!(BELOW_NORMAL_PRIORITY, 0x4000);
    }

    #[cfg(unix)]
    #[test]
    fn runs_programs() {
        let o = command("echo").arg("hi").output().unwrap();
        assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "hi");
    }
}
