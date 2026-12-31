use lowk_types::{SessionClock, Stream, SttEvent, SttKind, TranscriptLine, UttId};
use std::collections::HashMap;

const SEARCH_SPAN_S: u32 = 30;
const SEARCH_CHARS: usize = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied {
    Inserted(u64),
    Updated(u64),
    Stale,
}

#[derive(Clone, Debug)]
struct Entry {
    line: TranscriptLine,
    rev: u32,
    t_start_ns: u64,
    sent: Option<String>,
}

impl Entry {
    fn changed_since_sent(&self) -> bool {
        self.sent
            .as_deref()
            .is_some_and(|s| !words(s).eq(words(&self.line.text)))
    }
}

fn words(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
}

pub fn latest_question<'a>(
    lines: impl DoubleEndedIterator<Item = &'a TranscriptLine> + Clone,
) -> Option<&'a TranscriptLine> {
    lines
        .clone()
        .rev()
        .find(|l| l.stream == Stream::System)
        .or_else(|| lines.last())
}

#[derive(Default)]
pub struct TranscriptBuf {
    entries: Vec<Entry>,
    index: HashMap<(Stream, UttId), usize>,
    next_seq: u64,
}

impl TranscriptBuf {
    pub fn apply(&mut self, ev: &SttEvent, clock: &SessionClock) -> Applied {
        let is_final = ev.kind == SttKind::Final;
        if let Some(&i) = self.index.get(&(ev.stream, ev.utt)) {
            let e = &mut self.entries[i];
            let accept = if e.line.is_final {
                is_final && ev.rev > e.rev
            } else if is_final {
                ev.rev >= e.rev
            } else {
                ev.rev > e.rev
            };
            if !accept {
                return Applied::Stale;
            }
            e.rev = ev.rev;
            e.line.text = ev.text.clone();
            e.line.is_final = is_final;
            return Applied::Updated(e.line.seq);
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        self.index.insert((ev.stream, ev.utt), self.entries.len());
        self.entries.push(Entry {
            line: TranscriptLine {
                seq,
                stream: ev.stream,
                offset_s: (clock.offset_ns(ev.t_start_ns) / 1_000_000_000) as u32,
                text: ev.text.clone(),
                is_final,
                correction: false,
            },
            rev: ev.rev,
            t_start_ns: ev.t_start_ns,
            sent: None,
        });
        Applied::Inserted(seq)
    }

    pub fn lines(&self) -> Vec<TranscriptLine> {
        self.entries.iter().map(|e| e.line.clone()).collect()
    }

    pub fn since(&self, from_seq: u64) -> Vec<TranscriptLine> {
        self.entries
            .iter()
            .filter(|e| e.line.seq >= from_seq)
            .map(|e| e.line.clone())
            .collect()
    }

    pub fn snapshot_for_ask(&self, from_seq: u64) -> Vec<TranscriptLine> {
        self.entries
            .iter()
            .filter(|e| e.line.seq >= from_seq || e.changed_since_sent())
            .map(|e| TranscriptLine {
                correction: e.changed_since_sent(),
                ..e.line.clone()
            })
            .filter(|l| !l.text.trim().is_empty())
            .collect()
    }

    pub fn question(&self, new_from: u64, fixed: &[u64]) -> Option<&TranscriptLine> {
        let spoken = self.entries.iter().filter(|e| !e.line.text.trim().is_empty());
        let new = spoken.clone().filter(|e| e.line.seq >= new_from).map(|e| &e.line);
        latest_question(new).or_else(|| {
            latest_question(
                spoken
                    .filter(|e| e.changed_since_sent() || fixed.contains(&e.line.seq))
                    .map(|e| &e.line),
            )
        })
    }

    pub fn search_text(&self, question: &TranscriptLine) -> String {
        let mut parts = vec![question.text.trim()];
        let mut chars = parts[0].chars().count();
        let before = self
            .entries
            .iter()
            .rev()
            .map(|e| &e.line)
            .filter(|l| l.seq < question.seq && l.stream == question.stream && !l.text.trim().is_empty());
        for l in before {
            chars += 1 + l.text.trim().chars().count();
            if question.offset_s.saturating_sub(l.offset_s) > SEARCH_SPAN_S || chars > SEARCH_CHARS {
                break;
            }
            parts.push(l.text.trim());
        }
        parts.reverse();
        parts.join(" ")
    }

    pub fn mark_sent(&mut self, lines: &[TranscriptLine]) {
        for l in lines {
            if let Some(e) = self.entries.iter_mut().find(|e| e.line.seq == l.seq) {
                e.sent = Some(l.text.clone());
            }
        }
    }

    pub fn final_prefix(&self, from_seq: u64) -> (Vec<TranscriptLine>, u64) {
        let open = self.since(from_seq);
        let upto = open.iter().find(|l| !l.is_final).map_or(self.next_seq, |l| l.seq);
        let lines = self
            .snapshot_for_ask(from_seq)
            .into_iter()
            .filter(|l| l.is_final && l.seq < upto)
            .collect();
        (lines, upto)
    }

    pub fn recap(&self, now_s: u32) -> Vec<TranscriptLine> {
        self.last_secs(now_s, 300)
    }

    pub fn last_secs(&self, now_s: u32, secs: u32) -> Vec<TranscriptLine> {
        let cutoff = now_s.saturating_sub(secs);
        self.lines()
            .into_iter()
            .filter(|l| l.offset_s >= cutoff && l.offset_s <= now_s && !l.text.trim().is_empty())
            .collect()
    }

    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }

    pub fn get(&self, stream: Stream, utt: UttId) -> Option<&TranscriptLine> {
        self.index.get(&(stream, utt)).map(|&i| &self.entries[i].line)
    }

    pub fn t_start(&self, seq: u64) -> Option<u64> {
        self.entries
            .iter()
            .find(|e| e.line.seq == seq)
            .map(|e| e.t_start_ns)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clock() -> SessionClock {
        SessionClock {
            t0_mono: 1_000_000_000,
            t0_wall_ms: 0,
        }
    }
    fn ev(stream: Stream, utt: UttId, rev: u32, kind: SttKind, text: &str) -> SttEvent {
        SttEvent {
            stream,
            utt,
            rev,
            kind,
            text: text.into(),
            lang: None,
            lang_src: None,
            t_start_ns: 4_000_000_000,
            t_audio_end_ns: 5_000_000_000,
            t_emit_ns: 5_000_000_000,
        }
    }

    #[test]
    fn recap_uses_only_last_five_minutes() {
        let mut t = TranscriptBuf::default();
        for (id, sec) in [(1, 99), (2, 100), (3, 400), (4, 401)] {
            let mut event = ev(Stream::System, id, 0, SttKind::Final, "speech");
            event.t_start_ns = clock().t0_mono + sec * 1_000_000_000;
            t.apply(&event, &clock());
        }
        assert_eq!(
            t.recap(400).iter().map(|l| l.offset_s).collect::<Vec<_>>(),
            vec![100, 400]
        );
    }

    #[test]
    fn last_secs_is_a_window_ending_now() {
        let mut t = TranscriptBuf::default();
        for (id, sec) in [(1, 10), (2, 40), (3, 100), (4, 130)] {
            let mut event = ev(Stream::System, id, 0, SttKind::Final, "speech");
            event.t_start_ns = clock().t0_mono + sec * 1_000_000_000;
            t.apply(&event, &clock());
        }
        let secs = |now, w| t.last_secs(now, w).iter().map(|l| l.offset_s).collect::<Vec<_>>();
        assert_eq!(secs(130, 60), vec![100, 130]);
        assert_eq!(secs(105, 60), vec![100]);
        assert_eq!(secs(130, 300), vec![10, 40, 100, 130]);
    }

    #[test]
    fn partials_revise_in_place_and_keep_seq() {
        let mut t = TranscriptBuf::default();
        let c = clock();
        let p = SttKind::Partial;
        assert_eq!(
            t.apply(&ev(Stream::System, 1, 0, p, "при"), &c),
            Applied::Inserted(0)
        );
        assert_eq!(
            t.apply(&ev(Stream::System, 1, 1, p, "привет"), &c),
            Applied::Updated(0)
        );
        assert_eq!(t.apply(&ev(Stream::Me, 1, 0, p, "да"), &c), Applied::Inserted(1));
        let l = t.lines();
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].text, "привет");
        assert_eq!(l[0].offset_s, 3);
        assert!(!l[0].is_final);
    }

    #[test]
    fn stale_and_duplicate_revisions_are_ignored() {
        let mut t = TranscriptBuf::default();
        let c = clock();
        let p = SttKind::Partial;
        t.apply(&ev(Stream::Me, 1, 2, p, "три слова тут"), &c);
        assert_eq!(t.apply(&ev(Stream::Me, 1, 1, p, "три"), &c), Applied::Stale);
        assert_eq!(t.apply(&ev(Stream::Me, 1, 2, p, "dup"), &c), Applied::Stale);
        assert_eq!(t.lines()[0].text, "три слова тут");
    }

    #[test]
    fn final_closes_line_and_blocks_late_partials() {
        let mut t = TranscriptBuf::default();
        let c = clock();
        t.apply(&ev(Stream::Me, 1, 0, SttKind::Partial, "ну"), &c);
        let f = SttKind::Final;
        assert_eq!(
            t.apply(&ev(Stream::Me, 1, 0, f, "Ну да."), &c),
            Applied::Updated(0)
        );
        assert!(t.lines()[0].is_final);
        let late = ev(Stream::Me, 1, 5, SttKind::Partial, "ну да ладно");
        assert_eq!(t.apply(&late, &c), Applied::Stale);
        assert_eq!(t.apply(&ev(Stream::Me, 1, 0, f, "x"), &c), Applied::Stale);
        assert_eq!(
            t.apply(&ev(Stream::Me, 1, 1, f, "Ну да!"), &c),
            Applied::Updated(0)
        );
        assert_eq!(t.lines()[0].text, "Ну да!");
        assert!(t.lines()[0].is_final);
    }

    #[test]
    fn same_utt_id_on_different_streams_is_independent() {
        let mut t = TranscriptBuf::default();
        let c = clock();
        t.apply(&ev(Stream::Me, 1, 0, SttKind::Final, "a"), &c);
        t.apply(&ev(Stream::System, 1, 0, SttKind::Final, "b"), &c);
        assert_eq!(t.len(), 2);
        assert_eq!(t.get(Stream::System, 1).unwrap().text, "b");
    }

    #[test]
    fn snapshot_for_ask_includes_open_partials_immediately() {
        let mut t = TranscriptBuf::default();
        let c = clock();
        t.apply(
            &ev(Stream::System, 1, 0, SttKind::Final, "Расскажи про проект."),
            &c,
        );
        t.apply(
            &ev(Stream::System, 2, 0, SttKind::Partial, "а какие были метр"),
            &c,
        );
        let s = t.snapshot_for_ask(0);
        assert_eq!(s.len(), 2);
        assert!(!s[1].is_final);
        assert_eq!(s[1].text, "а какие были метр");
        t.apply(
            &ev(Stream::System, 1, 1, SttKind::Final, "Расскажи про проект!"),
            &c,
        );
        assert_eq!(t.get(Stream::System, 1).unwrap().text, "Расскажи про проект!");
    }

    #[test]
    fn a_line_corrected_after_it_was_sent_is_sent_again_once() {
        let mut t = TranscriptBuf::default();
        let c = clock();
        let texts = |l: Vec<TranscriptLine>| l.into_iter().map(|l| l.text).collect::<Vec<_>>();
        t.apply(&ev(Stream::Me, 1, 0, SttKind::Final, "Привет."), &c);
        t.apply(
            &ev(Stream::System, 2, 0, SttKind::Partial, "что такое сиджем"),
            &c,
        );
        t.mark_sent(&t.snapshot_for_ask(0));
        let next = t.next_seq();
        t.apply(&ev(Stream::Me, 1, 1, SttKind::Final, "привет!"), &c);
        assert!(t.snapshot_for_ask(next).is_empty());
        t.apply(&ev(Stream::System, 2, 1, SttKind::Partial, "что такое CJM и"), &c);
        assert!(t.final_prefix(next).0.is_empty());
        t.apply(&ev(Stream::System, 2, 2, SttKind::Final, "Что такое CJM?"), &c);
        assert_eq!(texts(t.final_prefix(next).0), ["Что такое CJM?"]);
        let again = t.snapshot_for_ask(next);
        t.mark_sent(&again);
        assert_eq!(texts(again), ["Что такое CJM?"]);
        assert!(t.snapshot_for_ask(next).is_empty());
    }

    #[test]
    fn since_returns_tail_for_llm_cursor() {
        let mut t = TranscriptBuf::default();
        let c = clock();
        for u in 1..=4 {
            t.apply(&ev(Stream::Me, u, 0, SttKind::Final, "x"), &c);
        }
        assert_eq!(t.since(2).len(), 2);
        assert_eq!(t.since(t.next_seq()).len(), 0);
    }

    #[test]
    fn the_early_send_stops_before_the_first_unfinished_line() {
        let mut t = TranscriptBuf::default();
        let c = clock();
        t.apply(&ev(Stream::Me, 1, 0, SttKind::Final, "один"), &c);
        t.apply(&ev(Stream::System, 2, 1, SttKind::Partial, "дв"), &c);
        t.apply(&ev(Stream::Me, 3, 2, SttKind::Final, "три"), &c);
        let (lines, upto) = t.final_prefix(0);
        assert_eq!(lines.len(), 1);
        assert_eq!(upto, t.since(0)[1].seq);
        t.apply(&ev(Stream::System, 2, 1, SttKind::Final, "два"), &c);
        let (lines, upto) = t.final_prefix(upto);
        assert_eq!(lines.len(), 2);
        assert_eq!(upto, t.next_seq());
    }
}
