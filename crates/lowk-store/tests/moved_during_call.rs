use lowk_store::{CallWriter, Vault};
use lowk_types::*;
use std::fs;
use std::path::{Path, PathBuf};

fn folder(v: &Vault, title: &str, allow_cloud: bool) -> FolderRef {
    v.create_folder(NewFolder {
        title: title.into(),
        allow_cloud,
        instructions: String::new(),
    })
    .unwrap()
    .id
}

fn start(v: &Vault, folder: FolderRef) -> CallWriter {
    let clock = SessionClock {
        t0_mono: 0,
        t0_wall_ms: 0,
    };
    let new = NewCall {
        title: "Talk".into(),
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
        clock: Some(clock),
    };
    v.begin_call_with_clock(new, clock).unwrap()
}

fn say(w: &mut CallWriter, text: &str) {
    w.push(CallEntry::Marker {
        at_s: 1,
        text: text.into(),
    })
    .unwrap();
    w.materialize().unwrap();
}

fn setup() -> (tempfile::TempDir, Vault, FolderRef, CallWriter) {
    let d = tempfile::tempdir().unwrap();
    let v = Vault::open(&d.path().join("vault")).unwrap();
    let f = folder(&v, "Secret", false);
    let mut w = start(&v, f.clone());
    say(&mut w, "first words");
    (d, v, f, w)
}

fn copies(root: &Path, id: Ulid) -> Vec<PathBuf> {
    let mut out = vec![];
    for e in fs::read_dir(root).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            if e.file_name() != ".lowk" {
                out.extend(copies(&p, id));
            }
        } else if p.extension().is_some_and(|x| x == "md")
            && fs::read_to_string(&p).unwrap().contains(&id.to_string())
        {
            out.push(p);
        }
    }
    out
}

fn only_copy(v: &Vault, id: Ulid, under: &str) -> String {
    let found = copies(v.root(), id);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].starts_with(v.root().join(under)), "{found:?}");
    let text = fs::read_to_string(&found[0]).unwrap();
    assert!(
        text.contains("first words") && text.contains("last words"),
        "{text}"
    );
    text
}

fn rename(v: &Vault, from: &str, to: &str) {
    fs::rename(v.root().join(from), v.root().join(to)).unwrap();
}

#[test]
fn a_folder_renamed_mid_call_keeps_one_call() {
    let (_d, v, f, mut w) = setup();
    let id = w.id();
    rename(&v, "Secret", "Renamed");
    say(&mut w, "last words");
    let meta = w.finish().unwrap();
    assert_eq!(meta.folder, f);
    only_copy(&v, id, "Renamed");
    assert!(!v.root().join("Secret").exists());
}

#[test]
fn a_folder_renamed_twice_and_right_before_stop_keeps_one_call() {
    let (_d, v, f, mut w) = setup();
    let id = w.id();
    rename(&v, "Secret", "Second");
    say(&mut w, "last words");
    rename(&v, "Second", "Third");
    let meta = w.finish().unwrap();
    assert_eq!(meta.folder, f);
    only_copy(&v, id, "Third");
    assert!(!v.root().join("Second").exists() && !v.root().join("Secret").exists());
}

#[test]
fn nothing_is_written_into_a_new_folder_that_took_the_old_name() {
    let (_d, v, f, mut w) = setup();
    let id = w.id();
    rename(&v, "Secret", "Renamed");
    folder(&v, "Secret", true);
    say(&mut w, "last words");
    w.save_asset("shot.png", b"x").unwrap();
    let meta = w.finish().unwrap();
    assert_eq!(meta.folder, f);
    only_copy(&v, id, "Renamed");
    let calls = v.root().join("Secret/Calls");
    assert_eq!(fs::read_dir(calls).unwrap().count(), 0);
}

#[test]
fn a_folder_moved_into_another_folder_is_followed() {
    let (_d, v, _f, mut w) = setup();
    let id = w.id();
    folder(&v, "Outer", true);
    rename(&v, "Secret", "Outer/Secret");
    say(&mut w, "last words");
    w.finish().unwrap();
    only_copy(&v, id, "Outer/Secret");
    assert!(!v.root().join("Secret").exists());
}

#[test]
fn a_call_whose_folder_left_the_vault_is_saved_local_only() {
    for name_taken in [false, true] {
        let (d, v, f, mut w) = setup();
        let id = w.id();
        fs::rename(v.root().join("Secret"), d.path().join("outside")).unwrap();
        if name_taken {
            folder(&v, "Secret", true);
        }
        say(&mut w, "last words");
        let meta = w.finish().unwrap();
        assert_ne!(meta.folder, f);
        only_copy(&v, id, if name_taken { "Secret (2)" } else { "Secret" });
        let home = v
            .folders()
            .unwrap()
            .into_iter()
            .find(|m| m.id == meta.folder)
            .unwrap();
        assert!(!home.allow_cloud, "{name_taken}");
    }
}

#[test]
fn a_renamed_call_file_or_calls_folder_keeps_one_call() {
    for calls_dir in [false, true] {
        let (_d, v, f, mut w) = setup();
        let id = w.id();
        let old = v.root().join(w.rel_path());
        if calls_dir {
            rename(&v, "Secret/Calls", "Secret/Old");
        } else {
            fs::rename(&old, old.with_file_name("Mine.md")).unwrap();
        }
        say(&mut w, "last words");
        let meta = w.finish().unwrap();
        assert_eq!(meta.folder, f);
        only_copy(&v, id, "Secret");
        if !calls_dir {
            assert!(meta.path.ends_with("Mine.md"), "{}", meta.path);
        }
    }
}

#[test]
fn a_case_only_rename_keeps_one_call() {
    let (_d, v, f, mut w) = setup();
    let id = w.id();
    rename(&v, "Secret", "SECRET");
    say(&mut w, "last words");
    let meta = w.finish().unwrap();
    assert_eq!(meta.folder, f);
    only_copy(&v, id, "SECRET");
}

#[test]
fn an_in_app_rename_still_works_after_the_folder_was_renamed() {
    let (_d, v, _f, mut w) = setup();
    let id = w.id();
    rename(&v, "Secret", "Renamed");
    v.rename_call(&id, "Better").unwrap();
    say(&mut w, "last words");
    let meta = w.finish().unwrap();
    assert!(meta.path.ends_with("Better.md"), "{}", meta.path);
    only_copy(&v, id, "Renamed");
}

#[test]
fn recovery_after_a_rename_and_a_crash_overwrites_nothing() {
    for occupied in [false, true] {
        let (_d, v, f, mut w) = setup();
        let id = w.id();
        say(&mut w, "last words");
        let old = w.rel_path();
        std::mem::forget(w);
        let root = v.root().to_path_buf();
        drop(v);
        fs::rename(root.join("Secret"), root.join("Renamed")).unwrap();
        if occupied {
            fs::create_dir_all(root.join("Secret/Calls")).unwrap();
            fs::write(root.join(&old), "my own note").unwrap();
        }
        let v = Vault::open(&root).unwrap();
        let meta = v.recover_call(&id).unwrap();
        assert_eq!(meta.folder, f);
        only_copy(&v, id, "Renamed");
        if occupied {
            assert_eq!(fs::read_to_string(root.join(&old)).unwrap(), "my own note");
        }
    }
}

#[test]
fn recovery_of_an_unreadable_call_keeps_the_file_and_the_journal() {
    let (_d, v, f, mut w) = setup();
    let id = w.id();
    say(&mut w, "last words");
    let rel = w.rel_path();
    std::mem::forget(w);
    let mut beside = start(&v, f);
    let other = beside.id();
    say(&mut beside, "other words");
    std::mem::forget(beside);
    let root = v.root().to_path_buf();
    drop(v);
    let path = root.join(&rel);
    let good = fs::read(&path).unwrap();
    let mut mine = good.clone();
    mine.push(0xff);
    fs::write(&path, &mine).unwrap();
    let v = Vault::open(&root).unwrap();

    let recovered = |v: &Vault| -> Vec<Ulid> {
        v.reconcile_recordings()
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect()
    };
    let kept =
        |v: &Vault| -> Vec<Ulid> { v.recoverable_calls().unwrap().into_iter().map(|r| r.id).collect() };
    assert!(v.recover_call(&id).is_err());
    assert_eq!(recovered(&v), [other]);
    assert_eq!(fs::read(&path).unwrap(), mine);
    assert_eq!(kept(&v), [id]);

    fs::write(&path, &good).unwrap();
    let journal = root.join(".lowk/state/live").join(format!("{id}.jsonl"));
    let lines = fs::read_to_string(&journal).unwrap();
    let astray = lines.replace(&format!("\"rel\":\"{rel}\""), "\"rel\":\"Secret\"");
    assert_ne!(astray, lines);
    fs::write(&journal, astray).unwrap();
    assert!(recovered(&v).is_empty());
    assert_eq!(fs::read(&path).unwrap(), good);
    assert_eq!(kept(&v), [id]);

    fs::write(&journal, lines).unwrap();
    assert_eq!(recovered(&v), [id]);
}

#[test]
fn deleting_the_shorter_of_two_copies_never_destroys_the_fuller_one() {
    let d = tempfile::tempdir().unwrap();
    let v = Vault::open(d.path()).unwrap();
    let first = folder(&v, "A short", true);
    let mut w = start(&v, first.clone());
    let id = w.id();
    say(&mut w, "first words");
    let short = v.root().join(w.rel_path());
    let cut = fs::read(&short).unwrap();
    say(&mut w, "last words");
    w.finish().unwrap();
    let full_folder = folder(&v, "B full", false);
    v.move_call(&id, &full_folder).unwrap();
    fs::write(&short, cut).unwrap();

    let meta = v.read_call(&id).unwrap().meta;
    assert_eq!(meta.folder, full_folder);
    let FolderRef::User(first_id) = first else {
        panic!()
    };
    v.delete(&first_id).unwrap();
    v.delete_forever(&first_id).unwrap();
    assert!(v.read_call(&id).unwrap().md.contains("last words"));
}

#[test]
fn a_second_copy_never_overwrites_the_one_already_in_the_trash() {
    let d = tempfile::tempdir().unwrap();
    let v = Vault::open(d.path()).unwrap();
    let mut w = start(&v, FolderRef::Unsorted);
    let id = w.id();
    say(&mut w, "first words");
    let short = v.root().join(w.rel_path());
    let cut = fs::read(&short).unwrap();
    say(&mut w, "last words");
    w.finish().unwrap();
    let full_folder = folder(&v, "Full", false);
    v.move_call(&id, &full_folder).unwrap();
    fs::write(&short, cut).unwrap();

    v.delete(&id).unwrap();
    let _ = v.delete(&id);
    let trashed = copies(&v.root().join(".lowk"), id);
    assert!(
        trashed
            .iter()
            .any(|p| fs::read_to_string(p).unwrap().contains("last words")),
        "{trashed:?}"
    );
    assert_eq!(copies(v.root(), id).len(), 1, "the other copy stays where it was");
}

#[test]
fn purging_the_cut_copy_keeps_the_audio_of_the_one_still_in_the_trash() {
    let d = tempfile::tempdir().unwrap();
    let v = Vault::open(d.path()).unwrap();
    let first = folder(&v, "A short", true);
    let mut w = start(&v, first.clone());
    let id = w.id();
    say(&mut w, "first words");
    let short = v.root().join(w.rel_path());
    let cut = fs::read(&short).unwrap();
    say(&mut w, "last words");
    w.finish().unwrap();
    let audio = v.root().join(format!(".lowk/audio/{id}"));
    fs::create_dir_all(&audio).unwrap();
    let full_folder = folder(&v, "B full", false);
    v.move_call(&id, &full_folder).unwrap();
    fs::write(&short, cut).unwrap();

    v.delete(&id).unwrap();
    let FolderRef::User(first_id) = first else {
        panic!()
    };
    v.delete(&first_id).unwrap();
    v.delete_forever(&first_id).unwrap();
    assert!(audio.is_dir(), "the trashed full call still needs its audio");
    v.delete_forever(&id).unwrap();
    assert!(!audio.exists());
}

fn copy_call(v: &Vault, w: &CallWriter, to: &str) -> PathBuf {
    let dst = v.root().join(to);
    fs::create_dir_all(dst.parent().unwrap()).unwrap();
    fs::copy(v.root().join(w.rel_path()), &dst).unwrap();
    dst
}

#[test]
fn a_copy_in_the_trash_is_never_taken() {
    let (d, v, _f, mut w) = setup();
    let id = w.id();
    let FolderRef::User(spare) = folder(&v, "Zzz", true) else {
        panic!()
    };
    copy_call(&v, &w, "Zzz/Calls/copy.md");
    v.delete(&spare).unwrap();
    fs::rename(v.root().join("Secret"), d.path().join("outside")).unwrap();
    say(&mut w, "last words");
    w.finish().unwrap();
    v.empty_trash().unwrap();
    only_copy(&v, id, "Secret");
}

#[test]
fn a_longer_copy_the_user_made_is_not_overwritten() {
    let (_d, v, _f, mut w) = setup();
    let id = w.id();
    let copy = copy_call(&v, &w, "Secret/Calls/0 copy.md");
    let mut mine = fs::read_to_string(&copy).unwrap();
    mine.push_str("\n[00:00:05] **Me:** a long note that exists nowhere else at all\n");
    fs::write(&copy, &mine).unwrap();
    rename(&v, "Secret", "Renamed");
    say(&mut w, "last words");
    w.finish().unwrap();
    let kept = v.root().join("Renamed/Calls/0 copy.md");
    assert_eq!(fs::read_to_string(&kept).unwrap(), mine);
    assert!(copies(v.root(), id).iter().any(|p| {
        let text = fs::read_to_string(p).unwrap();
        text.contains("first words") && text.contains("last words")
    }));
}

#[test]
fn a_local_only_call_never_goes_on_in_a_cloud_copy() {
    let (_d, v, _f, mut w) = setup();
    let id = w.id();
    folder(&v, "Aaa", true);
    let copy = copy_call(&v, &w, "Aaa/Calls/copy.md");
    let before = fs::read_to_string(&copy).unwrap();
    rename(&v, "Secret", "Zed");
    say(&mut w, "last words");
    let meta = w.finish().unwrap();
    assert_eq!(fs::read_to_string(&copy).unwrap(), before);
    let shown = v.read_call(&id).unwrap();
    assert_eq!(shown.meta.path, meta.path);
    assert!(shown.meta.path.starts_with("Zed/"), "{}", shown.meta.path);
    assert!(shown.md.contains("last words"));
}
