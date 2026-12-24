use crate::AudioEvent;
use lowk_types::SystemIssue;
use std::time::{Duration, Instant};

const GRACE: Duration = Duration::from_secs(3);
const FAILURES_BEFORE_REPORT: u32 = 3;

#[derive(Default)]
pub struct SystemFaults(u32);

impl SystemFaults {
    pub fn failed(&mut self, issue: SystemIssue) -> Option<AudioEvent> {
        self.0 = self.0.saturating_add(1);
        (self.0 == FAILURES_BEFORE_REPORT).then_some(AudioEvent::System(Some(issue)))
    }

    pub fn working(&mut self) -> Option<AudioEvent> {
        (std::mem::take(&mut self.0) >= FAILURES_BEFORE_REPORT).then_some(AudioEvent::System(None))
    }
}

#[derive(Default)]
pub struct TargetWatch {
    missing_since: Option<Instant>,
    reported: bool,
}

impl TargetWatch {
    pub fn missing(&mut self, now: Instant) -> Option<AudioEvent> {
        let since = *self.missing_since.get_or_insert(now);
        if self.reported || now.duration_since(since) < GRACE {
            return None;
        }
        self.reported = true;
        Some(AudioEvent::TargetLost)
    }

    pub fn present(&mut self) -> Option<AudioEvent> {
        self.missing_since = None;
        std::mem::take(&mut self.reported).then_some(AudioEvent::TargetRestored)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_loss_and_return_is_reported_once_after_the_grace() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let mut w = TargetWatch::default();
        assert_eq!(w.present(), None);
        assert_eq!(w.missing(at(0)), None);
        assert_eq!(w.missing(at(2_999)), None);
        assert_eq!(w.present(), None, "a short gap is silent");
        assert_eq!(w.missing(at(4_000)), None, "the grace starts over");
        assert_eq!(w.missing(at(7_000)), Some(AudioEvent::TargetLost));
        assert_eq!(w.missing(at(9_000)), None);
        assert_eq!(w.present(), Some(AudioEvent::TargetRestored));
        assert_eq!(w.present(), None);
        assert_eq!(w.missing(at(10_000)), None);
        assert_eq!(w.missing(at(13_000)), Some(AudioEvent::TargetLost));
    }

    #[test]
    fn a_system_capture_that_keeps_failing_is_reported_once_until_it_works() {
        let mut f = SystemFaults::default();
        let failed = |f: &mut SystemFaults| f.failed(SystemIssue::Failed);
        assert_eq!(f.working(), None);
        assert_eq!((failed(&mut f), failed(&mut f)), (None, None));
        assert_eq!(f.working(), None, "a short gap is silent");
        assert_eq!((failed(&mut f), failed(&mut f)), (None, None));
        assert_eq!(
            failed(&mut f),
            Some(AudioEvent::System(Some(SystemIssue::Failed)))
        );
        assert_eq!(failed(&mut f), None);
        assert_eq!(f.working(), Some(AudioEvent::System(None)));
        assert_eq!(f.working(), None);
    }
}
