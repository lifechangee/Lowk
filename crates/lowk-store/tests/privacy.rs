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
