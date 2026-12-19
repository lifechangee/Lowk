use lowk_types::{PermKind, PermState, Result};
use std::sync::atomic::{AtomicU8, Ordering};

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
use mac as os;

#[cfg(windows)]
mod win;
#[cfg(windows)]
use win as os;

#[cfg(not(any(target_os = "macos", windows)))]
mod other;
#[cfg(not(any(target_os = "macos", windows)))]
use other as os;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemAudioProbe {
    Working,
    Failed,
    Silent,
    TapError,
}

static REASON: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

pub fn set_system_audio_reason(r: String) {
    if let Ok(mut g) = REASON.lock() {
        *g = r;
    }
}

pub fn system_audio_reason() -> String {
    REASON.lock().map(|g| g.clone()).unwrap_or_default()
}

static SYSTEM_AUDIO: AtomicU8 = AtomicU8::new(0);

type ChangeHook = Box<dyn Fn(PermKind, PermState) + Send + Sync>;
static HOOK: std::sync::OnceLock<ChangeHook> = std::sync::OnceLock::new();

pub fn set_change_hook(f: ChangeHook) {
    let _ = HOOK.set(f);
}

pub fn report_system_audio_probe(p: SystemAudioProbe) {
    let new = match p {
        SystemAudioProbe::Silent | SystemAudioProbe::TapError => 0,
        SystemAudioProbe::Working => 1,
        SystemAudioProbe::Failed => 2,
    };
    let old = SYSTEM_AUDIO.swap(new, Ordering::Relaxed);
    if old != new {
        if let Some(h) = HOOK.get() {
            h(PermKind::SystemAudio, system_audio_heuristic());
        }
    }
}

pub(crate) fn system_audio_heuristic() -> PermState {
    match SYSTEM_AUDIO.load(Ordering::Relaxed) {
        1 => PermState::Granted,
        2 => PermState::Denied,
        _ => PermState::Unknown,
    }
}

pub fn status(k: PermKind) -> PermState {
    os::status(k)
}

pub fn request(k: PermKind) -> Result<PermState> {
    os::request(k)
}

pub fn open_settings(k: PermKind) {
    if let Some(url) = settings_url(k) {
        os::open_url(url);
    }
}

pub fn settings_url(k: PermKind) -> Option<&'static str> {
    #[cfg(target_os = "macos")]
    {
        Some(match k {
            PermKind::Microphone => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
            }
            PermKind::SystemAudio => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_AudioCapture"
            }
            PermKind::ScreenRecording => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
            }
            PermKind::InputMonitoring => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent"
            }
            PermKind::Accessibility => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
            }
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        match k {
            PermKind::Microphone if cfg!(windows) => Some("ms-settings:privacy-microphone"),
            _ => None,
        }
    }
}

pub const ALL: [PermKind; 5] = [
    PermKind::Microphone,
    PermKind::SystemAudio,
    PermKind::ScreenRecording,
    PermKind::InputMonitoring,
    PermKind::Accessibility,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heuristic() {
        report_system_audio_probe(SystemAudioProbe::Working);
        assert_eq!(system_audio_heuristic(), PermState::Granted);
        report_system_audio_probe(SystemAudioProbe::Failed);
        assert_eq!(system_audio_heuristic(), PermState::Denied);
        report_system_audio_probe(SystemAudioProbe::Silent);
        assert_eq!(system_audio_heuristic(), PermState::Unknown);
    }

    #[test]
    fn links() {
        for k in ALL {
            let u = settings_url(k);
            if cfg!(target_os = "macos") {
                assert!(u.unwrap().starts_with("x-apple.systempreferences:"));
            }
        }
    }
}
