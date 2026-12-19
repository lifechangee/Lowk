use crate::state::Shared;
use lowk_types::*;
use std::collections::HashMap;
use tauri::State;

fn ensure_perm_hook(st: &Shared) {
    use lowk_types::EventSink;
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let em = st.emitter.clone();
        lowk_platform::perm::set_change_hook(Box::new(move |kind, state| {
            em.emit(AppEvent::Perm { kind, state })
        }));
    });
}

#[tauri::command(async)]
#[specta::specta]
pub fn perm_status(st: State<'_, Shared>) -> HashMap<PermKind, PermState> {
    use lowk_platform::perm;
    ensure_perm_hook(&st);
    perm::ALL.iter().map(|k| (*k, perm::status(*k))).collect()
}

fn request_system_audio() -> Result<PermState> {
    use lowk_audio::SystemAudioProbe;
    use lowk_platform::perm;
    if !cfg!(target_os = "macos") {
        return Ok(perm::status(PermKind::SystemAudio));
    }
    match lowk_audio::probe_system_audio(std::time::Duration::from_secs(150)) {
        SystemAudioProbe::Working => Ok(PermState::Granted),
        SystemAudioProbe::Failed => {
            perm::open_settings(PermKind::SystemAudio);
            Ok(PermState::Denied)
        }
        SystemAudioProbe::Silent => Ok(PermState::Unknown),
        SystemAudioProbe::TapError => Err(AppError::new(ErrorCode::AudioDevice).with_detail(format!(
            "System audio capture could not start (not a permission problem): {}",
            perm::system_audio_reason()
        ))),
    }
}

#[tauri::command(async)]
#[specta::specta]
pub async fn perm_request(st: State<'_, Shared>, kind: PermKind) -> Result<PermState> {
    ensure_perm_hook(&st);
    let em = st.emitter.clone();
    tauri::async_runtime::spawn_blocking(move || {
        use lowk_types::EventSink;
        let before = lowk_platform::perm::status(kind);
        let after = if kind == PermKind::SystemAudio {
            request_system_audio()?
        } else {
            lowk_platform::perm::request(kind)?
        };
        if after != before {
            em.emit(AppEvent::Perm { kind, state: after });
        }
        Ok(after)
    })
    .await
    .map_err(|e| AppError::new(ErrorCode::Unknown).with_detail(e.to_string()))?
}

#[tauri::command(async)]
#[specta::specta]
pub fn perm_open_settings(kind: PermKind) {
    lowk_platform::perm::open_settings(kind);
}

#[tauri::command(async)]
#[specta::specta]
pub async fn hw_probe() -> Result<HwProbe> {
    tauri::async_runtime::spawn_blocking(|| {
        let report = lowk_platform::hw::probe_report();
        let recommendation = lowk_platform::hw::recommend(&report);
        HwProbe {
            report,
            recommendation,
        }
    })
    .await
    .map_err(|e| AppError::new(ErrorCode::Unknown).with_detail(e.to_string()))
}

#[tauri::command(async)]
#[specta::specta]
pub fn hw_bench() -> Result<()> {
    Err(AppError::not_implemented())
}
