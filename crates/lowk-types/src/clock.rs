use std::sync::atomic::{AtomicI32, Ordering};

const UNSET: i32 = i32::MIN;
static START_OFFSET_SECS: AtomicI32 = AtomicI32::new(UNSET);

pub fn set_local_offset_secs(secs: i32) {
    START_OFFSET_SECS.store(secs, Ordering::Relaxed);
}

pub fn local_offset_secs() -> Option<i32> {
    match START_OFFSET_SECS.load(Ordering::Relaxed) {
        UNSET => None,
        s => Some(s),
    }
}
