use directories::BaseDirs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

pub const BUNDLE_ID: &str = "dev.lowk.app";
const APP_DIR: &str = "Lowk";
const POINTER_FILE: &str = "data-root.txt";
pub const ROOT_SUBDIRS: [&str; 3] = ["models", "engines", "logs"];
pub const MODEL_DIRS: [&str; 3] = ["nemotron-local", "whisper-turbo-local", "embedder"];
const ENGINE_PREFIX: &str = "lowk-";

pub fn movable(root: &Path) -> Vec<PathBuf> {
    let models = MODEL_DIRS.iter().map(|m| root.join("models").join(m));
    let engines = std::fs::read_dir(root.join("engines"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(ENGINE_PREFIX))
        .map(|e| e.path());
    models.chain(engines).filter(|p| p.exists()).collect()
}

pub fn owned(root: &Path) -> Vec<PathBuf> {
    let layout = Layout::new(PathBuf::new(), root.to_path_buf());
    let mut all = movable(root);
    all.extend([layout.log_file(), layout.prev_log_file()]);
    all
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub app_data: PathBuf,
    pub data_root: PathBuf,
}

impl Layout {
    pub fn new(app_data: PathBuf, data_root: PathBuf) -> Self {
        Self { app_data, data_root }
    }
    pub fn models(&self) -> PathBuf {
        self.data_root.join("models")
    }
    pub fn engines(&self) -> PathBuf {
        self.data_root.join("engines")
    }
    pub fn logs(&self) -> PathBuf {
        self.data_root.join("logs")
    }
    pub fn settings_file(&self) -> PathBuf {
        self.app_data.join("settings.toml")
    }
    pub fn pointer_file(&self) -> PathBuf {
        self.app_data.join(POINTER_FILE)
    }
    pub fn log_file(&self) -> PathBuf {
        self.logs().join("lowk.log")
    }
    pub fn prev_log_file(&self) -> PathBuf {
        self.logs().join("lowk.prev.log")
    }
    pub fn written_paths(&self) -> Vec<PathBuf> {
        vec![
            self.app_data.clone(),
            self.settings_file(),
            self.app_data.join("settings.toml.bad"),
            self.pointer_file(),
            self.app_data.join("qa.json"),
            self.models(),
            self.engines(),
            self.logs(),
            self.log_file(),
            self.prev_log_file(),
        ]
    }
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub fn app_data() -> Option<PathBuf> {
    env_path("LOWK_DATA_DIR").or_else(|| BaseDirs::new().map(|d| d.data_dir().join(APP_DIR)))
}

pub fn local_fallback() -> Option<PathBuf> {
    if cfg!(windows) {
        BaseDirs::new().map(|d| d.data_local_dir().join(APP_DIR))
    } else {
        app_data()
    }
}

pub fn dir_writable(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".lowk-write-test-{}", std::process::id()));
    let ok = std::fs::write(&probe, b"x").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

pub fn default_root(app_data: &Path, local: Option<&Path>, windows: bool) -> PathBuf {
    match local {
        Some(l) if windows => l.to_path_buf(),
        _ => app_data.to_path_buf(),
    }
}

pub fn missing_pointer_target(app_data: &Path, default_root: &Path) -> Option<PathBuf> {
    read_pointer(app_data).filter(|p| p != default_root && !p.exists())
}

pub fn default_data_root() -> Option<PathBuf> {
    let app = app_data()?;
    if env_path("LOWK_DATA_DIR").is_some() {
        return Some(app);
    }
    Some(default_root(&app, local_fallback().as_deref(), cfg!(windows)))
}

pub fn read_pointer(app_data: &Path) -> Option<PathBuf> {
    let s = std::fs::read_to_string(app_data.join(POINTER_FILE)).ok()?;
    let p = PathBuf::from(s.trim());
    (p.is_absolute()).then_some(p)
}

pub fn write_pointer(app_data: &Path, root: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(app_data)?;
    std::fs::write(app_data.join(POINTER_FILE), root.to_string_lossy().as_bytes())
}

static ROOT: RwLock<Option<PathBuf>> = RwLock::new(None);

pub fn data_root() -> Option<PathBuf> {
    if let Some(p) = env_path("LOWK_DATA_ROOT") {
        return Some(p);
    }
    if let Some(p) = ROOT.read().ok().and_then(|g| g.clone()) {
        return Some(p);
    }
    let app = app_data()?;
    let r = if env_path("LOWK_DATA_DIR").is_some() {
        None
    } else {
        read_pointer(&app)
    }
    .or_else(default_data_root)?;
    if let Ok(mut g) = ROOT.write() {
        *g = Some(r.clone());
    }
    Some(r)
}

pub fn set_data_root(root: &Path) -> std::io::Result<()> {
    if let Some(app) = app_data() {
        write_pointer(&app, root)?;
    }
    if let Ok(mut g) = ROOT.write() {
        *g = Some(root.to_path_buf());
    }
    Ok(())
}

pub fn use_root_for_now(root: &Path) {
    if let Ok(mut g) = ROOT.write() {
        *g = Some(root.to_path_buf());
    }
}

pub fn layout() -> Option<Layout> {
    Some(Layout::new(app_data()?, data_root()?))
}

pub fn models() -> Option<PathBuf> {
    layout().map(|l| l.models())
}

pub fn engines() -> Option<PathBuf> {
    layout().map(|l| l.engines())
}

pub fn logs() -> Option<PathBuf> {
    layout().map(|l| l.logs())
}

pub fn default_vault() -> Option<PathBuf> {
    vault_for(env_path("LOWK_DATA_DIR"))
}

fn vault_for(isolated_data_dir: Option<PathBuf>) -> Option<PathBuf> {
    match isolated_data_dir {
        Some(d) => Some(d.join("vault")),
        None => directories::UserDirs::new().and_then(|d| d.document_dir().map(|p| p.join(APP_DIR))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_isolated_data_dir_gets_its_own_vault() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(
            vault_for(Some(t.path().to_path_buf())),
            Some(t.path().join("vault"))
        );
        assert_ne!(vault_for(None), Some(t.path().join("vault")));
    }

    #[test]
    fn layout_paths() {
        let l = Layout::new(PathBuf::from("/a"), PathBuf::from("/r"));
        assert_eq!(l.models(), PathBuf::from("/r/models"));
        assert_eq!(l.log_file(), PathBuf::from("/r/logs/lowk.log"));
        assert_eq!(l.settings_file(), PathBuf::from("/a/settings.toml"));
        for s in ROOT_SUBDIRS {
            assert!(l.written_paths().contains(&l.data_root.join(s)));
        }
    }

    #[test]
    fn default_root_windows_is_local_dir_even_when_install_dir_is_writable() {
        let t = tempfile::tempdir().unwrap();
        let app = t.path().join("roaming/Lowk");
        let local = t.path().join("local/Lowk");
        assert_eq!(default_root(&app, Some(&local), true), local);
        assert_eq!(default_root(&app, None, true), app);
    }

    #[test]
    fn missing_pointer_target_reports_only_a_vanished_custom_folder() {
        let t = tempfile::tempdir().unwrap();
        let app = t.path().join("app");
        let default = t.path().join("local/Lowk");
        assert_eq!(missing_pointer_target(&app, &default), None);
        let gone = t.path().join("Desktop/installer/data");
        write_pointer(&app, &gone).unwrap();
        assert_eq!(missing_pointer_target(&app, &default), Some(gone.clone()));
        std::fs::create_dir_all(&gone).unwrap();
        assert_eq!(missing_pointer_target(&app, &default), None);
        write_pointer(&app, &default).unwrap();
        assert_eq!(missing_pointer_target(&app, &default), None);
    }

    #[test]
    fn default_root_non_windows_keeps_app_data() {
        let t = tempfile::tempdir().unwrap();
        let app = t.path().join("Application Support/Lowk");
        assert_eq!(default_root(&app, Some(t.path()), false), app);
    }

    #[test]
    fn pointer_roundtrip_and_validation() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(read_pointer(t.path()), None);
        let root = t.path().join("big disk");
        write_pointer(t.path(), &root).unwrap();
        assert_eq!(read_pointer(t.path()), Some(root));
        std::fs::write(t.path().join(POINTER_FILE), "relative/path").unwrap();
        assert_eq!(read_pointer(t.path()), None, "relative pointers are ignored");
    }
}
