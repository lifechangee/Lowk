use super::route::{resolve, resolve_vision, Purpose};
use lowk_llm::is_local_url;
use lowk_store::FileSettingsStore;
use lowk_types::{SettingsStore, DEFAULT_DEEPSEEK_URL};

#[test]
fn a_settings_file_that_was_not_read_in_full_never_routes_to_the_cloud() {
    let own_url = format!("provider = \"mlx\"\nbase_url = \"{DEFAULT_DEEPSEEK_URL}\"");
    let cases = [
        ("unknown provider, default URL", "provider = \"mlx\""),
        ("unknown provider, own URL", own_url.as_str()),
        (
            "good provider, bad base_url",
            "provider = \"ollama\"\nbase_url = 5",
        ),
    ];
    for (name, llm) in cases {
        let d = tempfile::tempdir().unwrap();
        let text = format!("schema_version = 3\n[llm]\n{llm}\n");
        std::fs::write(d.path().join("settings.toml"), text).unwrap();
        let s = FileSettingsStore::open(d.path()).unwrap().get().llm;
        for local_only in [true, false] {
            let ask = Purpose::Ask { session_id: None };
            let routes = [
                (
                    "ask",
                    Some(resolve(&s, local_only, Some("key".into()), &ask).unwrap()),
                ),
                (
                    "summary",
                    Some(resolve(&s, local_only, Some("key".into()), &Purpose::Summary).unwrap()),
                ),
                (
                    "vision",
                    resolve_vision(&s, local_only, Some("key".into()), None).ok(),
                ),
            ];
            for (purpose, route) in routes {
                let Some(route) = route else { continue };
                let at = format!(
                    "{name}, {purpose}, local_only {local_only}: {}",
                    route.cfg.base_url
                );
                assert!(is_local_url(&route.cfg.base_url), "{at}");
                assert!(!route.cloud, "{at}");
                assert_eq!(route.cfg.api_key, None, "{at}");
            }
        }
    }
}
