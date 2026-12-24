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
