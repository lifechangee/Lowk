use lowk_llm::{parse_summary, Lang};
use lowk_store::call_codec::{parse, render, Block, CallDoc, CallFm, Speaker};

const RAW: &str = "## Key points\n- budget approved\n\n## Tasks\n- **Anna:** send the plan\n";

fn generated() -> String {
    parse_summary(RAW, Lang::En).unwrap().md
}

#[test]
fn a_generated_summary_is_read_back_unchanged() {
    let text = generated();
    let mut doc = CallDoc::new(CallFm::new("id", "Call", "2026-01-01T10:00:00Z"));
    doc.blocks_mut().push(Block::Turn {
        at_s: 3,
        speaker: Speaker::Me,
        text: "hello".into(),
    });
    doc.set_summary(&text);
    for _ in 0..2 {
        doc = parse(&render(&doc));
        assert_eq!(doc.summary(), text);
        assert_eq!(doc.parts.len(), 2);
        assert_eq!(doc.blocks().len(), 1);
    }
}

#[test]
fn headings_in_fenced_code_and_subheadings_stay() {
    let text = "## A\n```\n## not a heading\n```\n### deeper";
    let mut doc = CallDoc::new(CallFm::new("id", "Call", "2026-01-01T10:00:00Z"));
    doc.set_summary(text);
    let out = render(&doc);
    assert!(
        out.contains("### A\n```\n## not a heading\n```\n#### deeper"),
        "{out}"
    );
    assert_eq!(parse(&out).summary(), text);
}

fn filled(s: &str) -> Vec<&str> {
    s.lines().filter(|l| !l.is_empty()).collect()
}

fn old_file(sections: &str) -> String {
    let mut doc = CallDoc::new(CallFm::new("id", "Call", "2026-01-01T10:00:00Z"));
    doc.blocks_mut().push(Block::Turn {
        at_s: 3,
        speaker: Speaker::Me,
        text: "hello".into(),
    });
    render(&doc).replace("## Summary\n\n", &format!("## Summary\n\n{sections}\n\n"))
}

#[test]
fn an_old_file_shows_its_orphaned_summary_and_keeps_every_line() {
    let old = old_file(&generated());
    let doc = parse(&old);
    assert_eq!(doc.summary(), generated());
    assert_eq!(filled(&render(&doc)), filled(&old));
}

#[test]
fn old_repeated_copies_show_the_newest_and_lose_nothing() {
    let newer = "## Key points\n- newer\n\n## Tasks\n- newer task";
    let old = old_file(&format!("{newer}\n\n{}", generated()));
    let mut doc = parse(&old);
    assert_eq!(doc.summary(), newer);
    assert_eq!(filled(&render(&doc)), filled(&old));
    doc.set_summary("## Key points\n- third");
    let again = parse(&render(&doc));
    assert_eq!(again.summary(), "## Key points\n- third");
    for kept in ["- newer task", "- budget approved"] {
        assert!(render(&again).contains(kept), "{kept}");
    }
}

#[test]
fn the_users_own_sections_are_not_taken_for_the_summary() {
    let old = old_file("## My notes\nI wrote this myself.");
    let doc = parse(&old);
    assert_eq!(doc.summary(), "");
    assert_eq!(filled(&render(&doc)), filled(&old));
}
