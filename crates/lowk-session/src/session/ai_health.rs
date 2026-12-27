use super::Inner;
use lowk_types::{AiIssue, AppError, AppEvent, CallId};
use std::time::Instant;

const FAILURES_BEFORE_NOTICE: u32 = 2;

#[derive(Default)]
pub(super) struct AiHealth {
    failures: u32,
    retry_at: Option<Instant>,
    pub(super) shown: Option<(AiIssue, Option<String>)>,
}

impl AiHealth {
    pub(super) fn waiting(&self) -> bool {
        self.retry_at.is_some_and(|t| Instant::now() < t)
    }
}

impl Inner {
    pub(super) fn ai_result(&self, call: Option<CallId>, result: Result<(), &AppError>) {
        let issue = match result {
            Ok(()) => None,
            Err(e) => match AiIssue::of(e) {
                Some(issue) => Some(issue),
                None => return,
            },
        };
        let service = result.err().and_then(|e| e.params.get("service").cloned());
        let early_send_on = self.deps.settings.get().llm.presend;
        let changed = {
            let mut c = self.core();
            if c.state.call != call {
                return;
            }
            let before = c.ai.shown.clone();
            match issue {
                None => c.ai = AiHealth::default(),
                Some(issue) => {
                    c.ai.failures += 1;
                    let pause = self.deps.presend_every * (1 << (c.ai.failures - 1).min(10));
                    c.ai.retry_at = Some(Instant::now() + pause.min(self.deps.presend_max_wait));
                    if early_send_on && (issue == AiIssue::Credit || c.ai.failures >= FAILURES_BEFORE_NOTICE)
                    {
                        c.ai.shown = Some((issue, service));
                    }
                }
            }
            (before != c.ai.shown).then(|| c.ai.shown.clone())
        };
        if let Some(shown) = changed {
            let (issue, service) = shown.map_or((None, None), |(issue, service)| (Some(issue), service));
            self.bus.emit(AppEvent::AiHealth { issue, service });
        }
    }
}
