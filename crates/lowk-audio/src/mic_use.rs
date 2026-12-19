use lowk_types::Target;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcRow {
    pub pid: u32,
    pub parent: Option<u32>,
    pub keys: Vec<String>,
    pub holds_input: bool,
}

fn within(rows: &[ProcRow], pid: u32, ancestor: u32) -> bool {
    let mut cur = pid;
    for _ in 0..32 {
        if cur == ancestor {
            return true;
        }
        match rows.iter().find(|r| r.pid == cur).and_then(|r| r.parent) {
            Some(p) if p != cur && p > 0 => cur = p,
            _ => return false,
        }
    }
    false
}

fn spec_matches(row: &ProcRow, spec: &str) -> bool {
    if let Ok(pid) = spec.parse::<u32>() {
        return row.pid == pid;
    }
    let want = spec.to_lowercase();
    row.keys.iter().any(|k| {
        let k = k.to_lowercase();
        !k.is_empty()
            && (k == want || k.starts_with(&format!("{want}.")) || k.trim_end_matches(".exe") == want)
    })
}

pub fn app_holds_input(rows: &[ProcRow], spec: &str, own_pid: u32) -> bool {
    let candidates: Vec<&ProcRow> = rows.iter().filter(|r| !within(rows, r.pid, own_pid)).collect();
    let seeds: Vec<u32> = candidates
        .iter()
        .filter(|r| spec_matches(r, spec))
        .map(|r| r.pid)
        .collect();
    candidates
        .iter()
        .any(|r| r.holds_input && seeds.iter().any(|s| within(rows, r.pid, *s)))
}

#[derive(Clone, Debug)]
pub struct Debounce {
    on_after_ms: u64,
    off_after_ms: u64,
    current: bool,
    since: Option<u64>,
}

impl Debounce {
    pub fn new(initial: bool, on_after_ms: u64, off_after_ms: u64) -> Self {
        Self {
            on_after_ms,
            off_after_ms,
            current: initial,
            since: None,
        }
    }
    pub fn current(&self) -> bool {
        self.current
    }
    pub fn update(&mut self, now_ms: u64, raw: bool) -> Option<bool> {
        if raw == self.current {
            self.since = None;
            return None;
        }
        let since = *self.since.get_or_insert(now_ms);
        let need = if raw { self.on_after_ms } else { self.off_after_ms };
        if now_ms.saturating_sub(since) >= need {
            self.current = raw;
            self.since = None;
            return Some(raw);
        }
        None
    }
}

pub trait MicUseProbe: Send + Sync {
    fn supported(&self) -> bool;
    fn app_holds_input(&self, target: &Target) -> Option<bool>;
}

pub struct NoMicUseProbe;
impl MicUseProbe for NoMicUseProbe {
    fn supported(&self) -> bool {
        false
    }
    fn app_holds_input(&self, _t: &Target) -> Option<bool> {
        None
    }
}

pub fn default_probe() -> Arc<dyn MicUseProbe> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(MacProbe)
    }
    #[cfg(windows)]
    {
        Arc::new(WinProbe)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        Arc::new(NoMicUseProbe)
    }
}

#[derive(Clone, Default)]
pub struct FakeMicUseProbe(Arc<std::sync::Mutex<Option<bool>>>);
impl FakeMicUseProbe {
    pub fn new(held: bool) -> Self {
        Self(Arc::new(std::sync::Mutex::new(Some(held))))
    }
    pub fn set(&self, held: Option<bool>) {
        *self.0.lock().unwrap() = held;
    }
}
impl MicUseProbe for FakeMicUseProbe {
    fn supported(&self) -> bool {
        true
    }
    fn app_holds_input(&self, _t: &Target) -> Option<bool> {
        *self.0.lock().unwrap()
    }
}

#[cfg(target_os = "macos")]
struct MacProbe;
#[cfg(target_os = "macos")]
impl MicUseProbe for MacProbe {
    fn supported(&self) -> bool {
        true
    }
    fn app_holds_input(&self, target: &Target) -> Option<bool> {
        let Target::App(spec) = target else { return None };
        let groups = crate::mac::procs::groups().ok()?;
        let mut rows = vec![];
        for g in &groups {
            for m in &g.members {
                let mut keys = vec![g.bundle_id.clone(), g.name.clone(), g.key.clone(), m.path.clone()];
                keys.push(m.bundle_id.clone());
                rows.push(ProcRow {
                    pid: m.pid.max(0) as u32,
                    parent: Some(crate::mac::procs::parent_pid(m.pid))
                        .filter(|p| *p > 1)
                        .map(|p| p as u32),
                    keys,
                    holds_input: m.running_input,
                });
            }
        }
        Some(app_holds_input(&rows, spec, std::process::id()))
    }
}

#[cfg(windows)]
struct WinProbe;
#[cfg(windows)]
impl MicUseProbe for WinProbe {
    fn supported(&self) -> bool {
        true
    }
    fn app_holds_input(&self, target: &Target) -> Option<bool> {
        let Target::App(spec) = target else { return None };
        crate::win::capture_session_rows().map(|rows| app_holds_input(&rows, spec, std::process::id()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pid: u32, parent: Option<u32>, keys: &[&str], holds: bool) -> ProcRow {
        ProcRow {
            pid,
            parent,
            keys: keys.iter().map(|k| k.to_string()).collect(),
            holds_input: holds,
        }
    }

    const OWN: u32 = 900;

    #[test]
    fn main_process_of_the_selected_app_holding_input_counts() {
        let rows = [
            row(10, Some(1), &["us.zoom.xos"], true),
            row(20, Some(1), &["com.other"], false),
        ];
        assert!(app_holds_input(&rows, "us.zoom.xos", OWN));
        assert!(!app_holds_input(&rows, "com.other", OWN));
    }

    #[test]
    fn helper_processes_of_the_app_count() {
        let rows = [
            row(10, Some(1), &["com.google.Chrome"], false),
            row(11, Some(10), &["com.google.Chrome.helper"], true),
        ];
        assert!(app_holds_input(&rows, "com.google.Chrome", OWN));
        let rows = [row(11, None, &["com.google.Chrome.helper.Renderer"], true)];
        assert!(app_holds_input(&rows, "com.google.Chrome", OWN));
    }

    #[test]
    fn process_tree_of_a_windows_exe_counts_and_other_apps_do_not() {
        let rows = [
            row(100, Some(4), &["c:\\apps\\tolk.exe", "tolk.exe"], false),
            row(101, Some(100), &["c:\\apps\\tolk.exe", "tolk.exe"], false),
            row(102, Some(101), &["audiohost.exe"], true),
            row(200, Some(4), &["chrome.exe"], true),
        ];
        assert!(app_holds_input(&rows, "c:\\apps\\tolk.exe", OWN));
        assert!(app_holds_input(&rows, "Tolk", OWN));
        assert!(app_holds_input(&rows, "100", OWN), "a pid spec selects its tree");
        let other_only = [rows[0].clone(), rows[3].clone()];
        assert!(!app_holds_input(&other_only, "tolk.exe", OWN));
    }

    #[test]
    fn lowks_own_process_and_children_are_excluded() {
        let rows = [
            row(OWN, Some(1), &["app.lowk"], true),
            row(901, Some(OWN), &["app.lowk.webview"], true),
            row(10, Some(1), &["us.zoom.xos"], false),
        ];
        assert!(!app_holds_input(&rows, "us.zoom.xos", OWN));
        assert!(
            !app_holds_input(&rows, "app.lowk", OWN),
            "selecting Lowk itself never counts"
        );
        let rows = [
            row(OWN, Some(1), &["app.lowk"], false),
            row(5, Some(OWN), &["x"], true),
        ];
        assert!(!app_holds_input(&rows, "x", OWN));
    }

    #[test]
    fn unknown_app_and_pid_cycles_are_safe() {
        assert!(!app_holds_input(&[], "x", OWN));
        let rows = [row(1, Some(2), &["a"], true), row(2, Some(1), &["b"], true)];
        assert!(!app_holds_input(&rows, "zzz", OWN));
        assert!(app_holds_input(&rows, "a", OWN));
    }

    #[test]
    fn hysteresis_on_after_1s_off_after_3s() {
        let mut d = Debounce::new(false, 1000, 3000);
        assert_eq!(d.update(0, true), None);
        assert_eq!(d.update(900, true), None);
        assert_eq!(d.update(1000, true), Some(true), "held for 1 s: on");
        assert_eq!(d.update(2000, true), None);
        assert_eq!(d.update(3000, false), None);
        assert_eq!(d.update(5000, false), None);
        assert_eq!(d.update(5500, true), None, "held again: the off timer resets");
        assert_eq!(d.update(6000, false), None);
        assert_eq!(d.update(8999, false), None);
        assert_eq!(d.update(9000, false), Some(false), "released for 3 s: off");
        assert_eq!(d.update(10_000, true), None);
        assert_eq!(d.update(10_500, false), None);
        assert_eq!(d.update(11_500, true), None);
        assert_eq!(d.update(12_499, true), None);
        assert!(!d.current());
    }
}
