use crate::dirs::{self, Layout, BUNDLE_ID, ROOT_SUBDIRS};
use crate::migrate::{is_link, remove_link};
use std::path::{Path, PathBuf};

pub const SECRET_PROVIDERS: [&str; 3] = ["openrouter", "deepseek", "stt-cloud"];

#[derive(Clone, Debug, Default)]
pub struct Extras {
    pub webview_dirs: Vec<PathBuf>,
    pub local_fallback: Option<PathBuf>,
    pub protected: Vec<PathBuf>,
    pub default_vault: Option<PathBuf>,
}

impl Extras {
    pub fn from_system(protected: Vec<PathBuf>) -> Self {
        let mut webview_dirs = vec![];
        if let Some(b) = directories::BaseDirs::new() {
            webview_dirs.push(b.data_local_dir().join(BUNDLE_ID));
            webview_dirs.push(b.data_dir().join(BUNDLE_ID));
        }
        Self {
            webview_dirs,
            local_fallback: dirs::local_fallback(),
            protected,
            default_vault: dirs::default_vault(),
        }
    }
}

#[derive(Debug, Default)]
pub struct Report {
    pub removed: Vec<PathBuf>,
    pub kept: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
}

pub fn targets(l: &Layout, x: &Extras) -> Vec<PathBuf> {
    let mut t = vec![l.app_data.clone()];
    t.extend(dirs::owned(&l.data_root));
    t.extend(x.webview_dirs.iter().cloned());
    t.extend(x.local_fallback.iter().cloned());
    let mut seen: Vec<PathBuf> = vec![];
    for p in t {
        if !seen.contains(&p) {
            seen.push(p);
        }
    }
    seen
}

fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

pub fn purge(l: &Layout, x: &Extras, delete_secret: &mut dyn FnMut(&str) -> Result<(), String>) -> Report {
    let mut r = Report::default();
    for t in targets(l, x) {
        if let Some(v) = x.protected.iter().find(|v| overlaps(&t, v)) {
            tracing::warn!(dir = %t.display(), vault = %v.display(), "purge: a folder overlaps the vault, kept");
            r.kept.push(t);
            continue;
        }
        if t.parent()
            .is_some_and(|p| p != l.data_root && p.starts_with(&l.data_root) && is_link(p))
        {
            r.kept.push(t);
            continue;
        }
        if !t.exists() && !is_link(&t) {
            continue;
        }
        let removed = if is_link(&t) {
            remove_link(&t)
        } else if t.is_dir() {
            std::fs::remove_dir_all(&t)
        } else {
            std::fs::remove_file(&t)
        };
        match removed {
            Ok(()) => r.removed.push(t),
            Err(e) => r.failed.push((t, e.to_string())),
        }
    }
    let emptied = ROOT_SUBDIRS.iter().map(|s| l.data_root.join(s));
    for d in emptied.chain([l.data_root.clone()]) {
        if d.is_dir() && !is_link(&d) && !x.protected.iter().any(|v| overlaps(&d, v)) {
            match std::fs::remove_dir(&d) {
                Ok(()) => r.removed.push(d),
                Err(_) => r.kept.push(d),
            }
        }
    }
    if let Some(v) = &x.default_vault {
        if v.is_dir() {
            match std::fs::remove_dir(v) {
                Ok(()) => r.removed.push(v.clone()),
                Err(_) => r.kept.push(v.clone()),
            }
        }
    }
    for p in SECRET_PROVIDERS {
        if let Err(e) = delete_secret(p) {
            r.failed.push((PathBuf::from(format!("credential:{p}")), e));
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn touch(p: &Path) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"x").unwrap();
    }

    fn setup() -> (tempfile::TempDir, Layout, Extras) {
        let t = tempfile::tempdir().unwrap();
        let l = Layout::new(t.path().join("roaming/Lowk"), t.path().join("Programs/Lowk/data"));
        let x = Extras {
            webview_dirs: vec![
                t.path().join("local").join(BUNDLE_ID),
                t.path().join("roaming").join(BUNDLE_ID),
            ],
            local_fallback: Some(t.path().join("local/Lowk")),
            protected: vec![t.path().join("Documents/Lowk")],
            default_vault: Some(t.path().join("Documents/Lowk")),
        };
        (t, l, x)
    }

    #[test]
    fn purge_covers_every_path_the_app_writes() {
        let (t, l, x) = setup();
        let paths = l.written_paths();
        for p in &paths {
            if p.extension().is_some() {
                touch(p);
            }
        }
        for d in [l.models(), l.engines(), l.logs()] {
            std::fs::create_dir_all(&d).unwrap();
        }
        touch(&l.models().join("embedder/file.bin"));
        touch(&l.engines().join("lowk-stt-worker"));
        for w in &x.webview_dirs {
            touch(&w.join("EBWebView/Default/Local Storage/x"));
        }
        touch(&x.local_fallback.clone().unwrap().join("models/m.bin"));
        let notes = t.path().join("Documents/Lowk/note.md");
        touch(&notes);

        let mut gone = vec![];
        let rep = purge(&l, &x, &mut |p| {
            gone.push(p.to_string());
            Ok(())
        });
        assert!(rep.failed.is_empty(), "{:?}", rep.failed);
        for p in &paths {
            assert!(!p.exists(), "{} survived the purge", p.display());
        }
        for w in &x.webview_dirs {
            assert!(!w.exists());
        }
        assert!(!l.data_root.exists(), "empty data root is removed");
        assert!(!x.local_fallback.unwrap().exists());
        assert_eq!(gone, SECRET_PROVIDERS);
        assert!(notes.exists(), "the vault is never touched");
    }

    #[test]
    fn custom_data_root_keeps_foreign_files() {
        let (t, mut l, x) = setup();
        l.data_root = t.path().join("D/LowkModels");
        touch(&l.models().join("embedder/m.bin"));
        touch(&l.data_root.join("mine.txt"));
        purge(&l, &x, &mut |_| Ok(()));
        assert!(!l.models().exists());
        assert!(
            l.data_root.join("mine.txt").exists(),
            "only Lowk's own folders are removed"
        );
    }

    #[test]
    fn custom_data_root_keeps_the_users_own_folders_of_the_same_names() {
        let (t, mut l, x) = setup();
        l.data_root = t.path().join("D/Stuff");
        let ours = [
            l.models().join("nemotron-local/model.bin"),
            l.models().join("embedder/model.gguf.part"),
            l.engines().join("lowk-stt-worker"),
            l.log_file(),
            l.prev_log_file(),
        ];
        let theirs = [
            l.models().join("mine/car.obj"),
            l.engines().join("v8.txt"),
            l.logs().join("diary.txt"),
        ];
        ours.iter().chain(&theirs).for_each(|p| touch(p));
        let rep = purge(&l, &x, &mut |_| Ok(()));
        assert!(rep.failed.is_empty(), "{:?}", rep.failed);
        for p in &theirs {
            assert!(p.exists(), "{} was removed", p.display());
        }
        for p in &ours {
            assert!(!p.exists(), "{} survived", p.display());
        }
    }

    #[cfg(unix)]
    #[test]
    fn purge_never_deletes_through_a_link() {
        let (t, mut l, x) = setup();
        l.data_root = t.path().join("D/Stuff");
        let outside = t.path().join("disk/embedder/m.gguf");
        touch(&outside);
        fs::create_dir_all(&l.data_root).unwrap();
        std::os::unix::fs::symlink(t.path().join("disk"), l.models()).unwrap();
        fs::create_dir_all(l.engines()).unwrap();
        std::os::unix::fs::symlink(t.path().join("disk"), l.engines().join("lowk-linked")).unwrap();
        let rep = purge(&l, &x, &mut |_| Ok(()));
        assert!(rep.failed.is_empty(), "{:?}", rep.failed);
        assert!(outside.exists());
        assert!(fs::symlink_metadata(l.engines().join("lowk-linked")).is_err());
    }

    #[test]
    fn empty_default_vault_goes_non_empty_stays() {
        let (t, l, x) = setup();
        let v = t.path().join("Documents/Lowk");
        fs::create_dir_all(&v).unwrap();
        let rep = purge(&l, &x, &mut |_| Ok(()));
        assert!(!v.exists() && rep.removed.contains(&v));
        touch(&v.join("a.md"));
        purge(&l, &x, &mut |_| Ok(()));
        assert!(v.join("a.md").exists());
    }

    #[test]
    fn a_root_inside_the_vault_is_left_alone() {
        let (t, mut l, x) = setup();
        l.data_root = t.path().join("Documents/Lowk/.lowk-data");
        touch(&l.models().join("embedder/m.bin"));
        let rep = purge(&l, &x, &mut |_| Ok(()));
        assert!(l.models().join("embedder/m.bin").exists());
        assert!(rep.kept.contains(&l.models().join("embedder")));
    }

    #[test]
    fn keychain_failures_are_reported_not_fatal() {
        let (_t, l, x) = setup();
        let rep = purge(&l, &x, &mut |_| Err("locked".into()));
        assert_eq!(rep.failed.len(), SECRET_PROVIDERS.len());
    }
}
