use lowk_store::*;
use lowk_types::*;
use std::fs;
use std::path::{Path, PathBuf};

fn vault_with(content: &str) -> (tempfile::TempDir, Vault, Ulid, Ulid) {
    let d = tempfile::tempdir().unwrap();
    let v = Vault::open(d.path()).unwrap();
    let src = tempfile::tempdir().unwrap();
    fs::write(src.path().join("notes.txt"), content).unwrap();
    let doc = v
        .add_doc(&NewDocument {
            source_path: src.path().join("notes.txt").to_string_lossy().into_owned(),
            folder: FolderRef::Unsorted,
            title: None,
            pin: false,
            on_duplicate: DupAction::Reject,
        })
        .unwrap();
    let md = d.path().join(&doc.md_path);
    let text = fs::read_to_string(&md).unwrap();
    fs::write(&md, format!("{text}\n![[notes.assets/page.png]]\n")).unwrap();
    fs::create_dir_all(md.with_extension("assets")).unwrap();
    fs::write(md.with_extension("assets").join("page.png"), content).unwrap();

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
    let call = w.finish_at("2026-10-19T10:31:12+03:00".into()).unwrap().id;
    let md = call_path(&v, call);
    let stem = md.file_stem().unwrap().to_string_lossy().into_owned();
    let text = fs::read_to_string(&md).unwrap();
    fs::write(&md, format!("{text}\n![[{stem}.assets/shot.png]]\n")).unwrap();
    fs::create_dir_all(md.with_extension("assets")).unwrap();
    fs::write(md.with_extension("assets").join("shot.png"), content).unwrap();
    fs::write(md.with_extension("m4a"), content).unwrap();
    (d, v, doc.id, call)
}

fn call_path(v: &Vault, id: Ulid) -> PathBuf {
    v.root().join(v.read_call(&id).unwrap().meta.path)
}

fn linked(md: &Path) -> String {
    let text = fs::read_to_string(md).unwrap();
    let link = text.split("![[").nth(1).unwrap().split("]]").next().unwrap();
    fs::read_to_string(md.parent().unwrap().join(link)).unwrap()
}

fn read(v: &Vault, rel: &str) -> String {
    fs::read_to_string(v.root().join(rel)).unwrap()
}

#[test]
fn a_name_clash_renames_a_text_and_its_files_as_one() {
    let (_a, source, doc, call) = vault_with("theirs");
    let (_b, target, my_doc, my_call) = vault_with("mine");
    assert_eq!(
        call_path(&source, call).file_name(),
        call_path(&target, my_call).file_name()
    );
    target.import_vault(source.root()).unwrap();

    for (id, expected) in [(doc, "theirs"), (my_doc, "mine")] {
        let d = target.get_doc(&id).unwrap();
        assert_eq!(read(&target, &d.original_path), expected);
        assert_eq!(linked(&target.root().join(&d.md_path)), expected);
    }
    for (id, expected) in [(call, "theirs"), (my_call, "mine")] {
        let md = call_path(&target, id);
        assert_eq!(linked(&md), expected);
        assert_eq!(fs::read_to_string(md.with_extension("m4a")).unwrap(), expected);
    }
}

#[test]
fn importing_the_same_vault_again_adds_nothing() {
    let (_a, source, ..) = vault_with("theirs");
    let d = tempfile::tempdir().unwrap();
    let target = Vault::open(d.path()).unwrap();
    target.import_vault(source.root()).unwrap();
    assert_eq!(target.import_vault(source.root()).unwrap().files_copied, 0);
}

fn put(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

#[test]
fn a_clashing_import_changes_nothing_but_what_must_point_elsewhere() {
    let id = "01J00000000000000000000001";
    let call = |who: &str| {
        [
            format!("---\r\ntype: call\r\nid: {id}\r\n---\r\n{who} ").into_bytes(),
            b"\xff\xfe\r\nplain\r\n".to_vec(),
        ]
        .concat()
    };
    let doc = |who: &str| {
        format!("---\r\ntype: doc\r\nid: 01J00000000000000000000002\r\nsource: n.txt\r\n---\r\n{who}\r\n![[n.assets/p.png]]\r\n")
    };
    let (source, target) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    for (root, who) in [(&source, "theirs"), (&target, "mine")] {
        put(&root.path().join("Unsorted/Calls/c.md"), &call(who));
        put(&root.path().join("Unsorted/Docs/n.md"), doc(who).as_bytes());
        put(&root.path().join("Unsorted/Docs/n.txt"), who.as_bytes());
        put(&root.path().join("Unsorted/Docs/n.assets/p.png"), who.as_bytes());
    }
    let v = Vault::open(target.path()).unwrap();
    v.import_vault(source.path()).unwrap();

    let copy = fs::read(target.path().join("Unsorted/Calls/c (2).md")).unwrap();
    let new_id = v
        .calls_in(&FolderRef::Unsorted)
        .unwrap()
        .into_iter()
        .map(|c| c.id.to_string())
        .find(|c| c != id);
    let marker = format!("id: {}", new_id.as_deref().unwrap_or(id));
    let at = copy
        .windows(marker.len())
        .position(|w| w == marker.as_bytes())
        .expect("new id line");
    let mut expected = call("theirs");
    expected[at..at + marker.len()].copy_from_slice(marker.as_bytes());
    assert_eq!(copy, expected);
    assert_ne!(marker, format!("id: {id}"));

    let text = fs::read_to_string(target.path().join("Unsorted/Docs/n (2).md")).unwrap();
    let new_doc_id = text.split("id: ").nth(1).unwrap().split("\r\n").next().unwrap();
    assert_eq!(
        text,
        doc("theirs")
            .replace("01J00000000000000000000002", new_doc_id)
            .replace("source: n.txt", "source: n (2).txt")
            .replace("![[n.assets/", "![[n (2).assets/")
    );
}

#[cfg(unix)]
#[test]
fn an_import_that_fails_halfway_leaves_no_folder_open_to_the_cloud() {
    use std::os::unix::fs::PermissionsExt;
    for broken in ["Calls/a.bin", "Calls/a.md", "_folder.md"] {
        let (source, target) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        put(
            &source.path().join("Private/_folder.md"),
            b"---\nid: 01J00000000000000000000003\nallow_cloud: false\n---\n",
        );
        put(&source.path().join("Private/Calls/a.bin"), b"x");
        put(&source.path().join("Private/Calls/a.md"), b"x");
        let locked = source.path().join("Private").join(broken);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let v = Vault::open(target.path()).unwrap();
        assert!(v.import_vault(source.path()).is_err(), "{broken}");
        let folders = v.folders().unwrap();
        let got = folders.iter().find(|f| f.path == "Private");
        assert!(got.is_none_or(|f| !f.allow_cloud), "{broken}");
    }
}

#[cfg(unix)]
#[test]
fn an_unfinished_folder_export_never_looks_finished_and_can_be_retried() {
    use std::os::unix::fs::PermissionsExt;
    for existing_empty in [false, true] {
        let (source, out) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let v = Vault::open(source.path()).unwrap();
        put(&source.path().join("Unsorted/Calls/a.md"), b"a");
        put(&source.path().join("Unsorted/Calls/z.md"), b"z");
        let dest = out.path().join("copy");
        if existing_empty {
            fs::create_dir(&dest).unwrap();
        }
        let locked = source.path().join("Unsorted/Calls/z.md");
        let mode = |m| fs::set_permissions(&locked, fs::Permissions::from_mode(m)).unwrap();
        mode(0o000);
        assert!(v.export_vault(&dest, false).is_err());
        let left: Vec<_> = fs::read_dir(out.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left.len(), usize::from(existing_empty), "{left:?}");
        assert!(!existing_empty || fs::read_dir(&dest).unwrap().next().is_none());
        mode(0o644);
        put(
            &out.path().join(".copy.lowk-unfinished/old.md"),
            b"from a killed export",
        );
        v.export_vault(&dest, false).unwrap();
        assert_eq!(fs::read(dest.join("Unsorted/Calls/z.md")).unwrap(), b"z");
        assert!(!dest.join("old.md").exists());
        assert_eq!(fs::read_dir(out.path()).unwrap().count(), 1);
        assert!(
            v.export_vault(&dest, false).is_err(),
            "a finished copy is not overwritten"
        );
    }
}
