use lowk_ingest::*;
use lowk_types::*;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn fx(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/ingest")
        .join(name)
}

fn req(path: &Path, ocr: bool) -> IngestRequest {
    let ext = path.extension().unwrap().to_string_lossy().to_string();
    IngestRequest {
        doc: Ulid::new(),
        source_path: path.to_string_lossy().into(),
        kind: DocKind::from_extension(&ext).unwrap(),
        languages: vec!["ru".into(), "en".into()],
        ocr,
    }
}

fn run(ing: &Ingestor, path: &Path, ocr: bool) -> Result<IngestedDoc> {
    ing.convert(&req(path, ocr), &mut |_, _| {}, &|| true)
}

fn stub() -> Ingestor {
    Ingestor::with_ocr(Arc::new(StubOcr::new("Распознанный текст recognized text")))
}

fn ok(name: &str) -> IngestedDoc {
    run(&stub(), &fx(name), true).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn err(name: &str) -> AppError {
    run(&stub(), &fx(name), true).expect_err(name)
}

fn markers(md: &str) -> Vec<u32> {
    md.lines()
        .filter_map(|l| l.strip_prefix("<!-- p:")?.strip_suffix(" -->")?.parse().ok())
        .collect()
}

fn has_warning(d: &IngestedDoc, c: IngestWarningCode) -> bool {
    d.warnings.iter().any(|w| w.code == c)
}

#[test]
fn txt_and_md() {
    let t = ok("sample.txt");
    assert_eq!(t.converter, "txt");
    assert_eq!(t.pages, None);
    assert!(t.md.contains("Заметки по проекту") && t.md.contains("квазар-txt"));
    assert!(markers(&t.md).is_empty());

    let m = ok("sample.md");
    assert_eq!(m.converter, "md");
    assert!(m.md.contains("title: Заметка"), "frontmatter is kept: {}", m.md);
    assert!(m.md.contains("# Заголовок") && m.md.contains("quasar-md"));
}

#[test]
fn legacy_cyrillic_encoding() {
    let d = ok("sample-cp1251.txt");
    assert!(d.md.contains("договор поставки"), "{}", d.md);
    assert!(!d.md.contains('\u{FFFD}'));
}

#[test]
fn csv_and_tsv() {
    let c = ok("sample.csv");
    assert_eq!(c.converter, "csv");
    assert_eq!(markers(&c.md), vec![1]);
    assert!(c.md.contains("| Имя | Город | Сумма |"), "{}", c.md);
    assert!(
        c.md.contains("| Пётр \"Лёха\" | Казань | 7 |"),
        "quotes: {}",
        c.md
    );
    assert!(c.md.contains("1 200,50"), "number formatting is kept");
    let t = ok("sample.tsv");
    assert!(t.md.contains("| Anna | Рига |"), "{}", t.md);
}

#[test]
fn docx_structure() {
    let d = ok("sample.docx");
    assert_eq!(d.converter, "docx");
    assert!(d.md.contains("# Протокол встречи"), "{}", d.md);
    assert!(d.md.contains("# Обзор проекта") && d.md.contains("## Project overview"));
    assert!(
        d.md.contains("- Первый пункт списка\n- Second bullet item"),
        "lists: {}",
        d.md
    );
    assert!(
        d.md.contains("| Задача | Owner | Срок |")
            && d.md.contains("| Подготовить договор | Анна | 2026-11-01 |")
    );
    assert!(
        d.md.contains("[^1]") && d.md.contains("[^1]: Сноска: источник данных"),
        "footnotes: {}",
        d.md
    );
    assert!(d.md.contains("квазар-docx"));
}

#[test]
fn pptx_slides_in_presentation_order_with_notes() {
    let d = ok("sample.pptx");
    assert_eq!(d.converter, "pptx");
    assert_eq!(d.pages, Some(2));
    assert_eq!(markers(&d.md), vec![1, 2]);
    let (p1, p2) = d.md.split_once("<!-- p:2 -->").unwrap();
    assert!(
        p1.contains("## Стратегия запуска") && p1.contains("Цель: выйти на рынок"),
        "{}",
        d.md
    );
    assert!(p1.contains("> Notes: Заметки докладчика"), "notes: {}", d.md);
    assert!(!p1.contains("\n7"), "slide number placeholder is not text");
    assert!(p2.contains("## Roadmap") && p2.contains("квазар-pptx") && p2.contains("| Beta | 2026-12-01 |"));
}

#[test]
fn xlsx_sheets_and_dates() {
    let d = ok("sample.xlsx");
    assert_eq!(d.converter, "xlsx");
    assert_eq!(d.pages, Some(2));
    assert_eq!(markers(&d.md), vec![1, 2]);
    assert!(d.md.contains("## Прайс") && d.md.contains("## Data"));
    assert!(
        d.md.contains("| Яблоки | 120.5 | 2026-11-01 |"),
        "dates keep their format: {}",
        d.md
    );
    assert!(d.md.contains("| Pears | 99 | 2026-11-02 |"));
}

fn xlsx_with_rows(path: &Path, rows: usize) {
    let f = std::fs::File::create(path).unwrap();
    let mut z = zip::ZipWriter::new(f);
    let o = zip::write::SimpleFileOptions::default();
    let w = |z: &mut zip::ZipWriter<std::fs::File>, n: &str, c: &str| {
        z.start_file(n, o).unwrap();
        z.write_all(c.as_bytes()).unwrap();
    };
    w(
        &mut z,
        "[Content_Types].xml",
        r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#,
    );
    w(
        &mut z,
        "_rels/.rels",
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
    );
    w(
        &mut z,
        "xl/workbook.xml",
        r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Big" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
    );
    w(
        &mut z,
        "xl/_rels/workbook.xml.rels",
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
    );
    let mut sheet = String::from(
        r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
    );
    sheet.push_str(r#"<row r="1"><c r="A1" t="inlineStr"><is><t>id</t></is></c><c r="B1" t="inlineStr"><is><t>name</t></is></c></row>"#);
    for i in 2..=rows + 1 {
        sheet.push_str(&format!(
            r#"<row r="{i}"><c r="A{i}"><v>{}</v></c><c r="B{i}" t="inlineStr"><is><t>Клиент {}</t></is></c></row>"#,
            i - 1,
            i - 1
        ));
    }
    sheet.push_str("</sheetData></worksheet>");
    w(&mut z, "xl/worksheets/sheet1.xml", &sheet);
    z.finish().unwrap();
}

#[test]
fn big_sheet_5000_rows_is_chunked_with_progress() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("big.xlsx");
    xlsx_with_rows(&p, 5000);
    let mut calls = 0;
    let d = stub()
        .convert(&req(&p, true), &mut |_, _| calls += 1, &|| true)
        .unwrap();
    assert!(calls >= 2);
    assert!(
        !has_warning(&d, IngestWarningCode::SheetTruncated),
        "5000 rows fit the default cap"
    );
    assert!(
        d.md.contains("### Big (rows 1-200)") && d.md.contains("### Big (rows 4801-5000)"),
        "chunked"
    );
    assert_eq!(
        d.md.matches("| id | name |").count(),
        25,
        "header repeated per chunk"
    );
    assert!(d.md.contains("| 5000 | Клиент 5000 |"));
    assert_eq!(markers(&d.md), vec![1], "one sheet, one marker");
}

#[test]
fn csv_row_cap_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("many.csv");
    let mut s = String::from("a,b\n");
    for i in 0..300 {
        s.push_str(&format!("{i},x\n"));
    }
    std::fs::write(&p, s).unwrap();
    let ing = stub().with_limits(Limits {
        max_rows: 100,
        ..Limits::default()
    });
    let d = run(&ing, &p, true).unwrap();
    let w = d
        .warnings
        .iter()
        .find(|w| w.code == IngestWarningCode::SheetTruncated)
        .expect("SheetTruncated");
    assert_eq!(w.page, Some(1));
    assert!(d.md.contains("sheet truncated"));
    assert!(!d.md.contains("| 250 |"));
}

#[test]
fn pdf_text_layer_with_markers_headings_and_cleanup() {
    let d = ok("text.pdf");
    assert_eq!(d.converter, "pdf-text");
    assert_eq!(d.pages, Some(3));
    assert_eq!(markers(&d.md), vec![1, 2, 3]);
    assert!(d.md.contains("# Договор поставки № 1"), "{}", d.md);
    assert!(
        d.md.contains("двадцать шестого года. Стоимость партии составляет 1 250 000 рублей, оплата"),
        "{}",
        d.md
    );
    assert!(d
        .md
        .contains("Mixed paragraph: код проекта LOWK-1003 и срок 30 days после подписания."));
    assert!(d.md.contains("квазар-3"));
    assert!(!d.md.contains("Fixture Corp"), "header removed: {}", d.md);
    assert!(!d.md.contains("Page 1") && !d.md.contains("Page 3"));
    assert!(d.warnings.is_empty());
}

#[test]
fn pdf_scanned_uses_ocr_and_says_so() {
    let d = ok("scanned.pdf");
    assert_eq!(d.converter, "pdf-ocr");
    assert_eq!(markers(&d.md), vec![1, 2]);
    assert!(d.md.contains("Распознанный текст recognized text (page 1)"));
    assert!(d.md.contains("(page 2)"));
    assert!(has_warning(&d, IngestWarningCode::OcrUsed));
}

#[test]
fn pdf_scanned_without_ocr_is_an_error_not_an_empty_doc() {
    let e = run(&stub(), &fx("scanned.pdf"), false).unwrap_err();
    assert_eq!(e.code, ErrorCode::DocEmpty);
    assert_eq!(
        e.params.get("reason").map(String::as_str),
        Some("scanned_ocr_off")
    );
    let e = run(&Ingestor::with_ocr(Arc::new(NoOcr)), &fx("scanned.pdf"), true).unwrap_err();
    assert_eq!(e.code, ErrorCode::DocEmpty);
    assert_eq!(e.params.get("reason").map(String::as_str), Some("scanned_no_ocr"));
}

#[test]
fn pdf_ocr_failure_is_typed() {
    let ing = Ingestor::with_ocr(Arc::new(StubOcr {
        text: String::new(),
        confidence: None,
        fail: true,
    }));
    let e = run(&ing, &fx("scanned.pdf"), true).unwrap_err();
    assert_eq!(e.code, ErrorCode::OcrFailed);
}

#[test]
fn pdf_low_ocr_confidence_warns() {
    let ing = Ingestor::with_ocr(Arc::new(StubOcr {
        text: "blurry words here".into(),
        confidence: Some(0.3),
        fail: false,
    }));
    let d = run(&ing, &fx("scanned.pdf"), true).unwrap();
    assert!(has_warning(&d, IngestWarningCode::OcrLowConfidence));
}

#[test]
fn pdf_encrypted() {
    assert_eq!(err("encrypted.pdf").code, ErrorCode::DocEncrypted);
}

#[test]
fn pdf_garbage_and_empty() {
    assert_eq!(err("garbage.pdf").code, ErrorCode::IngestFailed);
    assert_eq!(err("empty.pdf").code, ErrorCode::DocEmpty);
}

fn make_pdf(n: usize) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offs = vec![];
    let mut obj = |out: &mut Vec<u8>, body: String| {
        offs.push(out.len());
        out.extend(format!("{} 0 obj\n{body}\nendobj\n", offs.len()).bytes());
    };
    obj(&mut out, "<< /Type /Catalog /Pages 2 0 R >>".into());
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 4 + i * 2)).collect();
    obj(
        &mut out,
        format!("<< /Type /Pages /Count {n} /Kids [{}] >>", kids.join(" ")),
    );
    obj(
        &mut out,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
    );
    for i in 0..n {
        const W: [&str; 8] = [
            "supplier", "carrier", "invoice", "penalty", "warranty", "tariff", "audit", "escrow",
        ];
        let (a, b, c) = (W[i % 8], W[(i / 8) % 8], W[(i * 3 + 1) % 8]);
        let content = format!(
            "BT /F1 9 Tf 72 800 Td (Annual Report Header) Tj ET\n\
             BT /F1 12 Tf 72 700 Td (Body {i}: the {a} reviews the {b} terms.) Tj 0 -16 Td (Second line about the {c} continues the argument here.) Tj 0 -16 Td (Third line of page {i}, the contract {a} terms.) Tj ET\n\
             BT /F1 9 Tf 72 40 Td (Page {}) Tj ET",
            i + 1
        );
        obj(&mut out, format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents {} 0 R /Resources << /Font << /F1 3 0 R >> >> >>", 5 + i * 2));
        obj(
            &mut out,
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
        );
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", offs.len() + 1).bytes());
    for o in &offs {
        out.extend(format!("{o:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            offs.len() + 1
        )
        .bytes(),
    );
    out
}

#[test]
fn pdf_300_pages_with_progress() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("long.pdf");
    std::fs::write(&p, make_pdf(300)).unwrap();
    let mut seen = vec![];
    let t0 = std::time::Instant::now();
    let d = stub()
        .convert(
            &req(&p, true),
            &mut |done, total| seen.push((done, total)),
            &|| true,
        )
        .unwrap();
    eprintln!("300 pages in {:?}", t0.elapsed());
    assert_eq!(d.pages, Some(300));
    assert_eq!(markers(&d.md).len(), 300);
    assert_eq!(seen.first(), Some(&(0, 300)));
    assert_eq!(seen.last(), Some(&(300, 300)));
    assert!(seen.windows(2).all(|w| w[0].0 <= w[1].0), "progress is monotonic");
    assert!(
        d.md.contains("Body 299: the"),
        "{}",
        &d.md[d.md.len().saturating_sub(400)..]
    );
    assert!(
        !d.md.contains("Annual Report Header"),
        "running header removed on a long document"
    );
    assert!(!d.md.contains("Page 17\n"), "page numbers removed");
}

#[test]
fn image_via_ocr_with_dimensions() {
    let d = ok("scan.png");
    assert_eq!(d.converter, "image-ocr");
    assert!(
        d.md.contains("1400x420 px") && d.md.contains("Распознанный текст"),
        "{}",
        d.md
    );
    assert!(has_warning(&d, IngestWarningCode::OcrUsed));
}

#[test]
fn image_needs_ocr() {
    let e = run(&stub(), &fx("scan.png"), false).unwrap_err();
    assert_eq!(e.code, ErrorCode::OcrFailed);
    let e = run(&Ingestor::with_ocr(Arc::new(NoOcr)), &fx("scan.png"), true).unwrap_err();
    assert_eq!(e.code, ErrorCode::OcrFailed);
    let blank = Ingestor::with_ocr(Arc::new(StubOcr::new("   ")));
    assert_eq!(
        run(&blank, &fx("scan.png"), true).unwrap_err().code,
        ErrorCode::DocEmpty
    );
}

#[test]
fn keynote_is_never_silently_empty() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("deck.key");
    std::fs::write(&p, b"PK\x03\x04 not a real keynote").unwrap();
    let e = run(&stub(), &p, true);
    if !Path::new("/Applications/Keynote.app").exists() {
        let e = e.unwrap_err();
        assert_eq!(e.code, ErrorCode::DocUnsupported);
        assert_eq!(e.params.get("export_to").map(String::as_str), Some("pdf|pptx"));
    }
}

#[test]
fn broken_and_encrypted_office() {
    assert_eq!(err("broken.docx").code, ErrorCode::IngestFailed);
    let dir = tempfile::tempdir().unwrap();
    for name in ["x.docx", "x.pptx", "x.xlsx"] {
        let p = dir.path().join(name);
        let mut b = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
        b.extend([0u8; 600]);
        std::fs::write(&p, b).unwrap();
        assert_eq!(
            run(&stub(), &p, true).unwrap_err().code,
            ErrorCode::DocEncrypted,
            "{name}"
        );
    }
}

#[test]
fn size_limits_and_large_file_warning() {
    let big = Ingestor::with_ocr(Arc::new(NoOcr)).with_limits(Limits {
        max_bytes: 100,
        ..Limits::default()
    });
    let e = run(&big, &fx("sample.docx"), true).unwrap_err();
    assert_eq!(e.code, ErrorCode::DocTooLarge);
    let warn = Ingestor::with_ocr(Arc::new(NoOcr)).with_limits(Limits {
        warn_bytes: 100,
        ..Limits::default()
    });
    let d = run(&warn, &fx("sample.docx"), true).unwrap();
    assert!(has_warning(&d, IngestWarningCode::LargeFile));
}

#[test]
fn missing_file_and_cancellation() {
    let e = run(&stub(), &fx("nope.pdf"), true).unwrap_err();
    assert_eq!(e.code, ErrorCode::NotFound);
    let n = std::cell::Cell::new(0);
    let r = stub().convert(
        &req(&fx("sample.pptx"), true),
        &mut |_, _| n.set(n.get() + 1),
        &|| n.get() < 1,
    );
    assert_eq!(r.unwrap_err().code, ErrorCode::IngestCancelled);
    let r = stub().convert(&req(&fx("text.pdf"), true), &mut |_, _| {}, &|| false);
    assert_eq!(r.unwrap_err().code, ErrorCode::IngestCancelled);
}

#[test]
fn document_text_cannot_forge_page_markers() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("evil.txt");
    std::fs::write(&p, "hello <!-- p:99 --> world\n").unwrap();
    let d = run(&stub(), &p, true).unwrap();
    assert!(markers(&d.md).is_empty(), "{}", d.md);
}

#[test]
fn unit_names() {
    assert_eq!(unit_of("pptx"), "slide");
    assert_eq!(unit_of("keynote-pdf"), "slide");
    assert_eq!(unit_of("xlsx"), "sheet");
    assert_eq!(unit_of("csv"), "sheet");
    assert_eq!(unit_of("pdf-ocr"), "page");
}

#[test]
fn corrupted_inputs_never_panic() {
    let dir = tempfile::tempdir().unwrap();
    let mut seed = 0x9E3779B97F4A7C15u64;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let files = [
        "text.pdf",
        "scanned.pdf",
        "sample.docx",
        "sample.pptx",
        "sample.xlsx",
        "sample.csv",
        "sample.md",
        "scan.png",
    ];
    let ing = stub();
    for name in files {
        let bytes = std::fs::read(fx(name)).unwrap();
        let ext = Path::new(name).extension().unwrap().to_string_lossy().to_string();
        for round in 0..12 {
            let mut b = bytes.clone();
            if round % 2 == 0 {
                b.truncate((rnd() as usize % b.len()).max(1));
            } else {
                for _ in 0..(1 + rnd() % 20) {
                    let i = rnd() as usize % b.len();
                    b[i] ^= 1 << (rnd() % 8);
                }
            }
            let p = dir.path().join(format!("c{round}.{ext}"));
            std::fs::write(&p, &b).unwrap();
            if let Err(e) = run(&ing, &p, true) {
                let internal = e.params.get("format").map(String::as_str) == Some("internal");
                assert!(!internal, "{name} round {round}: converter panicked: {e}");
            }
        }
    }
}

#[test]
fn unicode_is_preserved_verbatim() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("u.txt");
    let s = "Ёжик, «ёлка», № 5 — тире… ﬁ naïve 日本語 😀";
    std::fs::write(&p, s).unwrap();
    assert!(run(&stub(), &p, true).unwrap().md.contains(s));
}

#[cfg(target_os = "macos")]
#[test]
fn apple_vision_reads_russian_and_english() {
    let ing = Ingestor::new();
    assert!(ing.ocr_available());
    let d = run(&ing, &fx("scan.png"), true).unwrap();
    assert!(d.md.contains("Scanned invoice total 4200 EUR"), "{}", d.md);
    assert!(d.md.contains("Оплата до 1 декабря"), "{}", d.md);
    let d = run(&ing, &fx("scanned.pdf"), true).unwrap();
    assert_eq!(d.converter, "pdf-ocr");
    assert_eq!(markers(&d.md), vec![1, 2]);
    assert!(d.md.contains("приёмки") || d.md.contains("приемки"), "{}", d.md);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "launches Keynote (GUI automation); run by hand on a Mac with Keynote and a .key file at LOWK_TEST_KEY"]
fn keynote_roundtrip_on_a_mac() {
    let Ok(p) = std::env::var("LOWK_TEST_KEY") else {
        return;
    };
    let d = run(&Ingestor::new(), Path::new(&p), true).unwrap();
    assert_eq!(d.converter, "keynote-pdf");
    assert!(!markers(&d.md).is_empty());
}

#[test]
fn pptx_200_slides_with_progress() {
    use std::io::Read;
    let src = std::fs::File::open(fx("sample.pptx")).unwrap();
    let mut zin = zip::ZipArchive::new(src).unwrap();
    let mut slide = String::new();
    zin.by_name("ppt/slides/slide2.xml")
        .unwrap()
        .read_to_string(&mut slide)
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("deck200.pptx");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
    let o = zip::write::SimpleFileOptions::default();
    for i in 0..zin.len() {
        let mut f = zin.by_index(i).unwrap();
        let n = f.name().unwrap().to_string();
        if n.starts_with("ppt/slides/slide")
            || n.starts_with("ppt/notesSlides")
            || n == "ppt/presentation.xml"
            || n == "ppt/_rels/presentation.xml.rels"
        {
            continue;
        }
        let mut b = vec![];
        f.read_to_end(&mut b).unwrap();
        z.start_file(n, o).unwrap();
        z.write_all(&b).unwrap();
    }
    let (mut ids, mut rels) = (String::new(), String::new());
    for i in 1..=200 {
        z.start_file(format!("ppt/slides/slide{i}.xml"), o).unwrap();
        z.write_all(slide.replace("Roadmap", &format!("Slide{i}")).as_bytes())
            .unwrap();
        ids += &format!(r#"<p:sldId id="{}" r:id="rId{i}"/>"#, 255 + i);
        rels += &format!(
            r#"<Relationship Id="rId{i}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide{i}.xml"/>"#
        );
    }
    z.start_file("ppt/presentation.xml", o).unwrap();
    z.write_all(format!(r#"<?xml version="1.0"?><p:presentation xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst>{ids}</p:sldIdLst></p:presentation>"#).as_bytes()).unwrap();
    z.start_file("ppt/_rels/presentation.xml.rels", o).unwrap();
    z.write_all(format!(r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>"#).as_bytes()).unwrap();
    z.finish().unwrap();
    let mut calls = 0;
    let t = std::time::Instant::now();
    let d = stub()
        .convert(&req(&p, true), &mut |_, _| calls += 1, &|| true)
        .unwrap();
    assert!(t.elapsed().as_secs() < 20, "took {:?}", t.elapsed());
    assert_eq!(d.pages, Some(200));
    assert_eq!(markers(&d.md), (1..=200).collect::<Vec<_>>());
    assert!(d.md.contains("Slide200") && calls >= 2, "calls={calls}");
}

#[test]
fn big_sheet_10000_rows() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("big10k.xlsx");
    xlsx_with_rows(&p, 10000);
    let mut calls = 0;
    let t = std::time::Instant::now();
    let d = stub()
        .convert(&req(&p, true), &mut |_, _| calls += 1, &|| true)
        .unwrap();
    assert!(t.elapsed().as_secs() < 20, "took {:?}", t.elapsed());
    let truncated = has_warning(&d, IngestWarningCode::SheetTruncated);
    assert!(
        d.md.contains("| 10000 | Клиент 10000 |") || truncated,
        "rows lost without a warning"
    );
    assert!(calls >= 2);
}
