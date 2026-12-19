use super::{Engines, Inner};
use lowk_types::*;
use std::sync::Arc;
use std::time::{Duration, Instant};

const BEHIND_POLL: Duration = Duration::from_secs(1);
const BEHIND_SHOW_MS: u32 = 3_000;
const BEHIND_HIDE_MS: u32 = 2_000;

pub(crate) fn behind_state(prev: SttBehind, backlog_ms: u32, dropped: bool) -> SttBehind {
    let limit = if prev.seconds > 0 {
        BEHIND_HIDE_MS
    } else {
        BEHIND_SHOW_MS
    };
    SttBehind {
        seconds: if backlog_ms >= limit {
            (backlog_ms + 500) / 1000
        } else {
            0
        },
        dropped: prev.dropped || dropped,
    }
}

pub(super) fn spawn(inner: &Arc<Inner>, engines: &Engines) {
    let me = Arc::downgrade(inner);
    let engines = Arc::downgrade(engines);
    let spawned = std::thread::Builder::new()
        .name("lowk-stt-watch".into())
        .spawn(move || {
            let mut shown = false;
            let mut behind = SttBehind::default();
            let mut checked: Option<Instant> = None;
            loop {
                let (Some(i), Some(es)) = (me.upgrade(), engines.upgrade()) else {
                    break;
                };
                let alive = i.core().engines.as_ref().is_some_and(|c| Arc::ptr_eq(c, &es));
                let loading = alive && !es.values().all(|e| e.lock().unwrap().is_ready());
                if loading != shown {
                    shown = loading;
                    i.core().stt_loading = loading;
                    i.bus.emit(AppEvent::SttLoading(loading));
                }
                if alive && checked.is_none_or(|t| t.elapsed() >= BEHIND_POLL) {
                    checked = Some(Instant::now());
                    let (backlog_ms, dropped) = es.values().fold((0, false), |(b, d), e| {
                        let e = e.lock().unwrap();
                        let lost = e.stats().is_some_and(|s| s.dropped_frames > 0);
                        (b.max(e.backlog_ms()), d || lost)
                    });
                    let next = behind_state(behind, if loading { 0 } else { backlog_ms }, dropped);
                    if next != behind {
                        behind = next;
                        i.bus.emit(AppEvent::SttBehind(next));
                    }
                }
                if !alive {
                    break;
                }
                drop((i, es));
                std::thread::sleep(Duration::from_millis(150));
            }
        });
    if let Err(e) = spawned {
        tracing::warn!(?e, "cannot watch the speech engines");
    }
}
