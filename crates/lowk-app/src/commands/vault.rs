use crate::m2::Services;
use crate::state::{AppState, Shared};
use lowk_store::call_codec::{self, Block, Speaker};
use lowk_store::{FolderPatch, Vault};
use lowk_types::*;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::State;

pub(crate) fn vault(st: &AppState) -> Result<Vault> {
    if let Some(v) = st.vault.read().clone() {
        return Ok(v);
    }
    st.open_vault(None)?;
    st.vault()
}

fn update_folder(svc: Option<Arc<Services>>, v: &Vault, id: &Ulid, patch: FolderPatch) -> Result<FolderMeta> {
    match svc {
        Some(s) => s.update_folder(id, patch),
        None => v.update_folder(id, patch),
    }
}

pub(crate) fn patch_doc(
    svc: Option<Arc<Services>>,
    v: &Vault,
    id: &Ulid,
    patch: &DocPatch,
) -> Result<Document> {
    match svc {
        Some(s) => s.patch_doc(id, patch),
        None => v.patch_doc(id, patch),
    }
}

fn move_call(svc: Option<Arc<Services>>, v: &Vault, id: &Ulid, to: &FolderRef) -> Result<CallMeta> {
    match svc {
        Some(s) => s.move_call(id, to),
        None => v.move_call(id, to),
    }
}

fn changed(st: &AppState, kind: StoreChangeKind, id: Ulid, is_folder: bool) {
    st.emit(AppEvent::Store(StoreChange { kind, id, is_folder }));
}

#[tauri::command(async)]
#[specta::specta]
pub fn vault_open(st: State<'_, Shared>, path: Option<String>) -> Result<VaultInfo> {
    st.open_vault(path)
}

#[tauri::command(async)]
#[specta::specta]
pub fn recovered_take(st: State<'_, Shared>) -> Vec<RecoveredCall> {
    st.recovered_take()
}

#[tauri::command(async)]
#[specta::specta]
pub fn vault_info(st: State<'_, Shared>) -> Option<VaultInfo> {
    st.vault.read().as_ref().map(|v| VaultInfo {
        path: v.root().display().to_string(),
    })
}

#[tauri::command(async)]
#[specta::specta]
pub fn folder_list(st: State<'_, Shared>) -> Result<Vec<FolderMeta>> {
    vault(&st)?.folders()
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub struct FolderDetail {
    pub meta: FolderMeta,
    pub instructions: String,
}

#[tauri::command(async)]
#[specta::specta]
pub fn folder_get(st: State<'_, Shared>, id: FolderRef) -> Result<FolderDetail> {
    let v = vault(&st)?;
    let meta = v
        .folders()?
        .into_iter()
        .find(|f| f.id == id)
        .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
    let instructions = match &id {
        FolderRef::User(u) => v.folder_doc(u)?.instructions().to_string(),
        _ => String::new(),
    };
    Ok(FolderDetail { meta, instructions })
}

#[tauri::command(async)]
#[specta::specta]
pub fn folder_create(st: State<'_, Shared>, folder: NewFolder) -> Result<FolderMeta> {
    let meta = vault(&st)?.create_folder(folder)?;
    if let FolderRef::User(id) = &meta.id {
        changed(&st, StoreChangeKind::Created, *id, true);
    }
    Ok(meta)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, specta::Type)]
#[serde(default)]
pub struct FolderUpdate {
    pub title: Option<String>,
    pub allow_cloud: Option<bool>,
    pub default_template: Option<String>,
    pub mic: Option<MicPreset>,
    pub retx: Option<RetxPreset>,
    pub instructions: Option<String>,
}

#[tauri::command(async)]
#[specta::specta]
pub fn folder_update(st: State<'_, Shared>, id: Ulid, patch: FolderUpdate) -> Result<FolderMeta> {
    let v = vault(&st)?;
    let meta = update_folder(
        st.m2.read().clone(),
        &v,
        &id,
        FolderPatch {
            title: patch.title,
            allow_cloud: patch.allow_cloud,
            default_template: patch
                .default_template
                .map(|t| if t.is_empty() { None } else { Some(t) }),
            mic: patch.mic,
            retx: patch.retx,
            instructions: patch.instructions,
        },
    )?;
    changed(&st, StoreChangeKind::Updated, id, true);
    Ok(meta)
}

#[tauri::command(async)]
#[specta::specta]
pub fn folder_delete(st: State<'_, Shared>, id: Ulid) -> Result<()> {
    let v = vault(&st)?;
    let inside = v.folder_item_ids(&id)?;
    v.delete(&id)?;
    for c in inside {
        changed(&st, StoreChangeKind::Trashed, c, false);
    }
    changed(&st, StoreChangeKind::Trashed, id, true);
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn folder_restore(st: State<'_, Shared>, id: Ulid) -> Result<()> {
    let v = vault(&st)?;
    v.restore(&id)?;
    for c in v.folder_item_ids(&id)? {
        changed(&st, StoreChangeKind::Restored, c, false);
    }
    changed(&st, StoreChangeKind::Restored, id, true);
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn trash_folders(st: State<'_, Shared>) -> Result<Vec<TrashedFolder>> {
    vault(&st)?.trashed_folders()
}

#[tauri::command(async)]
#[specta::specta]
pub fn call_list(
    st: State<'_, Shared>,
    folder: Option<FolderRef>,
    include_deleted: bool,
) -> Result<Vec<CallMeta>> {
    let v = vault(&st)?;
    match folder {
        Some(f) => v.calls_in(&f),
        None => {
            if include_deleted {
                v.calls_with_trash()
            } else {
                v.calls(None)
            }
        }
    }
}

#[tauri::command(async)]
#[specta::specta]
pub fn call_summarized(st: State<'_, Shared>) -> Result<Vec<Ulid>> {
    let v = vault(&st)?;
    Ok(v.calls(None)?
        .into_iter()
        .filter(|c| {
            v.read_call_doc(&c.id)
                .is_ok_and(|d| !d.summary().trim().is_empty())
        })
        .map(|c| c.id)
        .collect())
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub struct Utterance {
    pub at_s: u32,
    pub speaker: Stream,
    pub text: String,
    pub marker: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub struct QaItem {
    pub id: String,
    pub at_s: u32,
    pub question: String,
    pub question_stream: Stream,
    pub answer: String,
    pub template: String,
    pub my_answer: Option<String>,
    pub my_answer_at_s: Option<u32>,
    pub origin: Option<QaOrigin>,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub struct ShotItem {
    pub id: String,
    pub at_s: u32,
    pub rel_path: String,
    pub title: String,
    pub caption: String,
    pub source: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub struct CallDetail {
    pub meta: CallMeta,
    pub summary: Option<String>,
    pub readable_text: Option<String>,
    pub transcript: Vec<Utterance>,
    pub qa: Vec<QaItem>,
    pub shots: Vec<ShotItem>,
    pub scenario: Option<Scenario>,
    pub keep_audio: bool,
    pub model: String,
}

fn detail(meta: CallMeta, md: &str, templates: &[Template], lang_ru: bool) -> CallDetail {
    let doc = call_codec::parse(md);
    let mut d = CallDetail {
        readable_text: Some(doc.readable_text().trim().to_string()).filter(|s| !s.is_empty()),
        summary: Some(doc.summary().trim().to_string()).filter(|s| !s.is_empty()),
        keep_audio: doc.fm.audio != "none",
        model: String::new(),
        transcript: vec![],
        qa: vec![],
        shots: vec![],
        scenario: doc.fm.scenario,
        meta,
    };
    for b in doc.blocks() {
        match b {
            Block::Turn { at_s, speaker, text } => d.transcript.push(Utterance {
                at_s: *at_s,
                speaker: if matches!(speaker, Speaker::Me) {
                    Stream::Me
                } else {
                    Stream::System
                },
                text: text.clone(),
                marker: false,
            }),
            Block::Marker { at_s, text } => d.transcript.push(Utterance {
                at_s: *at_s,
                speaker: Stream::System,
                text: text.clone(),
                marker: true,
            }),
            Block::Pin { at_s, .. } => d.transcript.push(Utterance {
                at_s: *at_s,
                speaker: Stream::System,
                text: lowk_store::call_codec::PIN_MARKER.into(),
                marker: true,
            }),
            Block::Qa(q) => {
                if d.model.is_empty() {
                    d.model = q.model.clone();
                }
                let name = templates
                    .iter()
                    .find(|t| t.id == q.template)
                    .map(|t| {
                        if lang_ru {
                            t.names.ru.clone()
                        } else {
                            t.names.en.clone()
                        }
                    })
                    .unwrap_or_else(|| q.template.clone());
                d.qa.push(QaItem {
                    id: q.id.clone(),
                    at_s: q.at_s,
                    question: q.question.clone(),
                    question_stream: if q.origin == Some(QaOrigin::Me) {
                        Stream::Me
                    } else {
                        Stream::System
                    },
                    answer: q.answer.clone(),
                    template: name,
                    my_answer: q.my_answer.as_ref().map(|m| m.1.clone()),
                    my_answer_at_s: q.my_answer.as_ref().map(|m| m.0),
                    origin: q.origin,
                });
            }
            Block::Image(i) => d.shots.push(ShotItem {
                id: i.rel_path.clone(),
                at_s: i.at_s,
                rel_path: i.rel_path.clone(),
                title: i.rel_path.rsplit('/').next().unwrap_or(&i.rel_path).to_string(),
                caption: i.caption.clone(),
                source: if i.source == "auto" {
                    "auto".into()
                } else {
                    "manual".into()
                },
            }),
            Block::Raw(_) => {}
        }
    }
    d
}

#[tauri::command(async)]
#[specta::specta]
pub fn call_get(st: State<'_, Shared>, id: Ulid) -> Result<CallDetail> {
    let v = vault(&st)?;
    let call = v.read_call(&id)?;
    let s = st.settings.get();
    let ru = !matches!(s.ui.language, UiLanguage::En);
    Ok(detail(call.meta, &call.md, &s.templates, ru))
}

fn image_path_allowed(
    root: &std::path::Path,
    parent: &std::path::Path,
    path: &std::path::Path,
    rel: &str,
    entries: &[String],
) -> bool {
    use std::path::Component;
    !rel.is_empty()
        && std::path::Path::new(rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        && entries.iter().any(|entry| entry == rel)
        && parent.starts_with(root)
        && path.starts_with(parent)
        && path != parent
}

#[tauri::command(async)]
#[specta::specta]
pub fn call_image(st: State<'_, Shared>, id: Ulid, rel_path: String) -> Result<String> {
    let v = vault(&st)?;
    let call = v.read_call(&id)?;
    let doc = call_codec::parse(&call.md);
    let entries: Vec<String> = doc
        .blocks()
        .iter()
        .filter_map(|b| match b {
            Block::Image(i) => Some(i.rel_path.clone()),
            _ => None,
        })
        .collect();
    let root = std::fs::canonicalize(v.root())?;
    let call_path = v.root().join(&call.meta.path);
    let parent = std::fs::canonicalize(
        call_path
            .parent()
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?,
    )?;
    let path = std::fs::canonicalize(parent.join(&rel_path))?;
    if !image_path_allowed(&root, &parent, &path, &rel_path, &entries) {
        return Err(AppError::new(ErrorCode::InvalidArgument));
    }
    let bytes = std::fs::read(&path)?;
    use base64::Engine;
    let mime = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) {
        "image/png"
    } else {
        "image/jpeg"
    };
    Ok(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

#[cfg(test)]
mod image_tests {
    use super::image_path_allowed;
    use std::path::Path;

    #[test]
    fn only_listed_images_inside_the_call_are_allowed() {
        let root = Path::new("/vault");
        let parent = Path::new("/vault/call");
        let entries = vec!["images/slide.png".to_string(), "../other.png".to_string()];
        assert!(image_path_allowed(
            root,
            parent,
            Path::new("/vault/call/images/slide.png"),
            "images/slide.png",
            &entries
        ));
        assert!(!image_path_allowed(
            root,
            parent,
            Path::new("/vault/other.png"),
            "../other.png",
            &entries
        ));
        assert!(!image_path_allowed(
            root,
            parent,
            Path::new("/vault/call/secret.png"),
            "secret.png",
            &entries
        ));
        assert!(!image_path_allowed(
            root,
            parent,
            Path::new("/outside/slide.png"),
            "images/slide.png",
            &entries
        ));
    }
}

#[tauri::command(async)]
#[specta::specta]
pub fn call_get_md(st: State<'_, Shared>, id: Ulid) -> Result<String> {
    Ok(vault(&st)?.read_call(&id)?.md)
}

#[tauri::command(async)]
#[specta::specta]
pub fn call_save_md(st: State<'_, Shared>, id: Ulid, md: String) -> Result<()> {
    vault(&st)?.save_md(&id, &md)?;
    changed(&st, StoreChangeKind::Updated, id, false);
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn call_move(st: State<'_, Shared>, id: Ulid, to: FolderRef) -> Result<CallMeta> {
    let v = vault(&st)?;
    let m = move_call(st.m2.read().clone(), &v, &id, &to)?;
    changed(&st, StoreChangeKind::Moved, id, false);
    Ok(m)
}

#[tauri::command(async)]
#[specta::specta]
pub fn call_delete(st: State<'_, Shared>, id: Ulid) -> Result<()> {
    vault(&st)?.delete(&id)?;
    changed(&st, StoreChangeKind::Trashed, id, false);
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn call_restore(st: State<'_, Shared>, id: Ulid) -> Result<()> {
    vault(&st)?.restore(&id)?;
    changed(&st, StoreChangeKind::Restored, id, false);
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn call_rename(st: State<'_, Shared>, id: Ulid, title: String) -> Result<CallMeta> {
    let m = vault(&st)?.rename_call(&id, &title)?;
    changed(&st, StoreChangeKind::Updated, id, false);
    Ok(m)
}

#[tauri::command(async)]
#[specta::specta]
pub fn trash_empty(st: State<'_, Shared>) -> Result<u32> {
    Ok(vault(&st)?.empty_trash()? as u32)
}

#[tauri::command(async)]
#[specta::specta]
pub fn trash_delete_forever(st: State<'_, Shared>, id: Ulid) -> Result<()> {
    vault(&st)?.delete_forever(&id)
}

#[tauri::command(async)]
#[specta::specta]
pub fn export_vault(st: State<'_, Shared>, dest: String, include_service: bool) -> Result<u32> {
    let v = vault(&st)?;
    let dest = PathBuf::from(dest);
    let n = if dest.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
        v.export_vault_zip(&dest, include_service)?
    } else {
        v.export_vault(&dest, include_service)?
    };
    Ok(n as u32)
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub struct ImportSummary {
    pub files_copied: u32,
    pub skipped: u32,
    pub ids_reassigned: u32,
    pub folders_merged: u32,
}

pub(crate) fn import_any(st: &AppState, src: &std::path::Path) -> Result<ImportSummary> {
    let v = vault(st)?;
    let r = if src.is_file() {
        v.import_zip(src)?
    } else {
        v.import_vault(src)?
    };
    if let Ok(svc) = st.svc() {
        svc.request_reconcile();
    }
    st.emit(AppEvent::Store(StoreChange {
        kind: StoreChangeKind::Updated,
        id: Ulid::new(),
        is_folder: true,
    }));
    Ok(ImportSummary {
        files_copied: r.files_copied as u32,
        skipped: r.skipped as u32,
        ids_reassigned: r.ids_reassigned as u32,
        folders_merged: r.folders_merged as u32,
    })
}

#[tauri::command(async)]
#[specta::specta]
pub fn import_vault(st: State<'_, Shared>, src: String) -> Result<ImportSummary> {
    import_any(&st, &PathBuf::from(src))
}

#[cfg(test)]
mod detail_tests {
    use super::*;

    #[test]
    fn call_detail_carries_the_scenario_and_where_each_question_came_from() {
        let md = "---\nlowk: 1\ntype: call\nid: 01JC8Z3K6Q9X2M4N7R5T0V8WBD\ntitle: T\nfolder: F\nstarted: 2026-10-19T10:30:12+03:00\nscenario: assist\naudio: none\n---\n\n# T\n\n## Transcript\n\n\
> [!lowk-qa] id=a at=00:00:05 origin=system\n> **Вопрос:** Q1\n> **Подсказка ИИ:** A1\n\n\
> [!lowk-qa] id=b at=00:01:00 origin=typed\n> **Вопрос:** Q2\n> **Подсказка ИИ:** A2\n\n\
> [!lowk-qa] id=c at=00:02:00\n> **Вопрос:** Q3\n> **Подсказка ИИ:** A3\n";
        let meta = CallMeta {
            id: Ulid::new(),
            title: "T".into(),
            folder: FolderRef::Unsorted,
            started: "2026-10-19T10:30:12+03:00".into(),
            ended: None,
            duration_s: None,
            languages: vec![],
            tags: vec![],
            sources: CallSources {
                me: None,
                system: None,
            },
            stt_engine: None,
            path: String::new(),
            deleted: false,
        };
        let d = detail(meta, md, &[], true);
        assert_eq!(d.scenario, Some(Scenario::Assist));
        let o: Vec<_> = d.qa.iter().map(|q| q.origin).collect();
        assert_eq!(o, [Some(QaOrigin::System), Some(QaOrigin::Typed), None]);
    }
}

#[cfg(test)]
mod folder_tests {
    use super::*;

    #[test]
    fn a_folder_can_be_marked_local_only_when_the_index_services_did_not_start() {
        let dir = tempfile::tempdir().unwrap();
        let v = Vault::open(dir.path()).unwrap();
        let folder = v
            .create_folder(NewFolder {
                title: "Client".into(),
                allow_cloud: true,
                instructions: String::new(),
            })
            .unwrap()
            .id;
        let FolderRef::User(id) = folder else {
            panic!("a user folder")
        };
        let patch = FolderPatch {
            allow_cloud: Some(false),
            ..FolderPatch::default()
        };
        assert!(!update_folder(None, &v, &id, patch).unwrap().allow_cloud);
        let to = v
            .create_folder(NewFolder {
                title: "Archive".into(),
                allow_cloud: false,
                instructions: String::new(),
            })
            .unwrap()
            .id;
        let src = dir.path().join("a.txt");
        std::fs::write(&src, "a").unwrap();
        let doc = v
            .add_doc(&NewDocument {
                folder,
                source_path: src.display().to_string(),
                title: None,
                pin: false,
                on_duplicate: DupAction::Reject,
            })
            .unwrap()
            .id;
        let patch = DocPatch {
            folder: Some(to.clone()),
            ..Default::default()
        };
        assert_eq!(patch_doc(None, &v, &doc, &patch).unwrap().folder, to);
    }
}
