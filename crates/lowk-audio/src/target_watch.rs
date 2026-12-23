use crate::AudioEvent;
use std::time::{Duration, Instant};

const GRACE: Duration = Duration::from_secs(3);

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
}
