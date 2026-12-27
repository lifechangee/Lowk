use lowk_llm::{is_local_url, provider_url, stays_here, LlmConfig, ProviderKind};
use lowk_types::{AppError, ErrorCode, LlmProvider, LlmSettings, Result, Template};

#[derive(Clone, Debug)]
pub enum Purpose {
    Ask { session_id: Option<String> },
    Summary,
}

#[derive(Clone, Debug)]
pub struct Route {
    pub cfg: LlmConfig,
    pub cloud: bool,
}

pub fn provider_is_local(s: &LlmSettings) -> bool {
    match s.provider {
        LlmProvider::Openrouter | LlmProvider::Deepseek => false,
        _ => is_local_url(&provider_url(s)),
    }
}

fn is_local_program(s: &LlmSettings) -> bool {
    matches!(
        s.provider,
        LlmProvider::Ollama | LlmProvider::Lmstudio | LlmProvider::LlamaServer
    )
}

fn chosen_model(s: &LlmSettings) -> String {
    if is_local_program(s) && s.model.trim().is_empty() {
        s.local_model.trim().into()
    } else {
        s.model.clone()
    }
}

pub fn apply_template_reasoning(cfg: &mut LlmConfig, t: &Template) {
    if let Some(r) = t.reasoning {
        cfg.set_reasoning(r);
    }
}

fn base(s: &LlmSettings, key: Option<String>, purpose: &Purpose) -> LlmConfig {
    match purpose {
        Purpose::Ask { session_id } => LlmConfig::for_ask(s, key, session_id.clone()),
        Purpose::Summary => LlmConfig::for_summary(s, key),
    }
}

fn seal(mut r: Route, local_only: bool, refusal: ErrorCode) -> Result<Route> {
    r.cloud |= is_local_url(&r.cfg.base_url) && !stays_here(&r.cfg.base_url, &r.cfg.model);
    if local_only && r.cloud {
        return Err(AppError::new(refusal).with_detail("the model runs in the cloud"));
    }
    Ok(r)
}

pub fn resolve(s: &LlmSettings, local_only: bool, key: Option<String>, purpose: &Purpose) -> Result<Route> {
    seal(
        pick(s, local_only, key, purpose)?,
        local_only,
        ErrorCode::LocalOnlyBlocked,
    )
}

fn pick(s: &LlmSettings, local_only: bool, key: Option<String>, purpose: &Purpose) -> Result<Route> {
    if provider_is_local(s) {
        let mut cfg = base(s, None, purpose);
        cfg.fallback_model = None;
        cfg.local_only = local_only;
        cfg.model = chosen_model(s);
        return Ok(Route { cfg, cloud: false });
    }
    if local_only {
        let url = s.local_base_url.trim();
        let model = s.local_model.trim();
        if url.is_empty() || model.is_empty() || !is_local_url(url) {
            return Err(
                AppError::new(ErrorCode::LocalOnlyBlocked).with_detail(if url.is_empty() {
                    "no local LLM configured"
                } else if !is_local_url(url) {
                    "the local LLM URL is not a local address"
                } else {
                    "no local model name configured"
                }),
            );
        }
        let mut cfg = LlmConfig::new(ProviderKind::Custom, url, model);
        cfg.reasoning = false;
        cfg.local_only = true;
        if let Purpose::Ask { session_id } = purpose {
            cfg.session_id = session_id.clone();
        }
        return Ok(Route { cfg, cloud: false });
    }
    let kind: ProviderKind = s.provider.into();
    if matches!(kind, ProviderKind::OpenRouter | ProviderKind::Deepseek)
        && key.as_deref().is_none_or(|k| k.trim().is_empty())
    {
        return Err(kind.named(AppError::new(ErrorCode::ApiKeyMissing)));
    }
    let mut cfg = base(s, key.filter(|_| !is_local_program(s)), purpose);
    if is_local_program(s) {
        cfg.model = chosen_model(s);
    }
    Ok(Route { cfg, cloud: true })
}

pub fn model_has_vision(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    let name = m.rsplit('/').next().unwrap_or(&m);
    if m.starts_with("anthropic/claude-")
        || m.starts_with("deepseek/deepseek-v4.1-flash")
        || m.starts_with("google/gemini")
        || m.starts_with("openai/gpt-4o")
        || m.starts_with("openai/gpt-4.1")
        || m.starts_with("openai/gpt-5")
        || m.starts_with("openai/o4")
        || m.starts_with("x-ai/grok-4")
        || m.starts_with("meta-llama/llama-4")
    {
        return true;
    }
    [
        "vision",
        "-vl",
        "llava",
        "pixtral",
        "minicpm-v",
        "gemma3",
        "gemma-3",
        "mistral-small3",
        "mistral-small-3",
        "qwen2.5vl",
        "qwen3-vl",
        "moondream",
        "bakllava",
    ]
    .iter()
    .any(|k| name.contains(k))
}

pub fn resolve_vision(
    s: &LlmSettings,
    local_only: bool,
    key: Option<String>,
    session_id: Option<String>,
) -> Result<Route> {
    seal(
        pick_vision(s, local_only, key, session_id)?,
        local_only,
        ErrorCode::ImageLocalOnly,
    )
}

fn pick_vision(
    s: &LlmSettings,
    local_only: bool,
    key: Option<String>,
    session_id: Option<String>,
) -> Result<Route> {
    let purpose = Purpose::Ask {
        session_id: session_id.clone(),
    };
    if provider_is_local(s) || (!local_only && is_local_program(s)) {
        let model = if !s.local_vision_model.trim().is_empty() {
            s.local_vision_model.trim().to_string()
        } else if model_has_vision(&chosen_model(s)) {
            chosen_model(s)
        } else {
            return Err(AppError::new(ErrorCode::NoVision).with_detail("local model has no vision"));
        };
        let mut r = pick(s, local_only, None, &purpose)?;
        r.cfg.model = model;
        return Ok(r);
    }
    if local_only {
        let url = s.local_base_url.trim();
        let model = if !s.local_vision_model.trim().is_empty() {
            s.local_vision_model.trim()
        } else if model_has_vision(&s.local_model) {
            s.local_model.trim()
        } else {
            ""
        };
        if url.is_empty() || !is_local_url(url) || model.is_empty() {
            return Err(AppError::new(ErrorCode::ImageLocalOnly)
                .with_detail("no local vision model for a local-only folder"));
        }
        let mut cfg = LlmConfig::new(ProviderKind::Custom, url, model);
        cfg.reasoning = false;
        cfg.local_only = true;
        cfg.session_id = session_id;
        return Ok(Route { cfg, cloud: false });
    }
    if s.provider == LlmProvider::Deepseek {
        return Err(AppError::new(ErrorCode::NoVision).with_detail(
            "DeepSeek does not support screenshots; choose a vision-capable provider or local model",
        ));
    }
    let mut r = pick(s, false, key, &purpose)?;
    if !model_has_vision(&r.cfg.model) {
        let v = s.vision_model.trim();
        r.cfg.model = if v.is_empty() {
            lowk_types::DEFAULT_VISION_MODEL.into()
        } else {
            v.into()
        };
        r.cfg.pinned_provider = None;
        r.cfg.set_reasoning(false);
        r.cfg.fallback_model = (r.cfg.model != lowk_llm::FALLBACK_MODEL
            && r.cfg.kind == ProviderKind::OpenRouter)
            .then(|| lowk_llm::FALLBACK_MODEL.to_string());
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cloud() -> LlmSettings {
        LlmSettings::default()
    }

    #[test]
    fn picking_a_local_provider_in_the_settings_calls_this_computer() {
        for (name, port) in [("ollama", 11434), ("lmstudio", 1234), ("llama_server", 8080)] {
            let patch = serde_json::json!({ "llm": { "provider": name } });
            let mut s = lowk_types::Settings::default()
                .apply_patch(&lowk_types::SettingsPatch(patch))
                .unwrap()
                .llm;
            s.local_vision_model = "llava".into();
            for local_only in [true, false] {
                let ask = Purpose::Ask { session_id: None };
                for (what, r) in [
                    ("ask", resolve(&s, local_only, None, &ask)),
                    ("summary", resolve(&s, local_only, None, &Purpose::Summary)),
                    ("vision", resolve_vision(&s, local_only, None, None)),
                ] {
                    let r = r.unwrap();
                    assert_eq!(
                        (r.cfg.base_url.as_str(), r.cloud),
                        (format!("http://127.0.0.1:{port}/v1").as_str(), false),
                        "{name} {what} local_only={local_only}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_remote_address_is_cloud_whatever_the_provider_is_called() {
        for provider in [
            LlmProvider::Ollama,
            LlmProvider::Lmstudio,
            LlmProvider::LlamaServer,
        ] {
            let mut s = cloud();
            s.provider = provider;
            s.local_base_url = "https://api.example.com/v1".into();
            s.local_model = "qwen3".into();
            s.local_vision_model = "llava".into();
            let ask = Purpose::Ask { session_id: None };
            let key = || Some("sk-or-x".to_string());
            assert!(!provider_is_local(&s));
            for r in [
                resolve(&s, false, key(), &ask),
                resolve(&s, false, key(), &Purpose::Summary),
                resolve_vision(&s, false, key(), None),
            ] {
                let r = r.unwrap();
                assert!(r.cloud && r.cfg.api_key.is_none());
                assert_eq!(r.cfg.base_url, "https://api.example.com/v1");
            }
            for r in [
                resolve(&s, true, key(), &ask),
                resolve(&s, true, key(), &Purpose::Summary),
            ] {
                assert_eq!(r.unwrap_err().code, ErrorCode::LocalOnlyBlocked);
            }
            assert_eq!(
                resolve_vision(&s, true, key(), None).unwrap_err().code,
                ErrorCode::ImageLocalOnly
            );
            s.local_base_url.clear();
            s.base_url = "http://192.168.1.20:11434/v1".into();
            let by_hand = resolve(&s, true, None, &ask).unwrap();
            assert_eq!(by_hand.cfg.base_url, s.base_url);
            assert!(by_hand.cfg.local_only && !by_hand.cloud);
        }
    }

    #[test]
    fn an_ollama_cloud_model_on_a_local_server_is_not_local() {
        let mut s = cloud();
        s.provider = LlmProvider::Ollama;
        s.model = "qwen3".into();
        s.local_vision_model = "gemma4:31b-cloud".into();
        let ask = Purpose::Ask { session_id: None };
        assert!(resolve_vision(&s, false, None, None).unwrap().cloud);
        assert_eq!(
            resolve_vision(&s, true, None, None).unwrap_err().code,
            ErrorCode::ImageLocalOnly
        );
        s.model = "gemma4:cloud".into();
        s.local_vision_model = "llava".into();
        assert!(!resolve_vision(&s, true, None, None).unwrap().cloud);
        for purpose in [&ask, &Purpose::Summary] {
            assert!(resolve(&s, false, None, purpose).unwrap().cloud);
            assert_eq!(
                resolve(&s, true, None, purpose).unwrap_err().code,
                ErrorCode::LocalOnlyBlocked
            );
        }
    }

    #[derive(serde::Deserialize)]
    struct RouteCase {
        llm: serde_json::Value,
        allow_cloud: bool,
        expect: String,
    }

    #[test]
    fn the_page_and_the_program_agree_on_where_a_summary_goes() {
        let cases: Vec<RouteCase> =
            serde_json::from_str(include_str!("../../../../ui/src/main/workspace/route-cases.json")).unwrap();
        for c in cases {
            let mut all = serde_json::to_value(cloud()).unwrap();
            for (k, v) in c.llm.as_object().unwrap() {
                all[k] = v.clone();
            }
            let s: LlmSettings = serde_json::from_value(all).unwrap();
            let got = match resolve(&s, !c.allow_cloud, Some("k".into()), &Purpose::Summary) {
                Ok(r) if r.cloud => "cloud",
                Ok(_) => "local",
                Err(e) if e.code == ErrorCode::LocalOnlyBlocked => "blocked",
                Err(e) => panic!("{e:?}"),
            };
            assert_eq!(got, c.expect, "{}", c.llm);
        }
    }

    #[test]
    fn local_hosts() {
        for u in [
            "http://localhost:11434/v1",
            "http://127.0.0.1:1234/v1",
            "http://[::1]:8080/v1",
            "http://192.168.1.20:11434/v1",
            "http://10.0.0.5/v1",
            "http://172.20.1.1/v1",
            "http://studio.local:1234/v1",
        ] {
            assert!(is_local_url(u), "{u}");
        }
        for u in [
            "https://openrouter.ai/api/v1",
            "http://172.32.0.1/v1",
            "http://8.8.8.8/v1",
            "http://localhost.evil.com/v1",
            "http://127.0.0.1.evil.com/v1",
            "not a url",
            "",
        ] {
            assert!(!is_local_url(u), "{u}");
        }
    }

    #[test]
    fn local_only_folder_never_gets_a_cloud_route() {
        let e = resolve(
            &cloud(),
            true,
            Some("sk-or-x".into()),
            &Purpose::Ask { session_id: None },
        )
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::LocalOnlyBlocked);
        let e = resolve(&cloud(), true, Some("sk-or-x".into()), &Purpose::Summary).unwrap_err();
        assert_eq!(e.code, ErrorCode::LocalOnlyBlocked);
        let mut s = cloud();
        s.local_base_url = "https://api.example.com/v1".into();
        s.local_model = "m".into();
        assert_eq!(
            resolve(&s, true, Some("k".into()), &Purpose::Summary)
                .unwrap_err()
                .code,
            ErrorCode::LocalOnlyBlocked
        );
        s.local_base_url = "http://localhost:11434/v1".into();
        s.local_model = String::new();
        assert_eq!(
            resolve(&s, true, None, &Purpose::Summary).unwrap_err().code,
            ErrorCode::LocalOnlyBlocked
        );
        s.local_model = "gemma3".into();
        let r = resolve(
            &s,
            true,
            Some("sk-or-x".into()),
            &Purpose::Ask {
                session_id: Some("c".into()),
            },
        )
        .unwrap();
        assert!(!r.cloud);
        assert_eq!(r.cfg.base_url, "http://localhost:11434/v1");
        assert_eq!(r.cfg.model, "gemma3");
        assert!(
            r.cfg.api_key.is_none(),
            "the OpenRouter key never goes to a local server"
        );
        assert!(r.cfg.fallback_model.is_none());
    }

    #[test]
    fn local_provider_serves_every_folder_and_is_never_cloud() {
        let mut s = cloud();
        s.provider = LlmProvider::Ollama;
        s.base_url = "http://localhost:11434/v1".into();
        s.model = "qwen3".into();
        for local_only in [true, false] {
            let r = resolve(&s, local_only, None, &Purpose::Summary).unwrap();
            assert!(!r.cloud);
            assert_eq!(r.cfg.model, "qwen3");
            assert!(r.cfg.fallback_model.is_none());
        }
        s.provider = LlmProvider::Custom;
        s.base_url = "https://api.example.com/v1".into();
        assert!(resolve(&s, false, None, &Purpose::Summary).unwrap().cloud);
        assert_eq!(
            resolve(&s, true, None, &Purpose::Summary).unwrap_err().code,
            ErrorCode::LocalOnlyBlocked
        );
    }

    #[test]
    fn a_missing_key_names_the_chosen_provider() {
        for (provider, name) in [
            (LlmProvider::Openrouter, "OpenRouter"),
            (LlmProvider::Deepseek, "DeepSeek"),
        ] {
            let mut s = cloud();
            s.provider = provider;
            let e = resolve(&s, false, None, &Purpose::Ask { session_id: None }).unwrap_err();
            assert_eq!(e.code, ErrorCode::ApiKeyMissing);
            assert_eq!(e.params.get("service").map(String::as_str), Some(name));
        }
    }

    #[test]
    fn cloud_route_needs_the_key_and_uses_the_pinned_model() {
        let e = resolve(&cloud(), false, None, &Purpose::Ask { session_id: None }).unwrap_err();
        assert_eq!(e.code, ErrorCode::ApiKeyMissing);
        let e = resolve(
            &cloud(),
            false,
            Some("  ".into()),
            &Purpose::Ask { session_id: None },
        )
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::ApiKeyMissing);
        let r = resolve(
            &cloud(),
            false,
            Some("k".into()),
            &Purpose::Ask {
                session_id: Some("c".into()),
            },
        )
        .unwrap();
        assert!(r.cloud);
        assert_eq!(r.cfg.model, lowk_types::DEFAULT_LLM_MODEL_PINNED);
        assert_eq!(r.cfg.session_id.as_deref(), Some("c"));
        assert!(!r.cfg.reasoning);
    }

    #[test]
    fn deepseek_is_cloud_direct_and_blocked_in_local_only_folders() {
        let mut s = cloud();
        s.provider = LlmProvider::Deepseek;
        let r = resolve(&s, false, Some("deepseek-key".into()), &Purpose::Summary).unwrap();
        assert!(r.cloud);
        assert_eq!(r.cfg.base_url, lowk_types::DEFAULT_DEEPSEEK_URL);
        assert_eq!(r.cfg.kind, ProviderKind::Deepseek);
        assert_eq!(r.cfg.pinned_provider, None);
        assert_eq!(
            resolve(&s, true, Some("deepseek-key".into()), &Purpose::Summary)
                .unwrap_err()
                .code,
            ErrorCode::LocalOnlyBlocked
        );
        assert_eq!(
            resolve_vision(&s, false, Some("deepseek-key".into()), None)
                .unwrap_err()
                .code,
            ErrorCode::NoVision
        );
    }

    #[test]
    fn template_reasoning_overrides_the_global_setting_for_that_ask() {
        let tpl = |r: Option<bool>| Template {
            reasoning: r,
            ..lowk_types::default_templates().remove(0)
        };
        for (global, own, want) in [
            (false, None, false),
            (true, None, true),
            (false, Some(true), true),
            (true, Some(false), false),
            (true, Some(true), true),
        ] {
            let mut s = cloud();
            s.reasoning = global;
            let mut r = resolve(&s, false, Some("k".into()), &Purpose::Ask { session_id: None }).unwrap();
            assert_eq!(r.cfg.reasoning, global);
            apply_template_reasoning(&mut r.cfg, &tpl(own));
            assert_eq!(r.cfg.reasoning, want, "global {global} template {own:?}");
        }
    }

    #[test]
    fn vision_capability_list() {
        assert!(model_has_vision("anthropic/claude-haiku-5.5"));
        assert!(model_has_vision("google/gemini-2.5-flash"));
        assert!(model_has_vision("qwen3-vl:8b"));
        assert!(model_has_vision("llama3.2-vision"));
        assert!(model_has_vision("deepseek/deepseek-v4.1-flash-1017"));
        assert!(!model_has_vision("deepseek/deepseek-chat"));
        assert!(!model_has_vision("gemma2"));
    }

    #[test]
    fn non_vision_model_routes_to_the_vision_model() {
        let mut s = cloud();
        s.model = "deepseek/deepseek-chat".into();
        s.pinned_provider = Some("StubHost".into());
        let r = resolve_vision(&s, false, Some("k".into()), Some("c".into())).unwrap();
        assert!(r.cloud);
        assert_eq!(r.cfg.model, lowk_types::DEFAULT_VISION_MODEL);
        assert!(r.cfg.pinned_provider.is_none());
        s.vision_model = "openai/gpt-5-mini".into();
        assert_eq!(
            resolve_vision(&s, false, Some("k".into()), None)
                .unwrap()
                .cfg
                .model,
            "openai/gpt-5-mini"
        );
        s.model = "google/gemini-2.5-flash".into();
        assert_eq!(
            resolve_vision(&s, false, Some("k".into()), None)
                .unwrap()
                .cfg
                .model,
            "google/gemini-2.5-flash"
        );
        assert_eq!(
            resolve_vision(&cloud(), false, None, None).unwrap_err().code,
            ErrorCode::ApiKeyMissing
        );
    }

    #[test]
    fn local_only_folder_never_sends_images_to_the_cloud() {
        let e = resolve_vision(&cloud(), true, Some("k".into()), None).unwrap_err();
        assert_eq!(e.code, ErrorCode::ImageLocalOnly);
        let mut s = cloud();
        s.local_base_url = "http://localhost:11434/v1".into();
        s.local_model = "qwen3".into();
        assert_eq!(
            resolve_vision(&s, true, Some("k".into()), None).unwrap_err().code,
            ErrorCode::ImageLocalOnly
        );
        s.local_vision_model = "qwen3-vl".into();
        let r = resolve_vision(&s, true, Some("k".into()), None).unwrap();
        assert!(!r.cloud && r.cfg.api_key.is_none());
        assert_eq!(r.cfg.model, "qwen3-vl");
        let mut l = cloud();
        l.provider = LlmProvider::Ollama;
        l.base_url = "http://localhost:11434/v1".into();
        l.model = "qwen3".into();
        assert_eq!(
            resolve_vision(&l, false, None, None).unwrap_err().code,
            ErrorCode::NoVision
        );
    }
}
