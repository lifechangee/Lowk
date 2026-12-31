use unicode_segmentation::UnicodeSegmentation;

pub const REPLACEMENT: char = '\u{FFFD}';

pub fn has_replacement(s: &str) -> bool {
    s.contains(REPLACEMENT)
}

pub fn truncate_graphemes(s: &str, max: usize) -> &str {
    match s.grapheme_indices(true).nth(max) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

pub fn truncate_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = 0;
    for (i, g) in s.grapheme_indices(true) {
        if i + g.len() > max_bytes {
            break;
        }
        end = i + g.len();
    }
    &s[..end]
}

pub fn ellipsize(s: &str, max: usize) -> String {
    let t = truncate_graphemes(s, max);
    if t.len() == s.len() {
        s.to_owned()
    } else {
        format!("{}…", t.trim_end())
    }
}

pub fn clean_speech(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if c == REPLACEMENT || (c.is_control() && !c.is_whitespace()) {
            continue;
        }
        if c.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
    }
    out
}

pub use crate::langpolicy::{foreign_letter_count, is_foreign_letter, strip_foreign};

type Fence = Option<(char, usize, usize)>;

fn fence_line(open: &mut Fence, line: &str) -> bool {
    let (depth, rest) = unquoted(line);
    let run = fence_run(rest);
    if let Some((mark, len, quote)) = open.filter(|&(_, _, quote)| depth >= quote) {
        let closes =
            depth == quote && run.is_some_and(|(m, n, tail)| m == mark && n >= len && tail.trim().is_empty());
        *open = (!closes).then_some((mark, len, quote));
        return true;
    }
    *open = fence_run(unlisted(rest))
        .filter(|&(mark, _, info)| mark == '~' || !info.contains('`'))
        .map(|(mark, len, _)| (mark, len, depth));
    open.is_some()
}

pub fn closing_fence(s: &str) -> Option<String> {
    let mut open = None;
    let mut closer = String::new();
    for line in s.lines() {
        let before = open;
        fence_line(&mut open, line);
        if let Some((mark, len, _)) = open.filter(|_| open != before) {
            let lead = line.chars().take_while(|&c| c != mark);
            closer = lead.map(|c| if c == '>' { '>' } else { ' ' }).collect();
            closer.extend(std::iter::repeat_n(mark, len));
        }
    }
    open.map(|_| closer)
}

pub fn strip_citations(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut open = None;
    for line in s.split_inclusive('\n') {
        if fence_line(&mut open, line) {
            out.push_str(line);
        } else {
            strip_line_citations(line, &mut out);
        }
    }
    out
}

fn unquoted(line: &str) -> (usize, &str) {
    let mut rest = line.trim_start();
    let mut depth = 0;
    while let Some(inner) = rest.strip_prefix('>') {
        depth += 1;
        rest = inner.trim_start();
    }
    (depth, rest)
}

fn unlisted(line: &str) -> &str {
    let after = match line.trim_start_matches(|c: char| c.is_ascii_digit()) {
        t if t.len() < line.len() => t.strip_prefix(['.', ')']),
        _ => line.strip_prefix(['-', '*', '+', '•']),
    };
    match after {
        Some(a) if a.starts_with([' ', '\t']) => a.trim_start(),
        _ => line,
    }
}

fn fence_run(line: &str) -> Option<(char, usize, &str)> {
    let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let tail = line.trim_start_matches(mark);
    let len = line.len() - tail.len();
    (len >= 3).then_some((mark, len, tail))
}

fn strip_line_citations(line: &str, out: &mut String) {
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        if c == '`' {
            let end = code_span_len(rest);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
        } else if let Some(len) = marker_len(rest) {
            out.truncate(out.trim_end_matches([' ', '\t']).len());
            let line_start = out.is_empty() || out.ends_with('\n');
            rest = &rest[len..];
            let after = rest.trim_start_matches([' ', '\t']);
            if line_start || after.starts_with(['.', ',', ';', ':', '!', '?', ')', '»', '…']) {
                rest = after;
            }
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
}

fn code_span_len(s: &str) -> usize {
    let ticks = |s: &str| s.len() - s.trim_start_matches('`').len();
    let open = ticks(s);
    let body = s[open..].split('\n').next().unwrap_or_default();
    let mut at = 0;
    while let Some(i) = body[at..].find('`') {
        at += i;
        let run = ticks(&body[at..]);
        at += run;
        if run == open {
            return open + at;
        }
    }
    open
}

fn marker_len(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    if b.first() != Some(&b'[') {
        return None;
    }
    if b.get(..12)
        .is_some_and(|m| m.eq_ignore_ascii_case(b"[transcript]"))
    {
        return Some(12);
    }
    let digits = b[1..].iter().take_while(|c| c.is_ascii_digit()).count();
    (matches!(digits, 1 | 2) && b.get(1 + digits) == Some(&b']')).then_some(digits + 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn corpus(seed: u64, n: usize) -> String {
        const POOL: &[&str] = &[
            "а",
            "б",
            "ё",
            "к",
            "я",
            "Ю",
            "щ",
            "ы",
            "ь",
            "A",
            "z",
            "5",
            " ",
            ",",
            ".",
            "👍",
            "😀",
            "👨\u{200D}👩\u{200D}👧",
            "🇷🇺",
            "e\u{301}",
            "й",
            "и\u{306}",
            "\u{FFFD}",
        ];
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                POOL[(x % POOL.len() as u64) as usize]
            })
            .collect()
    }

    #[test]
    fn property_cuts_never_split_a_character_or_cluster() {
        for seed in 0..400 {
            let s = corpus(seed, (seed % 40) as usize + 1);
            for max in 0..(s.len() + 2) {
                let t = truncate_bytes(&s, max);
                assert!(t.len() <= max.max(if s.len() <= max { s.len() } else { 0 }));
                assert!(s.starts_with(t));
                assert!(
                    t.len() == s.len() || s.grapheme_indices(true).any(|(i, _)| i == t.len()),
                    "cut inside a grapheme: {s:?} @ {max} -> {t:?}"
                );
                let g = truncate_graphemes(&s, max);
                assert_eq!(g.graphemes(true).count(), max.min(s.graphemes(true).count()));
                assert!(s.starts_with(g));
            }
        }
    }

    #[test]
    fn cyrillic_and_emoji_examples() {
        let s = "Расскажи коротко 👨\u{200D}👩\u{200D}👧 ок";
        assert_eq!(truncate_bytes(s, 11), "Расск");
        assert_eq!(truncate_bytes(s, 1), "");
        assert!(!has_replacement(truncate_bytes(s, 29)));
        let family = "👨\u{200D}👩\u{200D}👧";
        assert_eq!(
            truncate_graphemes("а👨\u{200D}👩\u{200D}👧б", 2),
            format!("а{family}")
        );
        assert_eq!(ellipsize("Расскажи коротко", 8), "Расскажи…");
        assert_eq!(ellipsize("ок", 8), "ок");
    }

    #[test]
    fn clean_speech_drops_replacement_and_controls() {
        assert_eq!(
            clean_speech("А, о\u{FFFD}кей.  Ну\t расскажи\u{0007}"),
            "А, окей. Ну расскажи"
        );
        assert_eq!(clean_speech("  \u{FFFD} "), "");
        for seed in 0..200 {
            let c = clean_speech(&corpus(seed, 30));
            assert!(!has_replacement(&c));
            assert!(!c.starts_with(' ') && !c.ends_with(' ') && !c.contains("  "));
        }
    }

    #[test]
    fn s3_foreign_letters_for_ru_en() {
        let a: Vec<String> = vec!["ru".into(), "en".into()];
        assert_eq!(
            foreign_letter_count("Bułżą rauncie? Ебета. Let's go, ёжик", &a),
            3
        );
        assert_eq!(foreign_letter_count("Підбегум 可 أ č", &a), 4);
        assert_eq!(foreign_letter_count("Schöne Grüße", &["de".into()]), 0);
        assert_eq!(foreign_letter_count("anything ł", &[]), 0);
        assert_eq!(
            strip_foreign("Давай Bułżą rauncie? Ебета.", &a),
            "Давай rauncie? Ебета."
        );
        assert_eq!(strip_foreign("Okay 可 我 now", &a), "Okay now");
    }

    #[test]
    fn strip_citations_removes_markers_and_their_blanks_only() {
        assert_eq!(
            strip_citations("Ставка 5% [2]. Дальше [1][3] текст."),
            "Ставка 5%. Дальше текст."
        );
        assert_eq!(strip_citations("a [1] [2] b"), "a b");
        assert_eq!(strip_citations("Конец [12]"), "Конец");
        assert_eq!(
            strip_citations("`x[1]` и [a] и [123] и [] и [1"),
            "`x[1]` и [a] и [123] и [] и [1"
        );
        assert_eq!(strip_citations("**Жирный [1]** текст"), "**Жирный** текст");
        assert_eq!(strip_citations("без маркеров"), "без маркеров");
        assert_eq!(
            strip_citations("Да [transcript]. [Transcript] Нет `[transcript]` [transcr"),
            "Да. Нет `[transcript]` [transcr"
        );
        assert_eq!(strip_citations("Строка [1]\n[2] другая"), "Строка\nдругая");
        assert_eq!(strip_citations("[1] [2] Начало"), "Начало");
        assert_eq!(strip_citations("до квартала [1] [3] , а"), "до квартала, а");
        assert_eq!(strip_citations("квартала [1][3], а"), "квартала, а");
        assert_eq!(strip_citations("`открытый [1]"), "`открытый");
        for code in ["``a[1]``", "`` x ` y[2] ``", "```m[0][1]``` тут"] {
            assert_eq!(strip_citations(&format!("{code} и [3].")), format!("{code} и."));
        }
        assert_eq!(strip_citations("``не закрыт` [1]"), "``не закрыт`");
    }

    #[test]
    fn strip_citations_leaves_fenced_code_untouched() {
        assert_eq!(
            strip_citations("Код [1]:\n```py\na = xs[0]  [1]\n```\nИтог [2]."),
            "Код:\n```py\na = xs[0]  [1]\n```\nИтог."
        );
        assert_eq!(
            strip_citations("1. Шаг [1]\n   ```\n   m[0][1]\n   ```"),
            "1. Шаг\n   ```\n   m[0][1]\n   ```"
        );
        assert_eq!(strip_citations("```\nxs[0]\n[1]"), "```\nxs[0]\n[1]");
    }

    #[test]
    fn strip_citations_follows_the_commonmark_fence_rule() {
        for code in [
            "~~~py\nxs[0]\n~~~",
            "````md\n```\nxs[0]\n```\nys[1]\n````",
            "> ```\n> xs[0]\n> ```",
            "```\nxs[0]\n~~~\nys[1]\n```",
            "```\n``` not a close [1]\n```",
            "- ```py\n  a[0]\n  ```",
            "* ~~~\n  a[0]\n  ~~~",
            "+ ```\n  a[0]\n  ```",
            "• ```\n  a[0]\n  ```",
            "1. ```py\n   a[0]\n   ```",
            "12) ```\n    a[0]\n    ```",
            "> - ```\n>   a[0]\n>   ```",
            "```\n- ```\nys[1]\n```",
        ] {
            assert_eq!(
                strip_citations(&format!("{code}\nИтог [2].")),
                format!("{code}\nИтог.")
            );
        }
        assert_eq!(
            strip_citations("```js``` done [1].\nи [2]."),
            "```js``` done.\nи."
        );
        assert_eq!(
            strip_citations("> ```\n> xs[0]\nИтог [2]."),
            "> ```\n> xs[0]\nИтог."
        );
    }
}
