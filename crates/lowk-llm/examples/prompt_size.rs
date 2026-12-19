//! Offline prompt-size analysis of the Ask flow: builds the real prompts with `PromptBuilder` /
//! `ChatLedger` for synthetic calls (no network, no key, no fixtures) and prints per-section sizes
//! and how they grow with the length of the call.
//!
//! `cargo run -p lowk-llm --example prompt_size`
//!
//! Token numbers are estimates: `est` is the app's own budget estimate (3.5 chars per token),
//! `ru` assumes ~2.6 chars per token, closer to what BPE tokenizers do with Cyrillic. The real
//! `prompt_tokens` of a request is in the `ask timing` log line.
use lowk_llm::{
    estimate_text_tokens, estimate_tokens, BuildInput, BuiltTurn, ChatLedger, ImagePart, PromptBuilder,
    SYSTEM_PROMPT,
};
use lowk_types::test_support::fake_source;
use lowk_types::{ChunkKind, ContextChunk, ContextPack, RefKind, Stream, TranscriptLine};

const MODEL: &str = "deepseek/deepseek-v4.1-flash-1017";
/// Spoken words per minute (both sides together) and words per transcript line.
const WORDS_PER_MIN: usize = 130;
const WORDS_PER_LINE: usize = 12;
/// A 1568 px JPEG q85 of a busy screen is about 250 KB; base64 makes it 4/3 of that.
const SCREENSHOT_DATA_URL_CHARS: usize = 333_000;

const VOCAB: [&str; 40] = [
    "бюджет",
    "релиз",
    "команда",
    "клиент",
    "задача",
    "сроки",
    "проект",
    "договор",
    "метрики",
    "продукт",
    "поддержка",
    "архитектура",
    "тестирование",
    "запуск",
    "приоритет",
    "отчёт",
    "квартал",
    "рынок",
    "процесс",
    "интеграция",
    "документация",
    "требования",
    "конверсия",
    "аналитика",
    "стратегия",
    "ресурсы",
    "риски",
    "выручка",
    "подписка",
    "интерфейс",
    "сервис",
    "данные",
    "обсудим",
    "давайте",
    "важно",
    "сначала",
    "потом",
    "понятно",
    "согласен",
    "вопрос",
];

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize
    }
}

fn words(rng: &mut Rng, n: usize) -> String {
    (0..n)
        .map(|_| VOCAB[rng.next() % VOCAB.len()])
        .collect::<Vec<_>>()
        .join(" ")
}

/// Synthetic transcript of `minutes` minutes starting at minute `from`.
fn transcript(rng: &mut Rng, from_min: usize, minutes: usize) -> Vec<TranscriptLine> {
    let lines = minutes * WORDS_PER_MIN / WORDS_PER_LINE;
    (0..lines)
        .map(|i| TranscriptLine {
            seq: (from_min * WORDS_PER_MIN / WORDS_PER_LINE + i) as u64,
            stream: if i % 3 == 2 { Stream::Me } else { Stream::System },
            offset_s: (from_min * 60 + i * 60 * minutes / lines.max(1)) as u32,
            text: words(rng, WORDS_PER_LINE),
            is_final: true,
        })
        .collect()
}

fn chunk(rng: &mut Rng, id: &str, doc: &str, kind: RefKind, chars: usize, pinned: bool) -> ContextChunk {
    let mut text = String::new();
    while text.chars().count() < chars {
        text.push_str(&words(rng, 12));
        text.push_str(". ");
    }
    ContextChunk {
        id: id.into(),
        kind: ChunkKind::Doc,
        text,
        source: doc.into(),
        heading_path: vec!["Раздел".into()],
        page: Some(3),
        score: 1.0,
        source_ref: fake_source(kind, doc),
        pinned,
        tokens: chars as u32 * 2 / 7,
    }
}

/// Folder instructions (~800 chars), two pinned documents (~9k chars each, the default pinned
/// budget is 6000 tokens) and five relevant chunks (~1.4k chars each).
fn pack(rng: &mut Rng, first: bool, n_relevant: usize) -> ContextPack {
    let mut p = ContextPack::default();
    if first {
        p.instructions = Some(chunk(
            rng,
            "ins",
            "Instructions",
            RefKind::Instructions,
            800,
            false,
        ));
        p.pinned = vec![
            chunk(rng, "p1", "Pinned-1.pdf", RefKind::Doc, 9_000, true),
            chunk(rng, "p2", "Pinned-2.pdf", RefKind::Doc, 9_000, true),
        ];
    }
    p.relevant = (0..n_relevant)
        .map(|i| {
            chunk(
                rng,
                &format!("r{i}-{}", rng.0),
                &format!("Doc-{}.pdf", i % 3),
                RefKind::Doc,
                1_400,
                false,
            )
        })
        .collect();
    p
}

fn tok(chars: usize) -> (usize, usize) {
    (estimate_text_tokens(chars), chars * 10 / 26)
}

fn fmt_tok(chars: usize) -> String {
    let (e, r) = tok(chars);
    format!("{chars:>8} c  {e:>6} est  {r:>6} ru")
}

fn print_turn(label: &str, ledger_before: &ChatLedger, t: &BuiltTurn) {
    let hist: usize = ledger_before
        .messages()
        .iter()
        .skip(1)
        .map(|m| m.chars().count())
        .sum();
    let img = t.sizes.image_chars;
    let text_total = SYSTEM_PROMPT.chars().count() + hist + t.sizes.message - img;
    println!("\n### {label}");
    println!("| section | chars | est tokens | ru tokens |");
    println!("|---|---:|---:|---:|");
    let row = |name: &str, c: usize| {
        let (e, r) = tok(c);
        println!("| {name} | {c} | {e} | {r} |");
    };
    row("system prompt (static)", SYSTEM_PROMPT.chars().count());
    row("history (earlier turns + answers)", hist);
    for (n, c) in t.sizes.sections() {
        if c > 0 {
            row(&format!("new turn: {n}"), c);
        }
    }
    if t.sizes.images > 0 {
        println!(
            "| new turn: {} screenshot(s), base64 | {img} | ~1000-2000 (flat charge in the budget) | |",
            t.sizes.images
        );
    }
    let (e, r) = tok(text_total);
    println!("| **TOTAL text sent** | **{text_total}** | **{e}** | **{r}** |");
    println!(
        "\nnew-turn share of the prompt: {:.0}%",
        100.0 * (t.sizes.message - img) as f64 / text_total as f64
    );
}

fn input<'a>(
    instruction: &'a str,
    lines: &'a [TranscriptLine],
    pack: Option<&'a ContextPack>,
    first: bool,
    images: &'a [ImagePart],
    cite: &'a [(RefKind, lowk_types::Ulid)],
) -> BuildInput<'a> {
    BuildInput {
        instruction,
        typed_text: None,
        my_answer: None,
        pack,
        include_folder_context: first,
        extra_chunks: &[],
        sent_chunk_ids: &[],
        cite_docs: cite,
        transcript: lines,
        images,
    }
}

fn main() {
    let b = PromptBuilder::new(MODEL);
    let mut rng = Rng(7);
    let brief = lowk_types::default_templates()
        .into_iter()
        .find(|t| t.id == "brief")
        .unwrap()
        .instruction;
    println!("# Ask prompt size (synthetic Russian call, {WORDS_PER_MIN} words/min)");
    println!("system prompt: {}", fmt_tok(SYSTEM_PROMPT.chars().count()));
    println!(
        "template `brief` instruction: {} chars; direct-answer reminder is repeated every turn",
        brief.chars().count()
    );

    // 1. The first Ask of a call, early and late (the transcript since the call start is sent whole).
    for (min, docs) in [(5, false), (5, true), (60, false), (60, true)] {
        let lines = transcript(&mut rng, 0, min);
        let p = pack(&mut rng, true, 5);
        let l = b.new_ledger();
        let t = b.build(&input(&brief, &lines, docs.then_some(&p), true, &[], &[]));
        print_turn(
            &format!(
                "first Ask at minute {min}, {} (cursor 0: whole transcript)",
                if docs { "with documents" } else { "no documents" }
            ),
            &l,
            &t,
        );
    }

    // 2. A 60-minute call with an Ask every 5 minutes: the append-only conversation grows.
    for docs in [false, true] {
        println!(
            "\n## 60-minute call, Ask every 5 min, {} (Assist, `brief`)",
            if docs { "documents folder" } else { "no documents" }
        );
        println!(
            "| ask # | minute | new-turn chars | history chars | total chars | est tokens | ru tokens |"
        );
        println!("|---:|---:|---:|---:|---:|---:|---:|");
        let mut l = b.new_ledger();
        let mut cite = Vec::new();
        let mut sent_total = 0usize;
        for k in 0..12 {
            let lines = transcript(&mut rng, k * 5, 5);
            let p = pack(&mut rng, k == 0, 5);
            let first = k == 0;
            let hist: usize = l.messages().iter().skip(1).map(|m| m.chars().count()).sum();
            let t = b.build(&input(&brief, &lines, docs.then_some(&p), first, &[], &cite));
            cite = t.cite_docs.clone();
            let total = SYSTEM_PROMPT.chars().count() + hist + t.sizes.message;
            sent_total += total;
            if k % 2 == 0 || k == 11 {
                let (e, r) = tok(total);
                println!(
                    "| {} | {} | {} | {hist} | {total} | {e} | {r} |",
                    k + 1,
                    (k + 1) * 5,
                    t.sizes.message
                );
            }
            l.append(t.message);
            l.append_assistant(&words(&mut rng, 60));
        }
        let (e, r) = tok(sent_total);
        println!("\nall 12 requests together re-send {sent_total} chars (~{e} est / ~{r} ru tokens) of input; without a provider prompt cache every one of them is prefilled in full.");
        println!("conversation budget estimate (compaction soft limit is 60% of a 128k window = 76800 tokens): final ledger ~{} est tokens", estimate_tokens(&l));
    }

    // 3. A screenshot in the history.
    println!("\n## Screenshot on ask 3 of the same kind of call");
    {
        let shot = [ImagePart {
            caption: "screenshot 1 (primary monitor)".into(),
            data_url: "x".repeat(SCREENSHOT_DATA_URL_CHARS),
        }];
        let mut l = b.new_ledger();
        let mut cite = Vec::new();
        for k in 0..5 {
            let lines = transcript(&mut rng, k * 5, 5);
            let imgs: &[ImagePart] = if k == 2 { &shot } else { &[] };
            let hist_bytes: usize = l.messages().iter().skip(1).map(|m| m.len()).sum();
            let t = b.build(&input(&brief, &lines, None, k == 0, imgs, &cite));
            cite = t.cite_docs.clone();
            println!(
                "ask {}: request body bytes (all messages) = {}  (history {} B, new turn {} B){}",
                k + 1,
                SYSTEM_PROMPT.len() + hist_bytes + t.message.len(),
                hist_bytes,
                t.message.len(),
                if k >= 3 {
                    "   <- the screenshot of ask 3 is still inside the history"
                } else {
                    ""
                }
            );
            l.append(t.message);
            l.append_assistant(&words(&mut rng, 60));
        }
        println!(
            "budget estimate counts the screenshot as ~1000 tokens (compact.rs), the provider bills the image by its size; the base64 text itself is {SCREENSHOT_DATA_URL_CHARS} chars on the wire for every later ask until compaction"
        );
    }

    // 4. Scenarios: Listen (`explain`), Assist (`brief`), Run (`say`, `recap`).
    println!("\n## Scenario templates at minute 60 (text only, history empty, 1 minute of transcript)");
    let templates = lowk_types::default_templates();
    let lines = transcript(&mut rng, 59, 1);
    println!("| scenario / template | instruction chars | transcript chars | new-turn chars |");
    println!("|---|---:|---:|---:|");
    for (name, id) in [
        ("Listen / explain", "explain"),
        ("Assist / brief", "brief"),
        ("Run / say", "say"),
    ] {
        let t = templates.iter().find(|t| t.id == id).unwrap();
        let turn = b.build(&input(&t.instruction, &lines, None, false, &[], &[]));
        println!(
            "| {name} | {} | {} | {} |",
            t.instruction.chars().count(),
            turn.sizes.transcript,
            turn.sizes.message
        );
    }
    let recap = templates.iter().find(|t| t.id == "recap").unwrap();
    let lines5 = transcript(&mut rng, 55, 5);
    let turn = b.build(&input(&recap.instruction, &lines5, None, false, &[], &[]));
    println!(
        "| Run / recap (last 5 min, fresh ledger, nothing stored) | {} | {} | {} |",
        recap.instruction.chars().count(),
        turn.sizes.transcript,
        turn.sizes.message
    );
}
