use lowk_types::Result;
use std::sync::Arc;

pub mod cloud;
pub mod fake;
pub mod local;

pub use cloud::CloudEmbedder;
pub use fake::HashEmbedder;
pub use local::{find_worker, gemma_assets, gemma_info, LocalEmbedder, GEMMA_ENGINE_ID};

const QUERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

pub trait Embedder: Send + Sync {
    fn id(&self) -> &str;
    fn dim(&self) -> usize;
    fn is_cloud(&self) -> bool {
        false
    }
    fn format_doc(&self, title: &str, text: &str) -> String {
        let t = if title.trim().is_empty() { "none" } else { title };
        format!("title: {t} | text: {text}")
    }
    fn format_query(&self, q: &str) -> String {
        format!("task: search result | query: {q}")
    }
    fn embed_docs(&self, texts: &[String]) -> Result<Vec<Vec<f32>>>;
    fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        self.embed_docs(&[text.to_string()])?
            .pop()
            .ok_or_else(|| lowk_types::AppError::new(lowk_types::ErrorCode::EmbedFailed))
    }
}

pub type SharedEmbedder = Arc<dyn Embedder>;

pub(crate) fn truncate(mut v: Vec<f32>, dim: usize) -> Vec<f32> {
    v.truncate(dim);
    v
}
