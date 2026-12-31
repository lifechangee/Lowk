use lowk_types::{MonoNs, Stream, SttEvent, SttKind};
use std::collections::VecDeque;

const OVERLAP_NS: u64 = 1_000_000_000;
const KEEP_NS: u64 = 60_000_000_000;
const COVERAGE: f32 = 0.6;
const FUZZY_MIN: usize = 4;
const FUZZY_SIM: f32 = 0.72;

#[derive(Default)]
pub struct EchoGuard {
    sys: VecDeque<(u64, MonoNs, MonoNs, Vec<String>)>,
}

pub fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .replace('ё', "е")
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

fn lev(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            cur[j] = (prev[j] + 1)
                .min(cur[j - 1] + 1)
                .min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
        }
        prev = cur;
    }
    prev[b.len()]
}

fn same_word(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (ca, cb): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if ca.len().min(cb.len()) < FUZZY_MIN {
        return false;
    }
    let m = ca.len().max(cb.len());
    1.0 - lev(&ca, &cb) as f32 / m as f32 >= FUZZY_SIM
}

fn sentences(text: &str) -> Vec<&str> {
    let mut out = vec![];
    let (mut start, mut at) = (0, 0);
    for chunk in text.split_inclusive(char::is_whitespace) {
        at += chunk.len();
        let word = chunk.trim_end().trim_end_matches(['"', '»', '”', ')']);
        if word.ends_with(['.', '?', '!', '…']) {
            out.push(&text[start..at]);
            start = at;
        }
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

fn needed_ns(t0: MonoNs, t1: MonoNs) -> u64 {
    OVERLAP_NS.min(t1.saturating_sub(t0) / 2)
}

fn take_echo(sentence: &str, pool: &mut Vec<&String>) -> bool {
    let mine = words(sentence);
    if mine.len() < 2 {
        return false;
    }
    let used: Vec<usize> = mine
        .iter()
        .filter_map(|w| pool.iter().position(|p| same_word(w, p)))
        .collect();
    let echo = used.len() as f32 / mine.len() as f32 >= COVERAGE;
    if echo {
        let mut i = 0;
        pool.retain(|_| {
            i += 1;
            !used.contains(&(i - 1))
        });
    }
    echo
}

impl EchoGuard {
    pub fn note_system(&mut self, ev: &SttEvent) {
        if ev.stream != Stream::System {
            return;
        }
        let w = words(&ev.text);
        if let Some(e) = self.sys.iter_mut().find(|e| e.0 == ev.utt) {
            e.2 = e.2.max(ev.t_audio_end_ns);
            e.3 = w;
        } else {
            self.sys.push_back((ev.utt, ev.t_start_ns, ev.t_audio_end_ns, w));
        }
        while self
            .sys
            .front()
            .is_some_and(|f| f.2 + KEEP_NS < ev.t_audio_end_ns)
        {
            self.sys.pop_front();
        }
    }

    fn overlapping(
        &self,
        t0: MonoNs,
        t1: MonoNs,
    ) -> impl Iterator<Item = &(u64, MonoNs, MonoNs, Vec<String>)> {
        let need = needed_ns(t0, t1);
        self.sys.iter().filter(move |e| e.1 <= t1 && e.2 >= t0 + need)
    }

    pub fn screen(&self, ev: SttEvent) -> Option<SttEvent> {
        let kept = self.filter_me(&ev);
        if let Some((overlap_ms, needed_ms)) = kept.as_ref().and_then(|k| self.near_miss(k)) {
            tracing::info!(utt = ev.utt, kind = ?ev.kind, overlap_ms, needed_ms, "echo guard kept Me speech below the overlap");
        }
        if kept.as_ref().is_some_and(|k| k.text == ev.text) {
            return kept;
        }
        let overlap_ms = self
            .overlapping(ev.t_start_ns, ev.t_audio_end_ns)
            .map(|e| (e.2.min(ev.t_audio_end_ns).saturating_sub(ev.t_start_ns)) / 1_000_000)
            .max()
            .unwrap_or(0);
        if kept.is_some() {
            tracing::info!(utt = ev.utt, kind = ?ev.kind, overlap_ms, "echo guard trimmed Me speech");
        } else {
            tracing::info!(utt = ev.utt, kind = ?ev.kind, chars = ev.text.chars().count(), overlap_ms, "echo guard dropped Me speech");
        }
        kept
    }

    fn near_miss(&self, ev: &SttEvent) -> Option<(u64, u64)> {
        if ev.stream != Stream::Me || ev.kind != SttKind::Final {
            return None;
        }
        let (t0, t1) = (ev.t_start_ns, ev.t_audio_end_ns);
        let need = needed_ns(t0, t1);
        let short = || {
            self.sys
                .iter()
                .filter(move |e| e.1 <= t1 && e.2 > t0 && e.2 < t0 + need)
        };
        let mut pool: Vec<&String> = short().flat_map(|e| e.3.iter()).collect();
        if !sentences(&ev.text).into_iter().any(|s| take_echo(s, &mut pool)) {
            return None;
        }
        let overlap = short().map(|e| e.2 - t0).max()?;
        Some((overlap / 1_000_000, need / 1_000_000))
    }

    pub fn filter_me(&self, ev: &SttEvent) -> Option<SttEvent> {
        if ev.stream != Stream::Me {
            return Some(ev.clone());
        }
        let mut pool: Vec<&String> = self
            .overlapping(ev.t_start_ns, ev.t_audio_end_ns)
            .flat_map(|e| e.3.iter())
            .collect();
        let kept: Vec<&str> = sentences(&ev.text)
            .into_iter()
            .filter(|s| !take_echo(s, &mut pool))
            .collect();
        let mut out = ev.clone();
        let text = kept.concat();
        if text != ev.text {
            out.text = text.trim().to_owned();
            if out.text.is_empty() {
                return None;
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 1_000_000_000;
    fn ev(stream: Stream, utt: u64, a: u64, b: u64, text: &str) -> SttEvent {
        SttEvent {
            stream,
            utt,
            rev: 0,
            kind: SttKind::Final,
            text: text.into(),
            lang: None,
            lang_src: None,
            t_start_ns: a * S,
            t_audio_end_ns: b * S,
            t_emit_ns: b * S,
        }
    }

    #[test]
    fn s4_echo_of_system_speech_is_dropped_even_with_asr_differences() {
        let mut g = EchoGuard::default();
        g.note_system(&ev(
            Stream::System,
            1,
            0,
            6,
            "Привет, рад познакомиться. Расскажи коротко, чем занимался последние два года.",
        ));
        let echo = ev(
            Stream::Me,
            1,
            1,
            7,
            "Привет, раз познакомиться. Расскажи коротко и чем занимался последние два года.",
        );
        assert!(g.filter_me(&echo).is_none());
    }

    #[test]
    fn s4_real_speech_survives_and_mixed_utterances_lose_only_the_echo() {
        let mut g = EchoGuard::default();
        g.note_system(&ev(
            Stream::System,
            1,
            0,
            4,
            "Расскажи кейс, где метрики не сошлись с ожиданиями.",
        ));
        let own = ev(Stream::Me, 1, 10, 14, "Мы запускали новый флоу, retention упал.");
        assert_eq!(g.filter_me(&own).unwrap().text, own.text);
        let mixed = ev(
            Stream::Me,
            2,
            1,
            12,
            "Расскажи кейс, где метрики не сошлись с ожиданиями. Да, был такой случай на прошлой работе.",
        );
        assert_eq!(
            g.filter_me(&mixed).unwrap().text,
            "Да, был такой случай на прошлой работе."
        );
    }

    #[test]
    fn s4_time_alignment_and_short_utterances() {
        let mut g = EchoGuard::default();
        g.note_system(&ev(Stream::System, 1, 0, 3, "Хорошо, давай сразу к цифрам."));
        assert!(g
            .filter_me(&ev(Stream::Me, 1, 300, 303, "Хорошо, давай сразу к цифрам."))
            .is_some());
        assert!(g.filter_me(&ev(Stream::Me, 2, 1, 2, "Хорошо.")).is_some());
        let mut p = ev(Stream::Me, 3, 1, 2, "Хорошо, давай сразу");
        p.kind = SttKind::Partial;
        assert!(g.filter_me(&p).is_none());
    }

    const QUESTION: &str = "Почему вы ушли с прошлой работы?";

    #[test]
    fn a_question_repeated_after_it_was_asked_stays() {
        let mut g = EchoGuard::default();
        g.note_system(&ev(Stream::System, 1, 0, 3, QUESTION));
        let mut repeat = ev(Stream::Me, 1, 3, 6, QUESTION);
        repeat.t_start_ns += S * 3 / 10;
        assert_eq!(g.filter_me(&repeat).unwrap().text, QUESTION);
    }

    #[test]
    fn echo_and_repeat_in_one_utterance_keep_one_copy() {
        let mut g = EchoGuard::default();
        g.note_system(&ev(Stream::System, 1, 0, 3, QUESTION));
        let both = ev(Stream::Me, 1, 0, 8, &format!("{QUESTION} {QUESTION}"));
        assert_eq!(g.filter_me(&both).unwrap().text, QUESTION);
    }

    fn at(stream: Stream, (a, b): (u64, u64), text: &str) -> SttEvent {
        let mut e = ev(stream, 1, 10, 10, text);
        e.t_start_ns += a * S / 1000;
        e.t_audio_end_ns += b * S / 1000;
        e
    }

    const LOCAL: (u64, u64) = (480, 640);
    const WORD_TIMES: (u64, u64) = (0, 0);

    fn stamped(stream: Stream, (a, b): (u64, u64), pad: (u64, u64), text: &str) -> SttEvent {
        at(stream, (1000 + a - pad.0, 1000 + b + pad.1), text)
    }

    #[test]
    fn a_short_question_loses_its_echo_and_keeps_its_repeat_with_each_engine_stamps() {
        const SHORT: &str = "Почему вы ушли?";
        for pad in [LOCAL, WORD_TIMES] {
            for d in [800, 1000, 1200] {
                let mut g = EchoGuard::default();
                g.note_system(&stamped(Stream::System, (0, d), pad, SHORT));
                let echo = stamped(Stream::Me, (300, d + 300), pad, SHORT);
                assert!(g.filter_me(&echo).is_none(), "echo {pad:?} {d}");
                let repeat = stamped(Stream::Me, (d + 300, 2 * d + 300), pad, SHORT);
                assert!(g.filter_me(&repeat).is_some(), "repeat {pad:?} {d}");
            }
        }
    }

    #[test]
    fn the_tail_of_a_split_echo_is_removed() {
        for pad in [LOCAL, WORD_TIMES] {
            let mut g = EchoGuard::default();
            g.note_system(&stamped(Stream::System, (0, 3000), pad, QUESTION));
            let tail = stamped(Stream::Me, (2400, 3300), pad, "прошлой работы?");
            assert!(g.filter_me(&tail).is_none(), "{pad:?}");
        }
    }

    #[test]
    fn what_is_not_echo_stays_byte_for_byte() {
        let mut g = EchoGuard::default();
        for text in [
            "Версия 3.14 готова",
            "node.js тоже.",
            "Ну... да, конечно",
            "Что?! Правда?..",
            " два  пробела. \n и строка ",
        ] {
            assert_eq!(g.filter_me(&ev(Stream::Me, 1, 0, 3, text)).unwrap().text, text);
        }
        g.note_system(&ev(Stream::System, 1, 0, 3, QUESTION));
        for (heard, kept) in [
            (
                format!("{QUESTION} Версия 3.14 готова,  node.js тоже"),
                "Версия 3.14 готова,  node.js тоже",
            ),
            (
                format!("Ну... да?! Ставим node.js 3.14. {QUESTION}"),
                "Ну... да?! Ставим node.js 3.14.",
            ),
        ] {
            assert_eq!(g.filter_me(&ev(Stream::Me, 1, 0, 6, &heard)).unwrap().text, kept);
        }
    }

    #[test]
    fn a_matching_line_below_the_needed_overlap_is_reported() {
        let mut g = EchoGuard::default();
        g.note_system(&at(Stream::System, (0, 3000), QUESTION));
        let repeat = at(Stream::Me, (2600, 4600), QUESTION);
        assert_eq!(g.near_miss(&repeat), Some((400, 1000)));
        let mut partial = repeat.clone();
        partial.kind = SttKind::Partial;
        assert_eq!(g.near_miss(&partial), None);
        assert_eq!(g.near_miss(&at(Stream::Me, (3300, 5000), QUESTION)), None);
        assert_eq!(
            g.near_miss(&at(Stream::Me, (2600, 4600), "совсем другое дело")),
            None
        );
    }
}
