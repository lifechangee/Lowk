use lowk_store::*;
use lowk_types::*;
use std::fs;
use std::path::Path;

fn folder_with_card(root: &Path, name: &str, card: &[u8]) -> std::path::PathBuf {
    fs::create_dir_all(root.join(name)).unwrap();
    let path = root.join(name).join("_folder.md");
    fs::write(&path, card).unwrap();
    path
}

fn meta(v: &Vault, path: &str) -> FolderMeta {
    v.folders().unwrap().into_iter().find(|f| f.path == path).unwrap()
}

#[test]
fn a_card_that_cannot_be_read_or_parsed_is_left_alone_and_local_only() {
    let broken: [(&str, &[u8]); 3] = [
        (
            "Truncated",
            b"---\nid: 01J00000000000000000000000\nallow_cloud: false\n",
        ),
        ("Binary", b"---\nallow_cloud: false\ntitle: \xff\xfe\n---\n"),
        ("Empty", b""),
    ];
    let d = tempfile::tempdir().unwrap();
    for (name, card) in broken {
        folder_with_card(d.path(), name, card);
    }
    let v = Vault::open(d.path()).unwrap();
    for (name, card) in broken {
        let f = meta(&v, name);
        assert!(!f.allow_cloud, "{name}");
        assert_eq!(f.title, name);
        assert_eq!(fs::read(d.path().join(name).join("_folder.md")).unwrap(), card);
        let FolderRef::User(id) = f.id.clone() else {
            panic!("{name} has no id")
        };
        assert!(v
            .update_folder(
                &id,
                FolderPatch {
                    allow_cloud: Some(true),
                    ..Default::default()
                }
            )
            .is_err());
        assert_eq!(
            Vault::open(d.path())
                .unwrap()
                .folders()
                .unwrap()
                .iter()
                .filter(|x| x.id == f.id)
                .count(),
            1
        );
    }
}

#[test]
fn only_a_clear_yes_allows_the_cloud() {
    let d = tempfile::tempdir().unwrap();
    let cases = [
        ("False", false),
        ("no", false),
        ("FALSE", false),
        ("off", false),
        ("\"no\"", false),
        ("flase", false),
        ("True", true),
        ("yes", true),
        ("true", true),
    ];
    for (i, (value, _)) in cases.iter().enumerate() {
        let card = format!("---\nid: 01J0000000000000000000000{i}\nallow_cloud: {value}\n---\n");
        folder_with_card(d.path(), &format!("F{i}"), card.as_bytes());
    }
    let v = Vault::open(d.path()).unwrap();
    for (i, (value, allowed)) in cases.iter().enumerate() {
        assert_eq!(meta(&v, &format!("F{i}")).allow_cloud, *allowed, "{value}");
    }
}

#[test]
fn a_folder_without_a_card_still_gets_one() {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir_all(d.path().join("Mine")).unwrap();
    let v = Vault::open(d.path()).unwrap();
    assert!(meta(&v, "Mine").allow_cloud);
    assert!(d.path().join("Mine/_folder.md").is_file());
}

fn local_folder(v: &Vault, title: &str) -> FolderRef {
    v.create_folder(NewFolder {
        title: title.into(),
        allow_cloud: false,
        instructions: String::new(),
    })
    .unwrap()
    .id
}

fn call_in(v: &Vault, folder: FolderRef) -> Ulid {
    let clock = SessionClock {
        t0_mono: 0,
        t0_wall_ms: 0,
    };
    let call = NewCall {
        title: "Invented".into(),
        folder,
        started: "2026-10-19T10:30:12+03:00".into(),
        sources: CallSources {
            me: None,
            system: None,
        },
        stt_engine: None,
        languages: vec![],
        speaker_me: "Me".into(),
        speaker_system: "Them".into(),
        clock: None,
    };
    let w = v.begin_call_with_clock(call, clock).unwrap();
    w.finish_at("2026-10-19T10:31:12+03:00".into()).unwrap().id
}

fn doc_in(v: &Vault, folder: FolderRef) -> Ulid {
    let src = tempfile::tempdir().unwrap();
    let file = src.path().join("notes.txt");
    fs::write(&file, "invented").unwrap();
    v.add_doc(&NewDocument {
        source_path: file.to_string_lossy().into_owned(),
        folder,
        title: None,
        pin: false,
        on_duplicate: DupAction::Reject,
    })
    .unwrap()
    .id
}

fn folder_of(v: &Vault, call: Ulid) -> FolderMeta {
    let folder = v.read_call(&call).unwrap().meta.folder;
    v.folders().unwrap().into_iter().find(|f| f.id == folder).unwrap()
}

fn forget_folder_of(v: &Vault, item: Ulid) {
    let record = v.root().join(format!(".lowk/trash/{item}.trash.json"));
    let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    json.as_object_mut().unwrap().remove("folder");
    fs::write(record, serde_json::to_vec(&json).unwrap()).unwrap();
}

#[test]
fn restoring_into_a_vanished_folder_stays_local_only() {
    for old_record in [false, true] {
        let d = tempfile::tempdir().unwrap();
        let v = Vault::open(d.path()).unwrap();
        let secret = local_folder(&v, "Secret");
        let (a, b, doc) = (
            call_in(&v, secret.clone()),
            call_in(&v, secret.clone()),
            doc_in(&v, secret.clone()),
        );
        for id in [a, b, doc] {
            v.delete(&id).unwrap();
            if old_record {
                forget_folder_of(&v, id);
            }
        }
        fs::remove_dir_all(d.path().join("Secret")).unwrap();
        for id in [a, b, doc] {
            v.restore(&id).unwrap();
        }
        assert!(!folder_of(&v, a).allow_cloud, "old record: {old_record}");
        assert_eq!(folder_of(&v, a).id, folder_of(&v, b).id);
        assert_eq!(v.get_doc(&doc).unwrap().folder, folder_of(&v, a).id);
    }
}

#[test]
fn a_new_folder_with_the_old_name_does_not_receive_local_only_items() {
    let d = tempfile::tempdir().unwrap();
    let v = Vault::open(d.path()).unwrap();
    let secret = local_folder(&v, "Secret");
    let call = call_in(&v, secret.clone());
    v.delete(&call).unwrap();
    fs::remove_dir_all(d.path().join("Secret")).unwrap();
    v.create_folder(NewFolder {
        title: "Secret".into(),
        allow_cloud: true,
        instructions: String::new(),
    })
    .unwrap();
    v.restore(&call).unwrap();
    assert!(!folder_of(&v, call).allow_cloud);
}

#[test]
fn restoring_follows_a_renamed_folder_and_old_records_keep_their_place() {
    let d = tempfile::tempdir().unwrap();
    let v = Vault::open(d.path()).unwrap();
    let secret = local_folder(&v, "Secret");
    let FolderRef::User(fid) = secret.clone() else {
        panic!()
    };
    let call = call_in(&v, secret.clone());
    v.delete(&call).unwrap();
    v.update_folder(
        &fid,
        FolderPatch {
            title: Some("Renamed".into()),
            ..Default::default()
        },
    )
    .unwrap();
    v.restore(&call).unwrap();
    assert_eq!(folder_of(&v, call).id, secret);
    v.delete(&call).unwrap();
    forget_folder_of(&v, call);
    v.restore(&call).unwrap();
    assert_eq!(folder_of(&v, call).id, secret);
}

#[test]
fn a_card_that_is_still_in_icloud_keeps_the_folder_local_only() {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir_all(d.path().join("Away")).unwrap();
    fs::write(d.path().join("Away/._folder.md.icloud"), b"placeholder").unwrap();
    let v = Vault::open(d.path()).unwrap();
    assert!(!meta(&v, "Away").allow_cloud);
    assert!(!d.path().join("Away/_folder.md").exists());
    fs::remove_file(d.path().join("Away/._folder.md.icloud")).unwrap();
    fs::write(
        d.path().join("Away/_folder.md"),
        "---\nid: 01J00000000000000000000000\ntitle: Away\nallow_cloud: true\n---\n",
    )
    .unwrap();
    assert!(meta(&v, "Away").allow_cloud);
}

fn private_call(folder: FolderRef) -> NewCall {
    NewCall {
        title: "Invented".into(),
        folder,
        started: "2026-10-19T10:30:12+03:00".into(),
        sources: CallSources {
            me: None,
            system: None,
        },
        stt_engine: None,
        languages: vec![],
        speaker_me: "Me".into(),
        speaker_system: "Them".into(),
        clock: None,
    }
}

#[test]
fn a_folder_renamed_during_a_call_stays_local_only() {
    for step in ["finish", "asset", "recover"] {
        let d = tempfile::tempdir().unwrap();
        let v = Vault::open(d.path()).unwrap();
        let folder = local_folder(&v, "Private");
        let clock = SessionClock {
            t0_wall_ms: 0,
            t0_mono: 0,
        };
        let mut w = v.begin_call_with_clock(private_call(folder), clock).unwrap();
        let id = w.id();
        let moved = if step == "recover" { ".aside" } else { "Elsewhere" };
        fs::rename(d.path().join("Private"), d.path().join(moved)).unwrap();
        match step {
            "finish" => drop(w.finish().unwrap()),
            "asset" => drop(w.save_asset("shot.png", b"x").unwrap()),
            _ => {
                drop(w);
                Vault::open(d.path()).unwrap().recover_call(&id).unwrap();
            }
        }
        if step == "recover" {
            assert!(!meta(&v, "Private").allow_cloud, "{step}");
        } else {
            assert!(!meta(&v, "Elsewhere").allow_cloud, "{step}");
            assert!(!d.path().join("Private").exists(), "{step}");
        }
    }
}

#[test]
fn a_recreated_folder_is_local_only_and_the_renamed_one_keeps_serving_the_call() {
    for recovered in [false, true] {
        let d = tempfile::tempdir().unwrap();
        let v = Vault::open(d.path()).unwrap();
        let folder = v
            .create_folder(NewFolder {
                title: "Open".into(),
                allow_cloud: true,
                instructions: String::new(),
            })
            .unwrap()
            .id;
        let clock = SessionClock {
            t0_wall_ms: 0,
            t0_mono: 0,
        };
        let w = v
            .begin_call_with_clock(private_call(folder.clone()), clock)
            .unwrap();
        let id = w.id();
        fs::rename(d.path().join("Open"), d.path().join(".aside")).unwrap();
        if recovered {
            drop(w);
            Vault::open(d.path()).unwrap().recover_call(&id).unwrap();
        } else {
            w.finish().unwrap();
        }
        assert!(!meta(&v, "Open").allow_cloud, "recovered {recovered}");
        fs::rename(d.path().join(".aside"), d.path().join("Renamed")).unwrap();
        let renamed = meta(&v, "Renamed");
        assert_eq!(renamed.id, folder);
        assert!(renamed.allow_cloud);
    }
}

#[test]
fn renaming_unsorted_during_a_call_does_not_make_it_local_only() {
    let d = tempfile::tempdir().unwrap();
    let v = Vault::open(d.path()).unwrap();
    let clock = SessionClock {
        t0_wall_ms: 0,
        t0_mono: 0,
    };
    let w = v
        .begin_call_with_clock(private_call(FolderRef::Unsorted), clock)
        .unwrap();
    fs::rename(d.path().join("Unsorted"), d.path().join(".aside")).unwrap();
    w.finish().unwrap();
    assert!(!d.path().join("Unsorted/_folder.md").exists());
}
