use crate::{AppError, ChunkKind, FolderRef, Result, Ulid};
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum RefKind {
    Call,
    Doc,
    Image,
    Instructions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SourceRef {
    pub kind: RefKind,
    pub id: Ulid,
    pub folder: FolderRef,
    pub title: String,
    pub at_s: Option<u32>,
    pub page: Option<u32>,
    pub heading_path: Vec<String>,
    pub chunk_id: Option<String>,
    pub pinned: bool,
    #[serde(default)]
    pub cite: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SearchMode {
    #[default]
    Hybrid,
    Keyword,
    Semantic,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct SearchFilters {
    pub folders: Vec<FolderRef>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub kinds: Vec<ChunkKind>,
    pub include_trash: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SearchQuery {
    pub text: String,
    pub filters: SearchFilters,
    pub mode: SearchMode,
    pub limit: u32,
    pub offset: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SearchHit {
    pub chunk_id: String,
    pub kind: ChunkKind,
    pub source: SourceRef,
    pub folder_title: String,
    pub snippet: String,
    pub highlights: Vec<(u32, u32)>,
    pub tags: Vec<String>,
    pub when: Option<String>,
    pub score: f32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FacetCount {
    pub folder: FolderRef,
    pub count: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SearchResults {
    pub hits: Vec<SearchHit>,
    pub total: u32,
    pub took_ms: u32,
    pub mode_used: SearchMode,
    pub facets: Vec<FacetCount>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SemanticState {
    Off,
    ModelMissing,
    Building { done: u32, total: u32 },
    Ready,
    Failed { error: AppError },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct IndexStatus {
    pub files: u32,
    pub chunks: u32,
    pub pending: u32,
    pub semantic: SemanticState,
    pub embedder_model: Option<String>,
    pub last_error: Option<AppError>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EmbedderInfo {
    pub id: String,
    pub name: String,
    pub dim: u32,
    pub size_mb: u32,
    pub installed: bool,
    pub installing: bool,
    pub license: String,
    pub license_url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct ContextPack {
    pub instructions: Option<crate::ContextChunk>,
    pub pinned: Vec<crate::ContextChunk>,
    pub relevant: Vec<crate::ContextChunk>,
    pub withheld: u32,
    pub pinned_dropped: u32,
    #[serde(default)]
    pub unsearched: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum ReindexScope {
    All,
    Item(Ulid),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum IndexItemKind {
    Call,
    Doc,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct IndexItem {
    pub id: Ulid,
    pub kind: IndexItemKind,
    pub folder: FolderRef,
    pub title: String,
    pub tags: Vec<String>,
    pub when: Option<String>,
    pub md: String,
    pub content_hash: String,
    pub pinned: bool,
    pub deleted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct IndexFolder {
    pub folder: FolderRef,
    pub title: String,
    pub allow_cloud: bool,
    pub instructions: String,
    pub tags: Vec<String>,
}

pub trait SearchIndex: Send + Sync {
    fn search(&self, q: &SearchQuery) -> Result<SearchResults>;
    fn status(&self) -> IndexStatus;
    fn reindex(&self, scope: ReindexScope) -> Result<()>;
    fn upsert(&self, item: &IndexItem) -> Result<()>;
    fn upsert_folder(&self, folder: &IndexFolder) -> Result<()>;
    fn known(&self) -> Result<Vec<(Ulid, String)>>;
    fn remove(&self, id: &Ulid, purge: bool) -> Result<()>;
}
