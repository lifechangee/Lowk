use crate::{AppError, DocId, FolderRef, LangTag, Result};
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DocKind {
    Pdf,
    Docx,
    Pptx,
    Keynote,
    Xlsx,
    Csv,
    Txt,
    Md,
    Image,
}

impl DocKind {
    pub fn from_extension(ext: &str) -> Option<Self> {
        Some(match ext.to_ascii_lowercase().as_str() {
            "pdf" => Self::Pdf,
            "docx" => Self::Docx,
            "pptx" => Self::Pptx,
            "key" => Self::Keynote,
            "xlsx" => Self::Xlsx,
            "csv" | "tsv" => Self::Csv,
            "txt" | "text" => Self::Txt,
            "md" | "markdown" => Self::Md,
            "png" | "jpg" | "jpeg" | "heic" | "webp" | "tif" | "tiff" => Self::Image,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum IngestStatus {
    Queued,
    Converting,
    Indexing,
    Ready,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum IngestWarningCode {
    OcrUsed,
    OcrLowConfidence,
    PagesSkipped,
    TablesFlattened,
    SlideImagesIgnored,
    SheetTruncated,
    EncryptedPartial,
    LargeFile,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct IngestWarning {
    pub code: IngestWarningCode,
    pub page: Option<u32>,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct Document {
    pub id: DocId,
    pub folder: FolderRef,
    pub title: String,
    pub kind: DocKind,
    pub file_name: String,
    pub md_path: String,
    pub original_path: String,
    pub size_bytes: u64,
    pub pages: Option<u32>,
    pub status: IngestStatus,
    pub error: Option<AppError>,
    pub warnings: Vec<IngestWarning>,
    pub pinned: bool,
    pub tokens: u32,
    pub tags: Vec<String>,
    pub added: String,
    pub source_sha256: String,
    pub converter: String,
    pub deleted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct NewDocument {
    pub folder: FolderRef,
    pub source_path: String,
    pub title: Option<String>,
    pub pin: bool,
    #[serde(default)]
    pub on_duplicate: DupAction,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DupAction {
    #[default]
    Reject,
    Copy,
    Replace,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct DuplicateHit {
    pub index: u32,
    pub existing: Document,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct DocPatch {
    pub title: Option<String>,
    pub pinned: Option<bool>,
    pub folder: Option<FolderRef>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct IngestRequest {
    pub doc: DocId,
    pub source_path: String,
    pub kind: DocKind,
    pub languages: Vec<LangTag>,
    pub ocr: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct IngestedDoc {
    pub md: String,
    pub pages: Option<u32>,
    pub warnings: Vec<IngestWarning>,
    pub converter: String,
    pub assets: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct IngestProgress {
    pub doc: DocId,
    pub folder: FolderRef,
    pub status: IngestStatus,
    pub done: u32,
    pub total: u32,
    pub eta_s: Option<u32>,
    pub error: Option<AppError>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PinnedUsage {
    pub count: u32,
    pub tokens: u32,
    pub budget_tokens: u32,
    pub over_budget: bool,
}

pub trait DocIngestor: Send + Sync {
    fn supports(&self, kind: DocKind) -> bool;
    fn convert(
        &self,
        req: &IngestRequest,
        progress: &mut dyn FnMut(u32, u32),
        should_continue: &dyn Fn() -> bool,
    ) -> Result<IngestedDoc>;
}
