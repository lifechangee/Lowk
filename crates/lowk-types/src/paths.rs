use std::path::{Path, PathBuf};

pub fn strip_verbatim(p: &str) -> String {
    if let Some(rest) = p.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = p.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        p.to_owned()
    }
}

pub fn canonicalize_plain(p: &Path) -> std::io::Result<PathBuf> {
    let c = p.canonicalize()?;
    Ok(simplified(&c))
}

pub fn simplified(p: &Path) -> PathBuf {
    match p.to_str() {
        Some(s) => PathBuf::from(strip_verbatim(s)),
        None => p.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_verbatim_prefixes() {
        assert_eq!(strip_verbatim(r"\\?\C:\Users\me\Lowk"), r"C:\Users\me\Lowk");
        assert_eq!(strip_verbatim(r"\\?\UNC\srv\share\x"), r"\\srv\share\x");
        assert_eq!(strip_verbatim(r"C:\plain"), r"C:\plain");
        assert_eq!(strip_verbatim("/home/me/Lowk"), "/home/me/Lowk");
    }

    #[test]
    fn canonicalize_plain_matches_canonicalize_on_unix_paths() {
        let d = std::env::temp_dir();
        assert_eq!(
            canonicalize_plain(&d).unwrap(),
            simplified(&d.canonicalize().unwrap())
        );
    }
}
