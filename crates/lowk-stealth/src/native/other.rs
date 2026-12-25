use crate::backend::{unavailable, WindowBackend};
use crate::RawWindow;
use lowk_types::Result;
use std::sync::Arc;

pub fn make_backend(_w: &RawWindow) -> Result<Arc<dyn WindowBackend>> {
    Err(unavailable("stealth is only implemented for macOS and Windows"))
}

pub fn install_observers(
    _overlay: &RawWindow,
    _on_change: Arc<dyn Fn() + Send + Sync>,
    _on_displays: Arc<dyn Fn() + Send + Sync>,
) {
}
