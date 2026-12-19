use lowk_types::{PermKind, PermState, Result};
use windows::core::w;
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ,
};

fn consent(root: HKEY) -> Option<String> {
    let mut buf = [0u16; 32];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: buffer and length are valid for the duration of the call.
    let r = unsafe {
        RegGetValueW(
            root,
            w!(r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone"),
            w!("Value"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    if r.is_err() {
        return None;
    }
    let n = (len as usize / 2).min(buf.len());
    Some(
        String::from_utf16_lossy(&buf[..n])
            .trim_end_matches('\0')
            .to_string(),
    )
}

fn mic_status() -> PermState {
    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        if let Some(v) = consent(root) {
            if v.eq_ignore_ascii_case("Deny") {
                return PermState::Denied;
            }
        }
    }
    PermState::Granted
}

pub fn status(k: PermKind) -> PermState {
    match k {
        PermKind::Microphone => mic_status(),
        _ => PermState::NotApplicable,
    }
}

pub fn request(k: PermKind) -> Result<PermState> {
    Ok(status(k))
}

pub fn open_url(url: &str) {
    let _ = crate::process::command("cmd")
        .args(["/C", "start", "", url])
        .status();
}
