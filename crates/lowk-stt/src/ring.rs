use lowk_types::{Frame16k, MonoNs};
use std::collections::VecDeque;

const RATE: u64 = 16_000;

struct Mark {
    t: MonoNs,
    start: u64,
}

pub struct PcmRing {
    max_samples: usize,
    base: u64,
    buf: VecDeque<f32>,
    marks: VecDeque<Mark>,
}

fn ns_to_samples(ns: u64) -> u64 {
    ns * RATE / 1_000_000_000
}

impl PcmRing {
    pub fn new(seconds: u32) -> Self {
        Self {
            max_samples: seconds as usize * RATE as usize,
            base: 0,
            buf: VecDeque::new(),
            marks: VecDeque::new(),
        }
    }

    fn total(&self) -> u64 {
        self.base + self.buf.len() as u64
    }

    pub fn push(&mut self, f: &Frame16k) {
        self.marks.push_back(Mark {
            t: f.t_mono_ns,
            start: self.total(),
        });
        self.buf.extend(f.pcm.iter().copied());
        if self.buf.len() > self.max_samples {
            let drop = self.buf.len() - self.max_samples;
            self.buf.drain(..drop);
            self.base += drop as u64;
        }
        while self.marks.get(1).is_some_and(|m| m.start <= self.base) {
            self.marks.pop_front();
        }
    }

    fn pos(&self, t: MonoNs) -> u64 {
        let i = self.marks.partition_point(|m| m.t <= t);
        let Some(m) = i.checked_sub(1).map(|j| &self.marks[j]) else {
            return self.base;
        };
        let end = self.marks.get(i).map_or(self.total(), |n| n.start);
        (m.start + ns_to_samples(t - m.t)).min(end).max(self.base)
    }

    pub fn cut(&self, from: MonoNs, to: MonoNs) -> Option<Vec<f32>> {
        if to <= from {
            return None;
        }
        let (a, b) = (self.pos(from), self.pos(to));
        if a >= b {
            return None;
        }
        Some(
            self.buf
                .iter()
                .skip((a - self.base) as usize)
                .take((b - a) as usize)
                .copied()
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lowk_types::Stream;

    fn fr(t_ms: u64, v: f32) -> Frame16k {
        Frame16k {
            stream: Stream::Me,
            t_mono_ns: t_ms * 1_000_000,
            pcm: vec![v; 320],
        }
    }

    #[test]
    fn cuts_by_time_and_evicts_old_audio() {
        let mut r = PcmRing::new(1);
        for i in 0..100u64 {
            r.push(&fr(i * 20, i as f32));
        }
        assert!(r.cut(0, 500_000_000).is_none() || r.cut(0, 500_000_000).unwrap().is_empty());
        let c = r.cut(1_000_000_000, 1_040_000_000).unwrap();
        assert_eq!(c.len(), 640);
        assert_eq!(c[0], 50.0);
        assert_eq!(c[320], 51.0);
    }

    fn cut_values(r: &PcmRing, from_ms: u64, to_ms: u64) -> Vec<f32> {
        let c = r.cut(from_ms * 1_000_000, to_ms * 1_000_000).unwrap();
        c.chunks(320).map(|x| x[0]).collect()
    }

    #[test]
    fn gaps_do_not_shift_later_audio() {
        let mut r = PcmRing::new(10);
        r.push(&fr(0, 1.0));
        r.push(&fr(100, 2.0));
        r.push(&fr(120, 3.0));
        assert_eq!(cut_values(&r, 100, 140), vec![2.0, 3.0]);
        assert_eq!(cut_values(&r, 0, 20), vec![1.0]);
    }

    #[test]
    fn compressed_and_jittery_timestamps_keep_frames_aligned() {
        let mut r = PcmRing::new(60);
        let mut t = 0u64;
        for i in 0..2000u64 {
            t += if i % 7 == 0 { 1 } else { 19 };
            r.push(&fr(t, i as f32));
        }
        for i in [10u64, 500, 1500, 1990] {
            let at = {
                let mut t = 0u64;
                for k in 0..=i {
                    t += if k % 7 == 0 { 1 } else { 19 };
                }
                t
            };
            let v = cut_values(&r, at, at + 1);
            assert_eq!(v, vec![i as f32], "frame {i}");
        }
    }
}
