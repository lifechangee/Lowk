use crate::state::Shared;
use lowk_types::*;
use tauri::State;

#[tauri::command(async)]
#[specta::specta]
pub fn llm_summarize(st: State<'_, Shared>, call: CallId) -> Result<()> {
    st.svc()?.summarize(call)
}

#[tauri::command(async)]
#[specta::specta]
pub fn llm_tidy_instructions(st: State<'_, Shared>, folder: Ulid, notes: String) -> Result<String> {
    st.svc()?.tidy_instructions(folder, &notes)
}

#[tauri::command(async)]
#[specta::specta]
pub fn llm_readable_text(st: State<'_, Shared>, call: CallId) -> Result<String> {
    st.svc()?.readable_text(call)
}

#[tauri::command(async)]
#[specta::specta]
pub fn llm_readable_text_cancel(st: State<'_, Shared>, call: CallId) -> Result<()> {
    st.svc()?.readable_text_cancel(&call);
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn llm_summarize_cancel(st: State<'_, Shared>, call: CallId) -> Result<()> {
    st.svc()?.summarize_cancel(&call);
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn llm_provider_status(st: State<'_, Shared>) -> Result<LlmProviderStatus> {
    Ok(st.svc()?.provider_status())
}

#[derive(Clone, Copy, Debug, serde::Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum KeyCheck {
    Works,
    Saved,
}

fn cloud_provider(id: &str) -> Option<LlmProvider> {
    match id {
        "openrouter" => Some(LlmProvider::Openrouter),
        "deepseek" => Some(LlmProvider::Deepseek),
        _ => None,
    }
}

#[tauri::command(async)]
#[specta::specta]
pub fn llm_key_test(st: State<'_, Shared>, provider_id: String) -> Result<KeyCheck> {
    let Some(provider) = cloud_provider(&provider_id) else {
        return match crate::commands::settings::secret_status(provider_id)? {
            true => Ok(KeyCheck::Saved),
            false => Err(AppError::new(ErrorCode::ApiKeyMissing)),
        };
    };
    st.svc()?.key_test(provider)?;
    Ok(KeyCheck::Works)
}

#[tauri::command(async)]
#[specta::specta]
pub fn llm_models(st: State<'_, Shared>) -> Result<Vec<String>> {
    st.svc()?.deepseek_models()
}

#[tauri::command(async)]
#[specta::specta]
pub fn llm_detect_local() -> Result<Vec<LocalServer>> {
    Ok(lowk_llm::detect_local(
        &lowk_llm::LocalTarget::defaults(),
        lowk_llm::PROBE_TIMEOUT,
        &crate::m2::route::model_has_vision,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_key_is_tested_against_its_own_provider() {
        assert_eq!(cloud_provider("openrouter"), Some(LlmProvider::Openrouter));
        assert_eq!(cloud_provider("deepseek"), Some(LlmProvider::Deepseek));
        assert_eq!(cloud_provider("stt-cloud"), None);
    }
}
