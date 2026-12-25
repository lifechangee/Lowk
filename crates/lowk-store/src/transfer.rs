use crate::docs::{split_stored, stored_name, unique_stored};
use crate::fm;
use crate::util::*;
use crate::vault::{Vault, FOLDER_FILE, SERVICE_DIR};
use lowk_types::*;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub files_copied: usize,
    pub skipped: usize,
    pub ids_reassigned: usize,
    pub folders_merged: usize,
}

fn files_in(dir: &Path, skip_service: bool, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for e in fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        let p = e.path();
        if (skip_service && name == SERVICE_DIR) || name.ends_with(".tmp") && name.starts_with('.') {
            continue;
        }
        if name.starts_with('.') && name != SERVICE_DIR {
            continue;
        }
        if p.is_dir() {
            files_in(&p, false, out)?;
        } else {
            out.push(p);
        }
    }
    Ok(())
}

fn md_id(text: &str) -> Option<Ulid> {
    let norm = fm::normalize_eol(text);
    let (f, _) = fm::split(&norm);
    f?.get("id").map(fm::scalar)?.parse().ok()
}

fn set_line(bytes: &[u8], key: &str, value: &str) -> Vec<u8> {
    let prefix = format!("{key}:");
    let mut out = Vec::with_capacity(bytes.len() + value.len());
    let mut done = false;
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        if done || !line.starts_with(prefix.as_bytes()) {
            out.extend_from_slice(line);
            continue;
        }
        done = true;
        let text = line.strip_suffix(b"\n").unwrap_or(line);
        let text = text.strip_suffix(b"\r").unwrap_or(text);
        out.extend_from_slice(format!("{prefix} {value}").as_bytes());
        out.extend_from_slice(&line[text.len()..]);
    }
    out
}

type Renamed = HashMap<PathBuf, (PathBuf, Option<Vec<u8>>)>;

fn rename_clashing(from: &Path, to: &Path, files: &[PathBuf]) -> std::io::Result<Renamed> {
    let rels: Vec<PathBuf> = files
        .iter()
        .filter_map(|f| f.strip_prefix(from).ok().map(Path::to_path_buf))
        .collect();
    let mut heads = vec![];
    for rel in &rels {
        let in_assets = rel
            .components()
            .any(|c| c.as_os_str().to_string_lossy().ends_with(".assets"));
        if in_assets || rel.extension().is_none_or(|e| e != "md") || rel == Path::new(FOLDER_FILE) {
            continue;
        }
        let bytes = fs::read(from.join(rel))?;
        let text = fm::normalize_eol(&String::from_utf8_lossy(&bytes));
        let source = fm::split(&text)
            .0
            .and_then(|f| f.get("source").map(fm::scalar))
            .filter(|s| !s.is_empty());
        heads.push((rel, bytes, source));
    }
    heads.sort_by_key(|(_, _, source)| source.is_none());

    let differs = |r: &Path| {
        fs::read(to.join(r)).is_ok_and(|there| {
            fs::read(from.join(r)).is_ok_and(|here| hash_bytes(&here) != hash_bytes(&there))
        })
    };
    let mut out = Renamed::new();
    let mut claimed: HashSet<&PathBuf> = HashSet::new();
    for (md, bytes, source) in heads {
        let dir = md.parent().unwrap_or(Path::new(""));
        let stem = md.file_stem().unwrap_or_default().to_string_lossy();
        let assets = dir.join(format!("{stem}.assets"));
        let members: Vec<&PathBuf> = rels
            .iter()
            .filter(|r| {
                r.starts_with(&assets)
                    || match &source {
                        Some(s) => **r == dir.join(s),
                        None => {
                            r.parent() == Some(dir)
                                && r.file_stem() == md.file_stem()
                                && r.extension() != md.extension()
                        }
                    }
            })
            .filter(|r| !claimed.contains(*r))
            .collect();
        claimed.extend(members.iter().copied());
        if !differs(md) && !members.iter().any(|r| differs(r)) {
            continue;
        }
        let renamed = |new: &str, r: &Path| {
            if let Ok(inside) = r.strip_prefix(&assets) {
                return dir.join(format!("{new}.assets")).join(inside);
            }
            let name = r.file_name().unwrap_or_default().to_string_lossy();
            let (own_stem, ext) = split_stored(&name);
            dir.join(if own_stem == stem {
                stored_name(new, &ext)
            } else {
                unique_stored(&to.join(dir), &own_stem, &ext)
            })
        };
        let new = (2..)
            .map(|n| format!("{stem} ({n})"))
            .find(|new| {
                let new_md = dir.join(format!("{new}.md"));
                !to.join(&new_md).exists()
                    && !to.join(dir).join(format!("{new}.assets")).exists()
                    && !rels.contains(&new_md)
                    && !out.values().any(|(p, _)| *p == new_md)
                    && members.iter().all(|r| !to.join(renamed(new, r)).exists())
            })
            .expect("unbounded range");
        let link = format!("![[{stem}.assets/");
        let mut patched = match std::str::from_utf8(&bytes) {
            Ok(text) if text.contains(&link) => {
                text.replace(&link, &format!("![[{new}.assets/")).into_bytes()
            }
            _ => bytes,
        };
        for r in &members {
            let dst = renamed(&new, r);
            if source.as_ref().is_some_and(|s| dir.join(s) == **r) {
                let name = dst.file_name().unwrap_or_default().to_string_lossy();
                patched = set_line(&patched, "source", &fm::quote(&name));
            }
            out.insert((*r).clone(), (dst, None));
        }
        out.insert(md.clone(), (dir.join(format!("{new}.md")), Some(patched)));
    }
    Ok(out)
}

impl Vault {
    pub fn export_vault(&self, dest: &Path, include_service: bool) -> Result<usize> {
        let _g = self.op_lock();
        let dest = &fs::canonicalize(dest).unwrap_or_else(|_| dest.to_path_buf());
        if dest.exists() && fs::read_dir(dest)?.next().is_some() {
            return Err(err(ErrorCode::AlreadyExists, "destination is not empty"));
        }
        if dest.starts_with(&self.root) {
            return Err(err(ErrorCode::InvalidArgument, "destination is inside the vault"));
        }
        let name = dest
            .file_name()
            .ok_or_else(|| err(ErrorCode::InvalidArgument, "destination has no folder name"))?;
        let partial = dest.with_file_name(format!(".{}.lowk-unfinished", name.to_string_lossy()));
        let _ = fs::remove_dir_all(&partial);
        let mut files = vec![];
        files_in(&self.root, !include_service, &mut files)?;
        let copied = (|| -> Result<()> {
            fs::create_dir_all(&partial)?;
            for f in &files {
                let to = partial.join(f.strip_prefix(&self.root).unwrap_or(f));
                if let Some(p) = to.parent() {
                    fs::create_dir_all(p)?;
                }
                fs::copy(f, &to)?;
            }
            if dest.exists() {
                fs::remove_dir(dest)?;
            }
            Ok(fs::rename(&partial, dest)?)
        })();
        if copied.is_err() {
            let _ = fs::remove_dir_all(&partial);
        }
        self.rename_deferred();
        copied.map(|()| files.len())
    }

    pub fn import_vault(&self, src: &Path) -> Result<ImportReport> {
        let _g = self.op_lock();
        if !src.is_dir() {
            return Err(err(ErrorCode::VaultInvalid, "source is not a directory"));
        }
        let sc = self.scan()?;
        let mut ids: HashSet<Ulid> = sc.files.iter().map(|f| f.id).collect();
        let mut rep = ImportReport::default();
        let mut tops: Vec<_> = fs::read_dir(src)?.flatten().collect();
        tops.sort_by_key(|e| e.file_name());
        for top in tops {
            let name = top.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || !top.path().is_dir() {
                continue;
            }
            let card = fs::read_to_string(top.path().join(FOLDER_FILE)).ok();
            let fid = card.as_deref().and_then(md_id);
            let existing = fid.and_then(|id| sc.folders.iter().find(|f| f.fref == FolderRef::User(id)));
            let target = if name == UNSORTED_DIR {
                self.root.join(UNSORTED_DIR)
            } else if let Some(f) = existing {
                rep.folders_merged += 1;
                self.root.join(&f.dir)
            } else {
                unique_path(&self.root, &sanitize_name(&name), "")
            };
            let mut files = vec![];
            files_in(&top.path(), false, &mut files)?;
            files.sort_by_key(|f| *f != top.path().join(FOLDER_FILE));
            let mut renamed = rename_clashing(&top.path(), &target, &files)?;
            for f in files {
                let rel = f.strip_prefix(top.path()).unwrap_or(&f).to_path_buf();
                let is_card = rel == Path::new(FOLDER_FILE);
                let is_md = f.extension().is_some_and(|e| e == "md");
                let (to, patched) = renamed.remove(&rel).unwrap_or((rel, None));
                let bytes = match patched {
                    Some(b) => b,
                    None => fs::read(&f)?,
                };
                let mut dst = target.join(to);
                let mut out = bytes.clone();
                if is_card && (existing.is_some() || dst.exists()) {
                    rep.skipped += 1;
                    continue;
                }
                if is_md && !is_card {
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    if let Some(id) = md_id(&text) {
                        let same_place =
                            fs::read(&dst).ok().map(|b| hash_bytes(&b)) == Some(hash_bytes(&bytes));
                        if same_place {
                            rep.skipped += 1;
                            continue;
                        }
                        if ids.contains(&id) {
                            let nid = Ulid::new();
                            out = set_line(&bytes, "id", &nid.to_string());
                            ids.insert(nid);
                            rep.ids_reassigned += 1;
                        } else {
                            ids.insert(id);
                        }
                    }
                } else if fs::read(&dst).ok().map(|b| hash_bytes(&b)) == Some(hash_bytes(&bytes)) {
                    rep.skipped += 1;
                    continue;
                }
                if dst.exists() {
                    let stem = dst
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let ext = dst
                        .extension()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    dst = unique_path(dst.parent().unwrap_or(&target), &stem, &ext);
                }
                if let Some(p) = dst.parent() {
                    fs::create_dir_all(p)?;
                }
                atomic_write(&dst, &out)?;
                rep.files_copied += 1;
            }
            fs::create_dir_all(&target)?;
        }
        self.resync()?;
        self.repair_doc_sources()?;
        Ok(rep)
    }
}

const MAX_ENTRIES: usize = 500_000;
const MAX_TOTAL: u64 = 64 * 1024 * 1024 * 1024;

fn already_compressed(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "pdf"
                | "png"
                | "jpg"
                | "jpeg"
                | "heic"
                | "webp"
                | "zip"
                | "docx"
                | "pptx"
                | "xlsx"
                | "key"
                | "orig"
        )
    })
}

fn zip_err(e: impl std::fmt::Display) -> AppError {
    AppError::new(ErrorCode::ArchiveInvalid).with_detail(e.to_string())
}

impl Vault {
    fn zip_files(&self, base: &Path, files: &[PathBuf], dest: &Path) -> Result<usize> {
        if dest.exists() {
            return Err(err(ErrorCode::AlreadyExists, "destination exists"));
        }
        if dest.starts_with(&self.root) {
            return Err(err(ErrorCode::InvalidArgument, "destination is inside the vault"));
        }
        let tmp = dest.with_extension("zip.part");
        let res = (|| -> Result<usize> {
            let mut z = zip::ZipWriter::new(fs::File::create(&tmp)?);
            for f in files {
                let rel = rel_string(base, f);
                let opts =
                    zip::write::SimpleFileOptions::default().compression_method(if already_compressed(f) {
                        zip::CompressionMethod::Stored
                    } else {
                        zip::CompressionMethod::Deflated
                    });
                z.start_file(rel, opts).map_err(zip_err)?;
                std::io::copy(&mut fs::File::open(f)?, &mut z)?;
            }
            z.finish().map_err(zip_err)?;
            Ok(files.len())
        })();
        match res {
            Ok(n) => {
                fs::rename(&tmp, dest)?;
                Ok(n)
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                Err(e)
            }
        }
    }

    pub fn export_folder_zip(&self, id: &Ulid, dest: &Path) -> Result<usize> {
        let _g = self.op_lock();
        let rec = self.find_folder(id)?;
        let dir = self.root.join(&rec.dir);
        let mut files = vec![];
        files_in(&dir, false, &mut files)?;
        files.sort();
        self.zip_files(&self.root, &files, dest)
    }

    pub fn export_vault_zip(&self, dest: &Path, include_service: bool) -> Result<usize> {
        let _g = self.op_lock();
        let mut files = vec![];
        files_in(&self.root, !include_service, &mut files)?;
        files.sort();
        let count = self.zip_files(&self.root, &files, dest);
        self.rename_deferred();
        count
    }

    pub fn import_zip(&self, src: &Path) -> Result<ImportReport> {
        let f = fs::File::open(src)?;
        let mut z = zip::ZipArchive::new(f).map_err(zip_err)?;
        if z.len() > MAX_ENTRIES {
            return Err(zip_err("too many entries"));
        }
        let stage = self
            .root
            .join(SERVICE_DIR)
            .join("tmp")
            .join(format!("import-{}", Ulid::new()));
        fs::create_dir_all(&stage)?;
        let res = (|| -> Result<ImportReport> {
            let mut total = 0u64;
            let mut root_card = false;
            let mut names = vec![];
            for i in 0..z.len() {
                let mut e = z.by_index(i).map_err(zip_err)?;
                if e.is_dir() {
                    continue;
                }
                if e.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
                    return Err(zip_err("symlink entry"));
                }
                let name = e.name().map_err(zip_err)?.replace('\\', "/");
                let p = Path::new(&name);
                if name.starts_with('/')
                    || name.as_bytes().get(1) == Some(&b':')
                    || p.components()
                        .any(|c| !matches!(c, std::path::Component::Normal(_)))
                {
                    return Err(zip_err(format!("unsafe path {name:?}")));
                }
                total = total.saturating_add(e.size());
                if total > MAX_TOTAL {
                    return Err(zip_err("archive is too large"));
                }
                if name == FOLDER_FILE {
                    root_card = true;
                }
                names.push(name.clone());
                let out = stage.join(p);
                if let Some(d) = out.parent() {
                    fs::create_dir_all(d)?;
                }
                let mut w = fs::File::create(&out)?;
                let declared = e.size();
                let copied = std::io::copy(
                    &mut std::io::Read::take(&mut e, declared.saturating_add(1)),
                    &mut w,
                )
                .map_err(zip_err)?;
                if copied > declared {
                    return Err(zip_err("entry is larger than declared"));
                }
            }
            if names.is_empty() {
                return Err(zip_err("archive is empty"));
            }
            let mut top = stage.clone();
            if root_card {
                let stem = src
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Imported".into());
                let wrap = stage.join("__wrap").join(sanitize_name(&stem));
                for n in &names {
                    let to = wrap.join(n);
                    if let Some(d) = to.parent() {
                        fs::create_dir_all(d)?;
                    }
                    fs::rename(stage.join(n), to)?;
                }
                top = stage.join("__wrap");
            }
            self.import_vault(&top)
        })();
        let _ = fs::remove_dir_all(&stage);
        res
    }
}
