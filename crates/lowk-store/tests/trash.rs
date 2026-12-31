use lowk_store::*;
use lowk_types::*;
use std::fs;
use std::path::PathBuf;

fn call(v: &Vault) -> (Ulid, PathBuf, PathBuf) {
    let clock = SessionClock {
        t0_mono: 0,
        t0_wall_ms: 0,
    };
    let new = NewCall {
        title: "Invented".into(),
        folder: FolderRef::Unsorted,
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
    let w = v.begin_call_with_clock(new, clock).unwrap();
    let id = w.finish_at("2026-10-19T10:31:12+03:00".into()).unwrap().id;
    let md = v.root().join(v.read_call(&id).unwrap().meta.path);
    let assets = md.with_extension("assets");
    fs::create_dir_all(&assets).unwrap();
    fs::write(assets.join("shot.png"), b"invented").unwrap();
    let audio = v.root().join(format!(".lowk/audio/{id}"));
    fs::create_dir_all(&audio).unwrap();
    fs::write(audio.join("me.wav"), b"invented").unwrap();
    (id, md, audio)
}

fn open() -> (tempfile::TempDir, Vault) {
    let d = tempfile::tempdir().unwrap();
    let v = Vault::open(d.path()).unwrap();
    (d, v)
}

fn record_without_moving(v: &Vault, id: Ulid, md: &std::path::Path) {
    let name = md.file_name().unwrap().to_string_lossy();
    let rel = md.strip_prefix(v.root()).unwrap().to_string_lossy();
    let json = serde_json::json!({
        "id": id, "kind": "call", "title": "Invented", "orig_path": rel,
        "deleted_at": "2026-10-19T11:00:00Z", "names": [name]
    });
    fs::write(
        v.root().join(format!(".lowk/trash/{id}.trash.json")),
        json.to_string(),
    )
    .unwrap();
}

#[test]
fn a_delete_that_stops_halfway_stays_listed_and_restores() {
    let (_d, v) = open();
    let (id, md, _) = call(&v);
    let assets = md.with_extension("assets");
    let tdir = v.root().join(format!(".lowk/trash/{id}"));
    let blocker = tdir.join(assets.file_name().unwrap());
    let viewer = cfg!(windows).then(|| fs::File::open(assets.join("shot.png")).unwrap());
    if viewer.is_none() {
        fs::create_dir_all(&tdir).unwrap();
        fs::write(&blocker, b"in the way").unwrap();
    }
    assert!(v.delete(&id).is_err());
    assert_eq!(v.trash_items().unwrap().len(), 1);
    v.restore(&id).unwrap();
    assert!(md.is_file() && md.with_extension("assets").join("shot.png").is_file());
    assert!(v.trash_items().unwrap().is_empty());
    assert_eq!(blocker.is_file(), viewer.is_none());
}

#[test]
fn a_record_whose_files_never_moved_costs_nothing() {
    for restore in [false, true] {
        let (_d, v) = open();
        let (id, md, audio) = call(&v);
        record_without_moving(&v, id, &md);
        if restore {
            v.restore(&id).unwrap();
        } else {
            assert_eq!(v.empty_trash().unwrap(), 1);
        }
        assert!(md.is_file(), "restore: {restore}");
        assert!(audio.join("me.wav").is_file(), "restore: {restore}");
        assert!(v.trash_items().unwrap().is_empty());
    }
    let (_d, v) = open();
    let (id, md, audio) = call(&v);
    record_without_moving(&v, id, &md);
    v.delete_forever(&id).unwrap();
    assert!(md.is_file() && audio.join("me.wav").is_file());
}

#[test]
fn emptying_removes_only_listed_items() {
    let (_d, v) = open();
    let (id, _, audio) = call(&v);
    v.delete(&id).unwrap();
    let orphan = v.root().join(".lowk/trash/orphan/left-behind.md");
    fs::create_dir_all(orphan.parent().unwrap()).unwrap();
    fs::write(&orphan, "invented").unwrap();
    assert_eq!(v.empty_trash().unwrap(), 1);
    assert!(orphan.is_file());
    assert!(!audio.exists() && !v.root().join(format!(".lowk/trash/{id}")).exists());
}

#[test]
fn a_document_delete_that_stops_halfway_restores_with_its_original() {
    let (_d, v) = open();
    let src = tempfile::tempdir().unwrap();
    fs::write(src.path().join("notes.txt"), "invented").unwrap();
    let doc = v
        .add_doc(&NewDocument {
            source_path: src.path().join("notes.txt").to_string_lossy().into_owned(),
            folder: FolderRef::Unsorted,
            title: None,
            pin: false,
            on_duplicate: DupAction::Reject,
        })
        .unwrap();
    let blocker = v.root().join(format!(".lowk/trash/{}/notes.txt", doc.id));
    fs::create_dir_all(blocker.join("in the way")).unwrap();
    assert!(v.delete(&doc.id).is_err());
    assert_eq!(v.trash_items().unwrap().len(), 1);
    v.restore(&doc.id).unwrap();
    let back = v.get_doc(&doc.id).unwrap();
    assert_eq!(back.original_path, doc.original_path);
    assert!(v.root().join(&back.original_path).is_file());
}

fn refused(v: &Vault, id: Ulid, hidden: &std::path::Path) {
    let e = v.restore(&id).expect_err("restored from nowhere");
    let looked_in = v.root().join(format!(".lowk/trash/{id}"));
    assert_eq!(e.params.get("path").map(PathBuf::from), Some(looked_in));
    assert_eq!(v.trash_items().unwrap().len(), 1, "{}", hidden.display());
    assert!(hidden.exists());
}

fn rename_in_trash(v: &Vault, id: Ulid, name: &std::ffi::OsStr) -> PathBuf {
    let tdir = v.root().join(format!(".lowk/trash/{id}"));
    let moved = tdir.join(format!("conflict {}", name.to_string_lossy()));
    fs::rename(tdir.join(name), &moved).unwrap();
    moved
}

#[test]
fn a_call_that_is_not_where_the_record_says_stays_in_the_trash() {
    for part in ["md", "assets"] {
        let (_d, v) = open();
        let (id, md, _) = call(&v);
        v.delete(&id).unwrap();
        let hidden = rename_in_trash(&v, id, md.with_extension(part).file_name().unwrap());
        refused(&v, id, &hidden);
    }
}

#[test]
fn a_folder_that_is_not_where_the_record_says_stays_in_the_trash() {
    let (_d, v) = open();
    let folder = v
        .create_folder(NewFolder {
            title: "Invented".into(),
            allow_cloud: true,
            instructions: String::new(),
        })
        .unwrap();
    let FolderRef::User(id) = folder.id else { panic!() };
    v.delete(&id).unwrap();
    let hidden = rename_in_trash(&v, id, "Invented".as_ref());
    refused(&v, id, &hidden);
}

#[test]
fn a_document_that_is_not_where_the_record_says_stays_in_the_trash() {
    for part in ["notes.md", "notes.txt"] {
        let (_d, v) = open();
        let src = tempfile::tempdir().unwrap();
        fs::write(src.path().join("notes.txt"), "invented").unwrap();
        let doc = v
            .add_doc(&NewDocument {
                source_path: src.path().join("notes.txt").to_string_lossy().into_owned(),
                folder: FolderRef::Unsorted,
                title: None,
                pin: false,
                on_duplicate: DupAction::Reject,
            })
            .unwrap();
        v.delete(&doc.id).unwrap();
        let hidden = rename_in_trash(&v, doc.id, part.as_ref());
        refused(&v, doc.id, &hidden);
    }
}
