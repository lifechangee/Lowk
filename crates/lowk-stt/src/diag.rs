use lowk_types::{now_mono_ns, MonoNs, Percentiles, Stream, StreamDiag, SttEvent, SttKind, UttId};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;

const WINDOW: usize = 2000;

#[derive(Default)]
pub struct Window(Mutex<VecDeque<u32>>);

impl Window {
    pub fn record(&self, ms: u32) {
        let mut w = self.0.lock().unwrap();
        if w.len() == WINDOW {
            w.pop_front();
        }
        w.push_back(ms);
    }
    pub fn percentiles(&self) -> Percentiles {
        let mut v: Vec<u32> = self.0.lock().unwrap().iter().copied().collect();
        percentiles(&mut v)
    }
}

pub fn percentiles(v: &mut [u32]) -> Percentiles {
    if v.is_empty() {
        return Percentiles::default();
    }
    v.sort_unstable();
    let at = |q: f64| v[(((v.len() as f64) * q).ceil() as usize).clamp(1, v.len()) - 1];
    Percentiles {
        samples: v.len() as u32,
        p50_ms: at(0.50),
        p95_ms: at(0.95),
        max_ms: *v.last().unwrap(),
    }
}

const AUDIO_GAP_NS: u64 = 2_000_000_000;

const DELAY_WINDOW_NS: u64 = 60_000_000_000;

#[derive(Default)]
struct Delay {
    since_ns: MonoNs,
    lags: Vec<u32>,
    open: HashMap<UttId, MonoNs>,
    gap_ns: u64,
}

impl Delay {
    fn note(&mut self, ev: &SttEvent, lag: u32) -> Option<(Percentiles, u64)> {
        let now = ev.t_emit_ns;
        let full = !self.lags.is_empty() && now.saturating_sub(self.since_ns) >= DELAY_WINDOW_NS;
        let done = full.then(|| {
            let line = (percentiles(&mut self.lags), self.gap_ns / 1_000_000);
            self.lags.clear();
            self.gap_ns = 0;
            line
        });
        if self.lags.is_empty() {
            self.since_ns = now;
        }
        self.lags.push(lag);
        let before = match ev.kind {
            SttKind::Partial => self.open.insert(ev.utt, now),
            SttKind::Final => self.open.remove(&ev.utt),
        };
        if let Some(before) = before {
            self.gap_ns = self.gap_ns.max(now.saturating_sub(before));
        }
        done
    }
}

#[derive(Default)]
pub struct StreamStats {
    delay: Mutex<Delay>,
    pub emit_lag: Window,
    pub final_lag: Window,
    pub pushed_ns: AtomicU64,
    pub acked_ns: AtomicU64,
    pub resumed_ns: AtomicU64,
    pub restarts: AtomicU32,
    pub dropped_frames: AtomicU64,
}

impl StreamStats {
    pub fn note_pushed(&self, end_ns: MonoNs) {
        let caught_up = u64::from(self.backlog_ms()) * 1_000_000 <= AUDIO_GAP_NS;
        let before = self.pushed_ns.swap(end_ns, Ordering::Relaxed);
        if caught_up && before != 0 && end_ns.saturating_sub(before) > AUDIO_GAP_NS {
            self.resumed_ns.store(end_ns, Ordering::Relaxed);
        }
    }
    pub fn note_acked(&self, end_ns: MonoNs) {
        self.acked_ns.fetch_max(end_ns, Ordering::Relaxed);
    }
    pub fn note_event(&self, ev: &SttEvent) {
        self.note_acked(ev.t_audio_end_ns);
        let lag = (ev.t_emit_ns.saturating_sub(ev.t_audio_end_ns) / 1_000_000) as u32;
        match ev.kind {
            SttKind::Partial => self.emit_lag.record(lag),
            SttKind::Final => self.final_lag.record(lag),
        }
        let done = self.delay.lock().unwrap().note(ev, lag);
        if let Some((p, gap_ms)) = done {
            tracing::info!(
                stream = ?ev.stream,
                updates = p.samples,
                p50_ms = p.p50_ms,
                max_ms = p.max_ms,
                gap_ms,
                "subtitle delay"
            );
        }
    }
    pub fn backlog_ms(&self) -> u32 {
        let p = self.pushed_ns.load(Ordering::Relaxed);
        let a = self
            .acked_ns
            .load(Ordering::Relaxed)
            .max(self.resumed_ns.load(Ordering::Relaxed));
        (p.saturating_sub(a) / 1_000_000).min(u32::MAX as u64) as u32
    }
    pub fn diag(&self, stream: Stream) -> StreamDiag {
        StreamDiag {
            stream,
            emit_lag: self.emit_lag.percentiles(),
            final_lag: self.final_lag.percentiles(),
            backlog_ms: self.backlog_ms(),
            restarts: self.restarts.load(Ordering::Relaxed),
            dropped_frames: self.dropped_frames.load(Ordering::Relaxed),
        }
    }
}

pub fn now_ms() -> u64 {
    now_mono_ns() / 1_000_000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_nearest_rank() {
        let mut v: Vec<u32> = (1..=100).collect();
        let p = percentiles(&mut v);
        assert_eq!((p.p50_ms, p.p95_ms, p.max_ms, p.samples), (50, 95, 100, 100));
        assert_eq!(percentiles(&mut []).samples, 0);
    }

    fn update(utt: u64, kind: SttKind, at_s: u64) -> SttEvent {
        SttEvent {
            stream: Stream::Me,
            utt,
            rev: 0,
            kind,
            text: String::new(),
            lang: None,
            lang_src: None,
            t_start_ns: 0,
            t_audio_end_ns: 0,
            t_emit_ns: at_s * 1_000_000_000,
        }
    }

    #[test]
    fn subtitle_delay_reports_once_a_window_with_gaps_inside_a_phrase_only() {
        let mut d = Delay::default();
        for (utt, kind, at_s, lag) in [
            (1, SttKind::Partial, 1, 100),
            (1, SttKind::Partial, 4, 300),
            (1, SttKind::Final, 5, 200),
            (2, SttKind::Partial, 40, 100),
            (2, SttKind::Partial, 41, 100),
        ] {
            assert!(d.note(&update(utt, kind, at_s), lag).is_none());
        }
        let (p, gap_ms) = d.note(&update(2, SttKind::Partial, 61), 900).unwrap();
        assert_eq!((p.samples, p.p50_ms, p.max_ms, gap_ms), (5, 100, 300, 3000));
        assert!(d.note(&update(2, SttKind::Final, 62), 100).is_none());
        let (p, gap_ms) = d.note(&update(3, SttKind::Partial, 200), 100).unwrap();
        assert_eq!((p.samples, p.max_ms, gap_ms), (2, 900, 20_000));
    }

    #[test]
    fn a_gap_in_the_audio_is_not_a_backlog() {
        let s = StreamStats::default();
        s.note_pushed(1_000_000_000);
        s.note_acked(1_000_000_000);
        s.note_pushed(601_000_000_000);
        assert_eq!(s.backlog_ms(), 0);
        s.note_pushed(601_500_000_000);
        assert_eq!(s.backlog_ms(), 500);
    }

    #[test]
    fn a_gap_does_not_hide_a_real_backlog() {
        let s = StreamStats::default();
        s.note_pushed(1_000_000_000);
        s.note_acked(1_000_000_000);
        for t in 2..=10u64 {
            s.note_pushed(t * 1_000_000_000);
        }
        s.note_pushed(20_000_000_000);
        assert_eq!(s.backlog_ms(), 19_000);
    }

    #[test]
    fn backlog_is_pushed_minus_acked() {
        let s = StreamStats::default();
        s.note_pushed(3_000_000_000);
        s.note_acked(1_000_000_000);
        assert_eq!(s.backlog_ms(), 2000);
        s.note_acked(500_000_000);
        assert_eq!(s.backlog_ms(), 2000);
    }
}
