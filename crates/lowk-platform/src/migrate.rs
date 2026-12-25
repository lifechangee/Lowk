use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const CHUNK: usize = 1 << 20;

#[derive(Debug)]
pub enum MigrateError {
    Cancelled,
    NoSpace { need: u64, free: u64 },
    Io(io::Error),
    Mismatch(PathBuf),
}

impl std::fmt::Display for MigrateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => write!(f, "cancelled"),
            Self::NoSpace { need, free } => write!(f, "not enough space: need {need} bytes, {free} free"),
            Self::Io(e) => write!(f, "{e}"),
            Self::Mismatch(p) => write!(f, "verification failed for {}", p.display()),
        }
    }
}
impl From<io::Error> for MigrateError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

pub fn dir_size(p: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(p) else {
        return fs::metadata(p)
            .map(|m| if m.is_file() { m.len() } else { 0 })
            .unwrap_or(0);
    };
    rd.flatten()
        .map(|e| {
            let p = e.path();
            if p.is_dir() {
                dir_size(&p)
            } else {
                e.metadata().map(|m| m.len()).unwrap_or(0)
            }
        })
        .sum()
}

pub fn movable_size(root: &Path) -> u64 {
    crate::dirs::movable(root).iter().map(|p| dir_size(p)).sum()
}

pub fn free_bytes(p: &Path) -> u64 {
    let mut probe = p.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    let probe = fs::canonicalize(&probe).unwrap_or(probe);
    let disks = sysinfo::Disks::new_with_refreshed_list();
    disks
        .list()
        .iter()
        .filter(|d| probe.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| d.available_space())
        .unwrap_or(u64::MAX)
}

pub(crate) fn is_link(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

pub(crate) fn remove_link(p: &Path) -> io::Result<()> {
    fs::remove_file(p).or_else(|_| fs::remove_dir(p))
}

#[derive(Default)]
struct Source {
    files: Vec<(PathBuf, bool)>,
    links: Vec<PathBuf>,
}

impl Source {
    fn collect(&mut self, p: &Path, linked: bool) -> io::Result<()> {
        if !p.exists() {
            return Ok(());
        }
        let link = is_link(p);
        if link && !linked {
            self.links.push(p.to_path_buf());
        }
        let linked = linked || link;
        if p.is_dir() {
            for e in fs::read_dir(p)? {
                self.collect(&e?.path(), linked)?;
            }
        } else {
            self.files.push((p.to_path_buf(), !linked));
        }
        Ok(())
    }
}

fn same_content(a: &Path, b: &Path) -> io::Result<bool> {
    if fs::metadata(a)?.len() != fs::metadata(b)?.len() {
        return Ok(false);
    }
    let (mut fa, mut fb) = (File::open(a)?, File::open(b)?);
    let (mut ba, mut bb) = (vec![0u8; CHUNK], vec![0u8; CHUNK]);
    loop {
        let n = fa.read(&mut ba)?;
        if n == 0 {
            return Ok(true);
        }
        fb.read_exact(&mut bb[..n])?;
        if ba[..n] != bb[..n] {
            return Ok(false);
        }
    }
}

fn copy_file(
    src: &Path,
    dst: &Path,
    cancel: &AtomicBool,
    tick: &mut dyn FnMut(u64),
) -> Result<(), MigrateError> {
    if let Some(d) = dst.parent() {
        fs::create_dir_all(d)?;
    }
    let part = dst.with_extension("lowk-part");
    let mut r = File::open(src)?;
    let mut w = File::create(&part)?;
    let mut buf = vec![0u8; CHUNK];
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(w);
            let _ = fs::remove_file(&part);
            return Err(MigrateError::Cancelled);
        }
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        w.write_all(&buf[..n])?;
        tick(n as u64);
    }
    w.sync_all()?;
    drop(w);
    fs::rename(&part, dst)?;
    if !same_content(src, dst)? {
        let _ = fs::remove_file(dst);
        return Err(MigrateError::Mismatch(src.to_path_buf()));
    }
    Ok(())
}

#[derive(Debug, Default)]
pub struct Moved {
    pub bytes: u64,
    pub leftovers: Vec<PathBuf>,
}

pub fn move_root(
    from: &Path,
    to: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<Moved, MigrateError> {
    let total = movable_size(from);
    let free = free_bytes(to);
    let need = total + total / 20;
    if free < need {
        return Err(MigrateError::NoSpace { need, free });
    }
    fs::create_dir_all(to)?;
    let entries = crate::dirs::movable(from);
    let under_link = |e: &Path| e.parent().is_some_and(is_link);
    let mut source = Source::default();
    for e in &entries {
        source.collect(e, under_link(e))?;
    }
    let target = |p: &Path| to.join(p.strip_prefix(from).unwrap_or(p));
    let mut done = 0u64;
    for (f, _) in &source.files {
        let dst = target(f);
        if dst.is_file() && same_content(f, &dst).unwrap_or(false) {
            done += fs::metadata(f)?.len();
            progress(done, total);
            continue;
        }
        copy_file(f, &dst, cancel, &mut |n| {
            done += n;
            progress(done, total);
        })?;
    }
    let elsewhere = |p: &Path| fs::canonicalize(p).ok() != fs::canonicalize(target(p)).ok();
    for (f, _) in source.files.iter().filter(|(f, own)| *own && elsewhere(f)) {
        let _ = fs::remove_file(f);
    }
    for l in source.links.iter().filter(|l| elsewhere(l)) {
        let _ = remove_link(l);
    }
    for e in entries.iter().filter(|e| !under_link(e)) {
        remove_empty_dirs(e);
        if let Some(parent) = e.parent() {
            let _ = fs::remove_dir(parent);
        }
    }
    progress(total, total);
    Ok(Moved {
        bytes: total,
        leftovers: entries.into_iter().filter(|e| e.exists()).collect(),
    })
}

fn remove_empty_dirs(dir: &Path) {
    if is_link(dir) {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        remove_empty_dirs(&e.path());
    }
    let _ = fs::remove_dir(dir);
}

#[derive(Debug, PartialEq, Eq)]
pub enum FirstRun {
    Configured,
    Fresh,
    Migrated,
    KeptInPlace,
}

pub fn first_run(
    app_data: &Path,
    default_root: &Path,
    progress: &mut dyn FnMut(u64, u64),
) -> (FirstRun, PathBuf) {
    if crate::dirs::read_pointer(app_data).is_some() {
        let r = crate::dirs::read_pointer(app_data).unwrap_or_else(|| default_root.to_path_buf());
        return (FirstRun::Configured, r);
    }
    let legacy_bytes = movable_size(app_data);
    if default_root == app_data || legacy_bytes == 0 {
        let _ = crate::dirs::write_pointer(app_data, default_root);
        return (FirstRun::Fresh, default_root.to_path_buf());
    }
    let cancel = AtomicBool::new(false);
    match move_root(app_data, default_root, &cancel, progress) {
        Ok(_) => {
            let _ = crate::dirs::write_pointer(app_data, default_root);
            (FirstRun::Migrated, default_root.to_path_buf())
        }
        Err(e) => {
            tracing::warn!(
                models_dir = %app_data.display(),
                %e,
                "data migration skipped, models stay in place"
            );
            let _ = crate::dirs::write_pointer(app_data, app_data);
            (FirstRun::KeptInPlace, app_data.to_path_buf())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(p: &Path, body: &[u8]) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let old = t.path().join("old");
        let new = t.path().join("new");
        put(
            &old.join("models/whisper-turbo-local/ggml.bin"),
            &vec![7u8; 3 * CHUNK + 5],
        );
        put(&old.join("models/embedder/m.gguf"), b"embedder");
        put(&old.join("engines/lowk-stt-worker.exe"), b"exe");
        put(&old.join("logs/lowk.log"), b"log");
        (t, old, new)
    }

    #[test]
    fn move_copies_verifies_and_deletes_old() {
        let (_t, old, new) = fixture();
        let mut last = (0, 0);
        let m = move_root(&old, &new, &AtomicBool::new(false), &mut |d, t| last = (d, t)).unwrap();
        assert_eq!(last.0, last.1);
        assert_eq!(m.bytes, (3 * CHUNK + 5 + 8 + 3) as u64);
        assert!(m.leftovers.is_empty());
        assert_eq!(fs::read(new.join("models/embedder/m.gguf")).unwrap(), b"embedder");
        assert_eq!(
            fs::metadata(new.join("models/whisper-turbo-local/ggml.bin"))
                .unwrap()
                .len(),
            (3 * CHUNK + 5) as u64
        );
        assert!(!old.join("models").exists() && !old.join("engines").exists());
        assert!(old.join("logs/lowk.log").exists(), "logs are not moved");
    }

    #[test]
    fn cancel_keeps_the_old_files() {
        let (_t, old, new) = fixture();
        let r = move_root(&old, &new, &AtomicBool::new(true), &mut |_, _| {});
        assert!(matches!(r, Err(MigrateError::Cancelled)));
        assert!(old.join("models/whisper-turbo-local/ggml.bin").exists());
        assert!(!new.join("models/whisper-turbo-local/ggml.bin").exists());
    }

    #[test]
    fn resumes_over_a_partial_copy() {
        let (_t, old, new) = fixture();
        put(&new.join("models/embedder/m.gguf"), b"embedder");
        move_root(&old, &new, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert!(new.join("models/whisper-turbo-local/ggml.bin").exists());
    }

    #[test]
    fn first_run_migrates_legacy_models_and_persists_the_root() {
        let (_t, old, new) = fixture();
        let (r, root) = first_run(&old, &new, &mut |_, _| {});
        assert_eq!(r, FirstRun::Migrated);
        assert_eq!(root, new);
        assert!(new.join("models/embedder/m.gguf").exists());
        assert_eq!(crate::dirs::read_pointer(&old), Some(new.clone()));
        assert_eq!(first_run(&old, &new, &mut |_, _| {}).0, FirstRun::Configured);
    }

    #[test]
    fn first_run_keeps_an_existing_pointer_even_when_its_folder_is_gone() {
        let t = tempfile::tempdir().unwrap();
        let (app, old_root, default) = (
            t.path().join("app"),
            t.path().join("gone/data"),
            t.path().join("local"),
        );
        crate::dirs::write_pointer(&app, &old_root).unwrap();
        let (r, got) = first_run(&app, &default, &mut |_, _| {});
        assert_eq!((r, got), (FirstRun::Configured, old_root.clone()));
        assert_eq!(crate::dirs::read_pointer(&app), Some(old_root));
        assert!(!default.exists());
    }

    #[test]
    fn first_run_fresh_install_persists_default() {
        let t = tempfile::tempdir().unwrap();
        let (app, root) = (t.path().join("app"), t.path().join("root"));
        let (r, got) = first_run(&app, &root, &mut |_, _| {});
        assert_eq!((r, got), (FirstRun::Fresh, root.clone()));
        assert_eq!(crate::dirs::read_pointer(&app), Some(root));
    }

    #[test]
    fn first_run_keeps_models_in_place_when_the_move_fails() {
        let (t, old, _new) = fixture();
        let blocker = t.path().join("file");
        fs::write(&blocker, b"x").unwrap();
        let (r, root) = first_run(&old, &blocker.join("data"), &mut |_, _| {});
        assert_eq!(r, FirstRun::KeptInPlace);
        assert_eq!(root, old);
        assert!(old.join("models/embedder/m.gguf").exists());
        assert_eq!(crate::dirs::read_pointer(&old), Some(old.clone()));
    }

    #[test]
    fn moving_takes_only_what_lowk_made() {
        let t = tempfile::tempdir().unwrap();
        let (old, new) = (t.path().join("old"), t.path().join("new"));
        put(&old.join("models/embedder/m.gguf"), b"ours");
        put(&old.join("engines/lowk-stt-worker"), b"ours");
        put(&old.join("models/mine/car.obj"), b"theirs");
        put(&old.join("engines/v8.txt"), b"theirs");
        let (r, _) = first_run(&old, &new, &mut |_, _| {});
        assert_eq!(r, FirstRun::Migrated);
        for theirs in ["models/mine/car.obj", "engines/v8.txt"] {
            assert!(old.join(theirs).exists(), "{theirs} left its place");
            assert!(!new.join(theirs).exists(), "{theirs} was copied");
        }
        for ours in ["models/embedder/m.gguf", "engines/lowk-stt-worker"] {
            assert!(new.join(ours).exists() && !old.join(ours).exists(), "{ours}");
        }
    }

    #[cfg(unix)]
    fn link(target: &Path, at: &Path) {
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(target, at).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn moving_never_deletes_through_a_link() {
        for linked in ["models/embedder", "models/embedder/nested", "models"] {
            let t = tempfile::tempdir().unwrap();
            let (old, new, outside) = (t.path().join("old"), t.path().join("new"), t.path().join("disk"));
            let inside = if linked == "models" {
                "embedder/m.gguf"
            } else {
                "m.gguf"
            };
            put(&outside.join(inside), b"the only copy");
            if linked != "models/embedder" {
                put(&old.join("models/embedder/own.gguf"), b"own");
            }
            if linked == "models" {
                fs::rename(old.join("models"), t.path().join("aside")).unwrap();
                put(&outside.join("embedder/own.gguf"), b"own");
                put(&outside.join("mine.txt"), b"mine");
            }
            link(&outside, &old.join(linked));
            move_root(&old, &new, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
            assert_eq!(
                fs::read(outside.join(inside)).unwrap(),
                b"the only copy",
                "{linked}"
            );
            assert_eq!(
                fs::read(new.join(linked).join(inside)).unwrap(),
                b"the only copy",
                "{linked}"
            );
            assert!(
                !fs::symlink_metadata(new.join(linked)).unwrap().is_symlink(),
                "{linked}"
            );
            assert_eq!(
                fs::symlink_metadata(old.join(linked)).is_ok(),
                linked == "models",
                "{linked}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn moving_into_a_link_back_to_the_source_keeps_the_files() {
        let t = tempfile::tempdir().unwrap();
        let (old, new) = (t.path().join("old"), t.path().join("new"));
        put(&old.join("models/embedder/m.gguf"), b"the only copy");
        link(&old, &new);
        move_root(&old, &new, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert_eq!(
            fs::read(old.join("models/embedder/m.gguf")).unwrap(),
            b"the only copy"
        );
    }

    #[test]
    fn space_and_size_probes_work() {
        let (_t, old, new) = fixture();
        let e = MigrateError::NoSpace { need: 10, free: 1 };
        assert!(e.to_string().contains("not enough space"));
        assert!(free_bytes(&new) > 0 && dir_size(&old) > 0);
    }
}
