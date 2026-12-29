use lowk_store::*;
use lowk_types::*;
use std::fs;

#[test]
fn legacy_settings_gain_new_default_binds_without_overriding() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("settings.toml");
    fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/legacy-settings.toml"),
        &p,
    )
    .unwrap();
    let before = FileSettingsStore::open(d.path()).unwrap().get();
    let trig = |s: &Settings, a: ActionId| s.binds.iter().find(|b| b.action == a).map(|b| b.trigger.clone());
    assert_eq!(
        trig(&before, ActionId::ClickHold),
        Some(Trigger::ModifierOnly { mods: Mods::CTRL })
    );
    assert_eq!(
        trig(&before, ActionId::MoveHold),
        Some(Trigger::ModifierOnly { mods: Mods::ALT })
    );
    assert_eq!(
        trig(&before, ActionId::Ask),
        Some(Trigger::Combo {
            mods: Mods::META,
            key: KeyCode::new("Enter")
        })
    );
    for (i, a) in before.binds.iter().enumerate() {
        for b in &before.binds[i + 1..] {
            assert_ne!(a.trigger, b.trigger, "{:?} vs {:?}", a.action, b.action);
        }
    }
    assert!(fs::read_to_string(&p).unwrap().contains("click_hold"));
    assert_eq!(FileSettingsStore::open(d.path()).unwrap().get(), before);
    let mut custom = before.clone();
    for b in &mut custom.binds {
        if b.action == ActionId::ClickHold {
            b.trigger = Trigger::ModifierOnly { mods: Mods::META };
        }
    }
    assert!(!custom.migrate_binds(Os::Macos));
    assert_eq!(
        trig(&custom, ActionId::ClickHold),
        Some(Trigger::ModifierOnly { mods: Mods::META })
    );
}

#[test]
fn legacy_always_overlay_setting_migrates_to_recording_only() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("settings.toml");
    fs::write(&p, "[overlay]\nvisibility = \"always\"\n").unwrap();
    let store = FileSettingsStore::open(d.path()).unwrap();
    assert_eq!(store.get().overlay.visibility, OverlayVisibility::RecordingOnly);
    let saved = fs::read_to_string(&p).unwrap();
    assert!(saved.contains("visibility = \"recording_only\""));
    assert!(!saved.contains("visibility = \"always\""));
    assert_eq!(
        FileSettingsStore::open(d.path())
            .unwrap()
            .get()
            .overlay
            .visibility,
        OverlayVisibility::RecordingOnly
    );
}

#[test]
fn defaults_written_patch_persists_and_notifies() {
    let d = tempfile::tempdir().unwrap();
    let s = FileSettingsStore::open(d.path()).unwrap();
    assert!(d.path().join("settings.toml").exists());
    assert_eq!(s.get().templates.len(), 7);
    let rx = s.subscribe();
    let out = s
        .patch(SettingsPatch(
            serde_json::json!({"ui": {"font_px": 18}, "overlay": {"opacity": 40}}),
        ))
        .unwrap();
    assert_eq!(out.ui.font_px, 18);
    assert_eq!(rx.try_recv().unwrap().ui.font_px, 18);
    let s2 = FileSettingsStore::open(d.path()).unwrap();
    assert_eq!(s2.get(), out);
    assert!(s2
        .patch(SettingsPatch(serde_json::json!({"ui": {"font_px": "big"}})))
        .is_err());
    assert_eq!(s2.get(), out);
}

#[test]
fn unknown_keys_survive_and_corrupt_file_is_backed_up() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("settings.toml");
    fs::write(&p, "future_key = 7\n[ui]\nfont_px = 20\nnew_ui_key = \"x\"\n").unwrap();
    let s = FileSettingsStore::open(d.path()).unwrap();
    assert_eq!(s.get().ui.font_px, 20);
    s.patch(SettingsPatch(serde_json::json!({"ui": {"font_px": 21}})))
        .unwrap();
    let t = fs::read_to_string(&p).unwrap();
    assert!(t.contains("future_key = 7") && t.contains("new_ui_key"), "{t}");

    fs::write(&p, "this is = not [toml").unwrap();
    let s = FileSettingsStore::open(d.path()).unwrap();
    assert!(s.load_warning().is_some());
    assert!(d.path().join("settings.toml.bad").exists());
    assert_eq!(s.get().ui.font_px, Settings::default().ui.font_px);
    s.dismiss_warning();
    assert_eq!(s.load_warning(), None);
}

#[test]
fn external_edit_reload_notifies() {
    let d = tempfile::tempdir().unwrap();
    let s = FileSettingsStore::open(d.path()).unwrap();
    let rx = s.subscribe();
    let t = fs::read_to_string(s.path())
        .unwrap()
        .replace("font_px = 14", "font_px = 16");
    fs::write(s.path(), t).unwrap();
    assert_eq!(s.reload().unwrap().ui.font_px, 16);
    assert_eq!(rx.try_recv().unwrap().ui.font_px, 16);
}

#[test]
fn templates() {
    let mut t = TemplateSet::defaults();
    assert_eq!(t.all().len(), 7);
    assert!(t.get("brief").unwrap().instruction.contains("Кратко ответь"));
    assert!(t.get("complement").unwrap().needs_my_answer);
    assert_eq!(t.get(TEMPLATE_SUMMARY).unwrap().names.ru, "Резюме");
    assert_eq!(t.resolve(Some("nope"), "brief").unwrap().id, "brief");
    assert_eq!(t.resolve(Some("complement"), "brief").unwrap().id, "complement");
    assert!(t.remove("brief").is_err());
    let custom = Template {
        id: "mine".into(),
        names: LocalizedName {
            ru: "Моё".into(),
            en: "Mine".into(),
        },
        instruction: "Do it".into(),
        needs_my_answer: false,
        vision: false,
        reasoning: None,
    };
    t.upsert(custom).unwrap();
    t.remove("mine").unwrap();

    let d = tempfile::tempdir().unwrap();
    let s = FileSettingsStore::open(d.path()).unwrap();
    let mut t = TemplateSet::from_settings(&s.get());
    t.upsert(Template {
        id: "x".into(),
        names: LocalizedName {
            ru: "x".into(),
            en: "x".into(),
        },
        instruction: "y".into(),
        needs_my_answer: true,
        vision: false,
        reasoning: None,
    })
    .unwrap();
    let out = s.set_templates(&t).unwrap();
    assert_eq!(out.templates.len(), 8);
    assert_eq!(
        FileSettingsStore::open(d.path()).unwrap().get().templates.len(),
        8
    );
}

#[test]
fn capture_default_source_defaults_to_one_app_and_persists() {
    let d = tempfile::tempdir().unwrap();
    let s = FileSettingsStore::open(d.path()).unwrap();
    assert_eq!(s.get().capture.default_source, CaptureSource::OneApp);
    s.patch(SettingsPatch(serde_json::json!({
        "audio": {"default_source": {"kind": "whole_system"}},
        "capture": {"default_source": "whole_system"}
    })))
    .unwrap();
    let s2 = FileSettingsStore::open(d.path()).unwrap();
    assert_eq!(s2.get().capture.default_source, CaptureSource::WholeSystem);
    assert_eq!(s2.get().audio.default_source, Some(Target::WholeSystem));
}

#[test]
fn last_source_switch_from_app_to_system_persists_without_an_id() {
    let d = tempfile::tempdir().unwrap();
    let s = FileSettingsStore::open(d.path()).unwrap();
    s.patch(SettingsPatch(serde_json::json!({
        "audio": { "last_source": { "kind": "app", "id": "com.google.Chrome" } }
    })))
    .unwrap();
    s.patch(SettingsPatch(serde_json::json!({
        "audio": { "last_source": { "kind": "whole_system", "id": null } }
    })))
    .unwrap();

    let text = fs::read_to_string(s.path()).unwrap();
    let last_source = text
        .split("[audio.last_source]")
        .nth(1)
        .unwrap()
        .split("\n[")
        .next()
        .unwrap();
    assert!(last_source.contains("kind = \"whole_system\""), "{text}");
    assert!(!last_source.contains("id ="), "{text}");
    assert_eq!(
        FileSettingsStore::open(d.path()).unwrap().get().audio.last_source,
        Some(Target::WholeSystem)
    );
}

#[test]
fn malformed_last_source_is_dropped_without_resetting_other_settings() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("settings.toml");
    fs::write(
        &p,
        "[ui]\nfont_px = 19\n[audio.last_source]\nkind = \"not_a_target\"\nid = \"com.google.Chrome\"\n",
    )
    .unwrap();

    let s = FileSettingsStore::open(d.path()).unwrap();
    assert_eq!(s.get().ui.font_px, 19);
    assert_eq!(s.get().audio.last_source, None);
    assert!(s.load_warning().unwrap().contains("audio.last_source ignored"));
    assert!(!fs::read_to_string(&p).unwrap().contains("not_a_target"));
}

#[test]
fn reported_stale_whole_system_toml_loads_as_whole_system() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("settings.toml");
    fs::write(
        &p,
        "[ui]\nfont_px = 19\n[audio.last_source]\nid = \"com.google.Chrome\"\nkind = \"whole_system\"\n",
    )
    .unwrap();
    let s = FileSettingsStore::open(d.path()).unwrap();
    assert_eq!(s.get().ui.font_px, 19);
    assert_eq!(s.get().audio.last_source, Some(Target::WholeSystem));
}

#[test]
fn s2_open_migrates_swapped_screenshot_binds_on_disk() {
    let d = tempfile::tempdir().unwrap();
    let mut s = Settings::default();
    for b in &mut s.binds {
        if let Trigger::Combo { key, .. } = &mut b.trigger {
            match b.action {
                ActionId::Screenshot => *key = KeyCode::new("KeyA"),
                ActionId::ScreenshotArea => *key = KeyCode::new("KeyS"),
                _ => {}
            }
        }
    }
    {
        let st = FileSettingsStore::open(d.path()).unwrap();
        st.patch(SettingsPatch(serde_json::json!({ "binds": s.binds })))
            .unwrap();
    }
    let st = FileSettingsStore::open(d.path()).unwrap();
    let key = |a: ActionId| {
        st.get()
            .binds
            .iter()
            .find(|b| b.action == a)
            .map(|b| match &b.trigger {
                Trigger::Combo { key, .. } => key.0.clone(),
                _ => String::new(),
            })
    };
    assert_eq!(key(ActionId::Screenshot).as_deref(), Some("KeyS"));
    assert_eq!(key(ActionId::ScreenshotArea).as_deref(), Some("KeyA"));
    let text = std::fs::read_to_string(d.path().join("settings.toml")).unwrap();
    assert!(text.contains("screenshot_area"));
    let st2 = FileSettingsStore::open(d.path()).unwrap();
    assert_eq!(st2.get().binds, st.get().binds);
}

#[test]
fn an_old_visibility_value_does_not_delay_the_new_default_keys() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("settings.toml");
    let age = || {
        let text = fs::read_to_string(&p).unwrap();
        let mut t: toml::Table = toml::from_str(&text).unwrap();
        t["overlay"]
            .as_table_mut()
            .unwrap()
            .insert("visibility".into(), "always".into());
        t["binds"]
            .as_array_mut()
            .unwrap()
            .retain(|b| b["action"].as_str() != Some("mark_moment"));
        fs::write(&p, toml::to_string(&t).unwrap()).unwrap();
    };
    let has_mark = |s: &FileSettingsStore| s.get().binds.iter().any(|b| b.action == ActionId::MarkMoment);
    drop(FileSettingsStore::open(d.path()).unwrap());
    age();
    let s = FileSettingsStore::open(d.path()).unwrap();
    assert!(has_mark(&s), "on open");
    age();
    s.reload().unwrap();
    assert!(has_mark(&s), "on reload");
}

#[test]
fn old_settings_file_loads_with_gradient_off_and_mic_on() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("settings.toml");
    fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/legacy-settings.toml"),
        &p,
    )
    .unwrap();
    let raw = fs::read_to_string(&p).unwrap();
    assert!(
        !raw.contains("adaptive_scrim") && !raw.contains("record_mic"),
        "fixture predates both keys"
    );
    let s = FileSettingsStore::open(d.path()).unwrap();
    let cur = s.get();
    assert!(!cur.overlay.adaptive_scrim);
    assert!(!cur.overlay.sampler_wanted());
    assert_eq!(cur.audio.record_mic, lowk_types::MicMode::On);
    assert!(
        cur.binds.iter().all(|b| b.action != ActionId::ToggleMic),
        "the mic bind is not added unasked"
    );
    s.patch(SettingsPatch(serde_json::json!({
        "overlay": { "adaptive_scrim": true },
        "audio": { "record_mic": false }
    })))
    .unwrap();
    let again = FileSettingsStore::open(d.path()).unwrap().get();
    assert!(again.overlay.adaptive_scrim);
    assert_eq!(again.audio.record_mic, lowk_types::MicMode::Off);
}

fn mine(id: &str, ru: &str, en: &str) -> Template {
    Template {
        id: id.into(),
        names: LocalizedName {
            ru: ru.into(),
            en: en.into(),
        },
        instruction: "Do it".into(),
        needs_my_answer: false,
        vision: false,
        reasoning: None,
    }
}

#[test]
fn templates_reasoning_migrates_from_bool_to_tristate() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("settings.toml");
    fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/legacy-settings.toml"),
        &p,
    )
    .unwrap();
    let raw = fs::read_to_string(&p).unwrap();
    assert!(raw.contains("schema_version = 1") && raw.contains("reasoning = false"));
    let s = FileSettingsStore::open(d.path()).unwrap().get();
    assert_eq!(s.schema_version, 3);
    assert!(s.templates.iter().all(|t| t.reasoning.is_none()));
    let st = FileSettingsStore::open(d.path()).unwrap();
    let mut t = TemplateSet::from_settings(&st.get());
    let mut on = mine("on", "Вкл", "On");
    on.reasoning = Some(true);
    let mut off = mine("off", "Выкл", "Off");
    off.reasoning = Some(false);
    t.upsert(on).unwrap();
    t.upsert(off).unwrap();
    st.set_templates(&t).unwrap();
    let again = FileSettingsStore::open(d.path()).unwrap().get();
    assert_eq!(
        again.templates.iter().find(|t| t.id == "on").unwrap().reasoning,
        Some(true)
    );
    assert_eq!(
        again.templates.iter().find(|t| t.id == "off").unwrap().reasoning,
        Some(false)
    );
    assert!(again
        .templates
        .iter()
        .find(|t| t.id == "brief")
        .unwrap()
        .reasoning
        .is_none());
}

#[test]
fn template_crud_persists_and_keeps_order() {
    let d = tempfile::tempdir().unwrap();
    let s = FileSettingsStore::open(d.path()).unwrap();
    let ids = |s: &FileSettingsStore| s.get().templates.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
    let mut t = TemplateSet::from_settings(&s.get());
    t.upsert(mine("a", "Первый", "First")).unwrap();
    t.duplicate("a", "a2").unwrap();
    s.set_templates(&t).unwrap();
    assert_eq!(
        ids(&s),
        [
            "brief",
            "livecode",
            "complement",
            "summary",
            "explain",
            "say",
            "recap",
            "a",
            "a2"
        ]
    );
    let copy = s.get().templates.into_iter().find(|t| t.id == "a2").unwrap();
    assert_eq!(copy.names.en, "First (copy)");
    assert_eq!(copy.instruction, "Do it");

    t.move_to("a2", 0).unwrap();
    s.set_templates(&t).unwrap();
    assert_eq!(
        ids(&FileSettingsStore::open(d.path()).unwrap()),
        [
            "a2",
            "brief",
            "livecode",
            "complement",
            "summary",
            "explain",
            "say",
            "recap",
            "a"
        ]
    );

    let mut b = t.get("brief").unwrap().clone();
    b.instruction = "Другое".into();
    t.upsert(b).unwrap();
    t.remove("a").unwrap();
    t.restore_builtins();
    assert_eq!(
        t.get("brief").unwrap().instruction,
        TemplateSet::defaults().get("brief").unwrap().instruction
    );
    s.set_templates(&t).unwrap();
    assert_eq!(
        ids(&s),
        [
            "a2",
            "brief",
            "livecode",
            "complement",
            "summary",
            "explain",
            "say",
            "recap"
        ]
    );
    assert!(t.remove("complement").is_err());
}

#[test]
fn template_patch_validation() {
    let d = tempfile::tempdir().unwrap();
    let s = FileSettingsStore::open(d.path()).unwrap();
    let with = |extra: Template| {
        let mut t = TemplateSet::from_settings(&s.get());
        t.upsert(extra).unwrap();
        s.set_templates(&t)
    };
    assert!(
        with(mine("n", "Кратко", "Other")).is_err(),
        "ru name taken (case-insensitive)"
    );
    assert!(with(mine("n", "Новый", "brief")).is_err(), "en name taken");
    assert!(with(mine("n", " ", "New")).is_err(), "empty name");
    let mut e = mine("n", "Новый", "New");
    e.instruction = "  ".into();
    assert!(
        s.patch(SettingsPatch(serde_json::json!({ "templates": [e] })))
            .is_err(),
        "empty instruction"
    );
    let only_custom = serde_json::json!({ "templates": [mine("n", "Новый", "New")] });
    assert!(
        s.patch(SettingsPatch(only_custom)).is_err(),
        "built-ins cannot be deleted"
    );
    assert_eq!(s.get().templates.len(), 7, "nothing was written");
    with(mine("n", "Новый", "New")).unwrap();
}

#[test]
fn legacy_settings_read_overlay_capture_as_hidden_and_the_switch_persists() {
    let d = tempfile::tempdir().unwrap();
    fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/legacy-settings.toml"),
        d.path().join("settings.toml"),
    )
    .unwrap();
    let s = FileSettingsStore::open(d.path()).unwrap();
    let cur = s.get();
    assert!(!cur.stealth.overlay_capture_visible);
    assert!(cur
        .binds
        .iter()
        .all(|b| b.action != ActionId::ToggleCaptureVisible));
    s.patch(SettingsPatch(
        serde_json::json!({ "stealth": { "overlay_capture_visible": true } }),
    ))
    .unwrap();
    assert!(
        FileSettingsStore::open(d.path())
            .unwrap()
            .get()
            .stealth
            .overlay_capture_visible
    );
    s.patch(SettingsPatch(
        serde_json::json!({ "stealth": { "overlay_capture_visible": false } }),
    ))
    .unwrap();
    assert!(
        !FileSettingsStore::open(d.path())
            .unwrap()
            .get()
            .stealth
            .overlay_capture_visible
    );
}

#[test]
fn hold_delay_migration_preserves_custom_values_and_persists() {
    for (version, field, expected) in [
        (2, "hold_delay_ms = 500\n", 250),
        (2, "hold_delay_ms = 1000\n", 1000),
        (2, "hold_delay_ms = 0\n", 0),
        (3, "hold_delay_ms = 500\n", 500),
        (2, "", 250),
    ] {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("settings.toml");
        fs::write(&path, format!("schema_version = {version}\n{field}")).unwrap();
        let store = FileSettingsStore::open(d.path()).unwrap();
        assert_eq!(store.get().hold_delay_ms, expected);
        let saved: toml::Value = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["hold_delay_ms"].as_integer(), Some(i64::from(expected)));
        assert_eq!(saved["schema_version"].as_integer(), Some(3));
        assert_eq!(
            FileSettingsStore::open(d.path()).unwrap().get().hold_delay_ms,
            expected
        );
    }
}

#[test]
fn cleared_options_stay_cleared_and_unknown_keys_stay() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("settings.toml");
    fs::write(
        &p,
        "future_key = 7\n[audio]\nmic_device = \"invented-mic\"\nnew_audio_key = 1\n",
    )
    .unwrap();
    let s = FileSettingsStore::open(d.path()).unwrap();
    assert_eq!(s.get().audio.mic_device.as_deref(), Some("invented-mic"));
    s.patch(SettingsPatch(serde_json::json!({"audio": {"mic_device": null}})))
        .unwrap();
    let again = FileSettingsStore::open(d.path()).unwrap();
    assert_eq!(again.get().audio.mic_device, None);
    let t = fs::read_to_string(&p).unwrap();
    assert!(
        t.contains("future_key = 7") && t.contains("new_audio_key = 1"),
        "{t}"
    );
}

#[cfg(unix)]
#[test]
fn an_unreadable_file_is_never_overwritten() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("settings.toml");
    let text = "[ui]\nfont_px = 20\n";
    fs::write(&p, text).unwrap();
    let mode = |m| fs::set_permissions(&p, fs::Permissions::from_mode(m)).unwrap();
    mode(0o000);
    let s = FileSettingsStore::open(d.path()).unwrap();
    mode(0o600);
    assert!(s.load_warning().is_some());
    nothing_leaves_unasked(&s.get());
    assert!(s
        .patch(SettingsPatch(serde_json::json!({"ui": {"font_px": 18}})))
        .is_err());
    assert_eq!(fs::read_to_string(&p).unwrap(), text);
    s.reload().unwrap();
    s.patch(SettingsPatch(serde_json::json!({"ui": {"font_px": 18}})))
        .unwrap();
    assert_eq!(FileSettingsStore::open(d.path()).unwrap().get().ui.font_px, 18);
}

#[test]
fn a_file_that_is_not_utf8_is_backed_up_and_can_be_changed() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("settings.toml");
    let bytes: &[u8] = b"[ui]\nfont_px = 20\n# \xff\xfe\n";
    fs::write(&p, bytes).unwrap();
    let s = FileSettingsStore::open(d.path()).unwrap();
    assert_eq!(s.get().llm.provider, LlmProvider::Ollama);
    assert_eq!(fs::read(d.path().join("settings.toml.bad")).unwrap(), bytes);
    s.patch(SettingsPatch(serde_json::json!({"onboarding": {"step": 3}})))
        .unwrap();
    assert_eq!(
        FileSettingsStore::open(d.path()).unwrap().get().onboarding.step,
        3
    );
}

#[test]
fn concurrent_patches_never_leave_a_stale_file() {
    let d = tempfile::tempdir().unwrap();
    let s = FileSettingsStore::open(d.path()).unwrap();
    for round in 0..40u32 {
        std::thread::scope(|scope| {
            for i in 0..4u32 {
                let s = &s;
                let value = 10 + (round + i) % 8;
                scope.spawn(move || {
                    let patch = match i {
                        0 => serde_json::json!({"ui": {"font_px": value}}),
                        1 => serde_json::json!({"overlay": {"opacity": 40 + value}}),
                        2 => serde_json::json!({"hold_delay_ms": 200 + value}),
                        _ => serde_json::json!({"audio": {"mic_device": format!("mic-{value}")}}),
                    };
                    s.patch(SettingsPatch(patch)).unwrap();
                });
            }
        });
        assert_eq!(
            FileSettingsStore::open(d.path()).unwrap().get(),
            s.get(),
            "round {round}"
        );
    }
}

#[test]
fn a_second_broken_file_keeps_the_first_copy() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("settings.toml");
    for text in ["first = [broken", "second = [broken"] {
        fs::write(&p, text).unwrap();
        FileSettingsStore::open(d.path()).unwrap();
    }
    let mut copies: Vec<String> = fs::read_dir(d.path())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("settings.toml.bad"))
        .map(|e| fs::read_to_string(e.path()).unwrap())
        .collect();
    copies.sort();
    assert_eq!(copies, ["first = [broken", "second = [broken"]);
}

#[cfg(unix)]
#[test]
fn a_broken_file_that_cannot_be_copied_is_not_overwritten() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("settings.toml");
    fs::write(&p, "this is = not [toml").unwrap();
    let mode = |m| fs::set_permissions(d.path(), fs::Permissions::from_mode(m)).unwrap();
    mode(0o500);
    let opened = FileSettingsStore::open(d.path());
    mode(0o700);
    let s = opened.unwrap();
    assert!(s
        .patch(SettingsPatch(serde_json::json!({"ui": {"font_px": 18}})))
        .is_err());
    assert_eq!(fs::read_to_string(&p).unwrap(), "this is = not [toml");
}

fn from_a_newer_version() -> String {
    let d = tempfile::tempdir().unwrap();
    let s = FileSettingsStore::open(d.path()).unwrap();
    s.patch(SettingsPatch(serde_json::json!({
        "llm": {"provider": "lmstudio", "local_model": "invented", "data_collection_deny": true},
        "stt": {"vocab_hints": ["Lowk"]},
        "stealth": {"hide_main": true},
        "audio": {"record_mic": "off"},
    })))
    .unwrap();
    let text = fs::read_to_string(s.path()).unwrap();
    let text = text
        .replace("provider = \"lmstudio\"", "provider = \"mlx\"")
        .replace("data_collection_deny = true", "data_collection_deny = \"strict\"")
        .replace("hide_main = true", "hide_main = \"always\"")
        .replace("record_mic = \"off\"", "record_mic = \"push_to_talk\"");
    format!("{text}\n[[binds]]\naction = \"teleport\"\ntrigger = {{ kind = \"none\" }}\n")
}

#[test]
fn values_from_a_newer_version_cost_only_themselves_and_stay_private() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("settings.toml");
    let text = from_a_newer_version();
    fs::write(&p, &text).unwrap();
    let s = FileSettingsStore::open(d.path()).unwrap();
    let got = s.get();
    assert_eq!(got.stt.vocab_hints, ["Lowk"]);
    assert_eq!(got.llm.local_model, "");
    assert_eq!(got.binds, Settings::default().binds);
    assert_eq!(got.templates.len(), 7);
    assert_eq!(got.llm.provider, LlmProvider::Ollama);
    assert!(got.llm.data_collection_deny);
    assert!(got.stealth.hide_main);
    assert_eq!(got.audio.record_mic, MicMode::Off);
    assert!(s.load_warning().unwrap().contains("llm ignored"));
    assert_eq!(
        fs::read_to_string(d.path().join("settings.toml.bad")).unwrap(),
        text
    );
    assert_eq!(FileSettingsStore::open(d.path()).unwrap().get(), got);

    fs::write(&p, &text).unwrap();
    assert_eq!(s.reload().unwrap().llm.provider, LlmProvider::Ollama);
    assert_eq!(
        fs::read_to_string(d.path().join("settings.toml.bad2")).unwrap(),
        text
    );
}

#[test]
fn only_an_unreadable_privacy_value_is_replaced() {
    let d = tempfile::tempdir().unwrap();
    fs::write(
        d.path().join("settings.toml"),
        "schema_version = 3\n[llm]\npresend = \"smart\"\n[audio]\nrecord_mic = true\n[ui]\nlanguage = \"eo\"\n",
    )
    .unwrap();
    let got = FileSettingsStore::open(d.path()).unwrap().get();
    assert!(!got.llm.presend);
    assert_eq!(got.audio.record_mic, MicMode::On);
    assert_eq!(got.llm.provider, LlmProvider::Ollama);
}

#[test]
fn an_unreadable_section_is_dropped_whole_but_what_was_made_by_hand_stays() {
    let d = tempfile::tempdir().unwrap();
    let s = FileSettingsStore::open(d.path()).unwrap();
    s.patch(SettingsPatch(serde_json::json!({
        "stt": {"vocab_hints": ["Lowk"], "hallucination_phrases": ["invented"], "cloud_vendor": "deepgram", "background_correction": false},
        "ui": {"font_px": 19},
    })))
    .unwrap();
    let mut own = s.get();
    own.binds[0].swallow = !own.binds[0].swallow;
    let mut template = own.templates[0].clone();
    template.id = "mine".into();
    template.names.ru = "Мой".into();
    template.names.en = "Mine".into();
    template.instruction = "invented".into();
    own.templates.push(template);
    s.patch(SettingsPatch(
        serde_json::json!({"binds": own.binds, "templates": own.templates}),
    ))
    .unwrap();
    let saved = s.get();
    let text = fs::read_to_string(s.path())
        .unwrap()
        .replace("cloud_vendor = \"deepgram\"", "cloud_vendor = 7");
    let text = format!(
        "{text}\n[[binds]]\naction = \"teleport\"\ntrigger = {{ kind = \"none\" }}\n\n[[templates]]\nid = 5\n"
    );
    fs::write(s.path(), text).unwrap();
    let got = FileSettingsStore::open(d.path()).unwrap().get();
    assert_eq!(got.stt.vocab_hints, ["Lowk"]);
    assert_eq!(got.stt.hallucination_phrases, ["invented"]);
    assert_eq!(got.stt.cloud_vendor, Settings::default().stt.cloud_vendor);
    assert!(got.stt.background_correction);
    assert_eq!(got.binds, saved.binds);
    assert_eq!(got.templates, saved.templates);
    assert_eq!(got.ui.font_px, 19);
}

#[test]
fn a_dropped_value_is_not_written_back() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("settings.toml");
    fs::write(
        &p,
        "schema_version = 3\n[overlay.positions.main]\nx = 1.0\ny = 2.0\nscreen = \"left\"\n",
    )
    .unwrap();
    for start in 1..=4 {
        let s = FileSettingsStore::open(d.path()).unwrap();
        assert_eq!(s.load_warning().is_some(), start == 1, "start {start}");
    }
    assert!(d.path().join("settings.toml.bad").exists());
    assert!(!d.path().join("settings.toml.bad2").exists());
    assert!(!fs::read_to_string(&p).unwrap().contains("left"));
}

fn nothing_leaves_unasked(got: &Settings) {
    assert_eq!(got.llm.provider, LlmProvider::Ollama);
    assert_eq!(got.llm.base_url, lowk_types::DEFAULT_OPENROUTER_URL);
    assert!(!got.llm.presend);
    assert!(got.llm.data_collection_deny);
    assert_eq!(got.stt.engine, "nemotron-local");
    assert!(!got.stt.retranscribe_cloud);
    assert!(got.stealth.hide_main);
    assert!(!got.stealth.overlay_capture_visible);
    assert_eq!(got.audio.record_mic, MicMode::Off);
    assert_eq!(
        got.audio.start_source(None),
        Target::App("choose a source".into())
    );
}

#[test]
fn broken_toml_loads_with_the_private_values() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("settings.toml"), "this is = not [toml").unwrap();
    let got = FileSettingsStore::open(d.path()).unwrap().get();
    nothing_leaves_unasked(&got);
    assert_eq!(got.templates.len(), 7);
    assert_eq!(FileSettingsStore::open(d.path()).unwrap().get(), got);
}

#[test]
fn a_cloud_provider_picked_after_a_lost_llm_section_is_reached_at_its_own_address() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("settings.toml"), "[llm]\nmodel = 5").unwrap();
    let s = FileSettingsStore::open(d.path()).unwrap();
    let got = s
        .patch(SettingsPatch(
            serde_json::json!({ "llm": { "provider": "openrouter" } }),
        ))
        .unwrap();
    assert_eq!(got.llm.base_url, lowk_types::DEFAULT_OPENROUTER_URL);
}

#[test]
fn a_lost_engine_or_source_does_not_widen_what_is_heard_or_sent() {
    for (text, engine, source) in [
        ("[stt]\nengine = 5", "nemotron-local", Target::WholeSystem),
        (
            "[audio]\nrecord_mic = \"push_to_talk\"",
            "",
            Target::App("choose a source".into()),
        ),
        (
            "[audio.last_source]\nkind = \"window\"",
            "",
            Target::App("choose a source".into()),
        ),
        (
            "[audio.default_source]\nkind = \"app\"\nid = \"invented\"\n[audio.last_source]\nkind = \"window\"",
            "",
            Target::App("invented".into()),
        ),
    ] {
        let d = tempfile::tempdir().unwrap();
        let text = format!("schema_version = 3\n{text}\n");
        fs::write(d.path().join("settings.toml"), &text).unwrap();
        let got = FileSettingsStore::open(d.path()).unwrap().get();
        assert_eq!(got.stt.engine, engine, "{text}");
        assert_eq!(got.audio.start_source(None), source, "{text}");
    }
}

#[test]
fn a_direct_deepseek_settings_file_of_0_1_2_gets_a_deepseek_model_and_keeps_the_openrouter_one() {
    let dir = tempfile::tempdir().unwrap();
    FileSettingsStore::open(dir.path()).unwrap();
    let path = dir.path().join("settings.toml");
    let written = std::fs::read_to_string(&path).unwrap();
    let old = written
        .replace("provider = \"openrouter\"", "provider = \"deepseek\"")
        .replace("[llm.saved_models]\n", "");
    std::fs::write(&path, old).unwrap();

    let store = FileSettingsStore::open(dir.path()).unwrap();
    assert_eq!(store.get().llm.model, "deepseek-flash");
    let back = store
        .patch(SettingsPatch(
            serde_json::json!({ "llm": { "provider": "openrouter" } }),
        ))
        .unwrap();
    assert_eq!(back.llm.model, DEFAULT_LLM_MODEL);
    drop(store);
    let again = FileSettingsStore::open(dir.path()).unwrap();
    assert_eq!(again.get().llm, back.llm);
}

#[test]
fn reloading_a_direct_deepseek_file_replaces_a_name_deepseek_would_reject() {
    let dir = tempfile::tempdir().unwrap();
    let store = FileSettingsStore::open(dir.path()).unwrap();
    store
        .patch(SettingsPatch(
            serde_json::json!({ "llm": { "provider": "deepseek" } }),
        ))
        .unwrap();
    let written = std::fs::read_to_string(store.path()).unwrap();
    let edited = written.replacen("model = \"deepseek-flash\"", "model = \"llama3:8b\"", 1);
    assert_ne!(edited, written);
    std::fs::write(store.path(), edited).unwrap();

    assert_eq!(store.reload().unwrap().llm.model, "deepseek-flash");
    let kept = std::fs::read_to_string(store.path()).unwrap();
    assert!(!kept.contains("llama3:8b"), "the file is rewritten too");
}

#[test]
fn a_user_with_an_own_live_coding_style_can_still_save_styles() {
    let d = tempfile::tempdir().unwrap();
    {
        let s = FileSettingsStore::open(d.path()).unwrap();
        let mut old = s.get();
        old.templates.retain(|t| t.id != "livecode");
        old.templates.push(mine("own", "Лайвкодинг", "Live coding"));
        fs::write(s.path(), toml::to_string(&old).unwrap()).unwrap();
    }
    let s = FileSettingsStore::open(d.path()).unwrap();
    let mut t = TemplateSet::from_settings(&s.get());
    t.upsert(mine("new", "Новый", "New")).unwrap();
    s.set_templates(&t).unwrap();
    assert!(s.get().templates.iter().any(|t| t.id == "livecode"));
}
