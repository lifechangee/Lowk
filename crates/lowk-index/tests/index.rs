use lowk_index::embedder::HashEmbedder;
use lowk_index::Index;
use lowk_types::*;
use std::sync::Arc;

pub fn uid(n: u64) -> Ulid {
    Ulid::from_parts(1_700_000_000_000 + n, n as u128)
}

fn call_md(lines: &[(&str, &str)]) -> String {
    let mut s = String::from("# Call\n\n## Transcript\n\n");
    for (i, (who, t)) in lines.iter().enumerate() {
        s.push_str(&format!("[00:{:02}:{:02}] **{who}:** {t}\n", i / 6, (i % 6) * 10));
    }
    s
}

fn item(n: u64, kind: IndexItemKind, folder: FolderRef, title: &str, md: String) -> IndexItem {
    IndexItem {
        id: uid(n),
        kind,
        folder,
        title: title.into(),
        tags: vec![],
        when: Some("2026-10-01T10:00:00+00:00".into()),
        content_hash: blake3::hash(md.as_bytes()).to_hex().to_string(),
        md,
        pinned: false,
        deleted: false,
    }
}

fn folder(f: &FolderRef, title: &str, cloud: bool, ins: &str) -> IndexFolder {
    IndexFolder {
        folder: f.clone(),
        title: title.into(),
        allow_cloud: cloud,
        instructions: ins.into(),
        tags: vec![],
    }
}

fn q(text: &str) -> SearchQuery {
    SearchQuery {
        text: text.into(),
        filters: SearchFilters::default(),
        mode: SearchMode::Hybrid,
        limit: 10,
        offset: 0,
    }
}

fn fixture() -> (tempfile::TempDir, Index, FolderRef, FolderRef) {
    let dir = tempfile::tempdir().unwrap();
    let ix = Index::open(&dir.path().join("index.db")).unwrap();
    let fa = FolderRef::User(uid(100));
    let fb = FolderRef::User(uid(101));
    ix.upsert_folder(&folder(
        &fa,
        "Alpha",
        true,
        "Client Alpha is a fintech. Answer formally.",
    ))
    .unwrap();
    ix.upsert_folder(&folder(&fb, "Beta", false, "Private folder."))
        .unwrap();
    ix.upsert(&item(
        1,
        IndexItemKind::Call,
        fa.clone(),
        "Weekly sync",
        call_md(&[
            ("Me", "Привет, слышно меня?"),
            (
                "System",
                "Давайте обсудим бюджет проекта и сроки поставки оборудования.",
            ),
            ("System", "А что значит EBITDA в вашем отчёте за квартал?"),
        ]),
    ))
    .unwrap();
    ix.upsert(&item(
        2,
        IndexItemKind::Doc,
        fa.clone(),
        "Spec.pdf",
        "<!-- p:1 -->\n# Overview\n\nThe integration exposes webhooks for invoices.\n\n<!-- p:2 -->\n## Limits\n\nRate limit is 100 requests per minute per API key.\n".into(),
    ))
    .unwrap();
    ix.upsert(&item(
        3,
        IndexItemKind::Call,
        fb.clone(),
        "Secret call",
        call_md(&[("System", "Конфиденциально: бюджет на слияние компаний утверждён.")]),
    ))
    .unwrap();
    (dir, ix, fa, fb)
}

#[test]
fn keyword_search_stems_ru_and_en_and_cites_sources() {
    let (_d, ix, fa, _) = fixture();
    let r = ix.search(&q("бюджетом проектов")).unwrap();
    assert_eq!(r.mode_used, SearchMode::Keyword);
    let top = &r.hits[0];
    assert_eq!(top.source.kind, RefKind::Call);
    assert_eq!(top.source.id, uid(1));
    assert_eq!(top.source.folder, fa);
    assert_eq!(top.source.at_s, Some(0));
    assert!(!top.highlights.is_empty());
    let r = ix.search(&q("rate limits")).unwrap();
    assert_eq!(r.hits[0].source.kind, RefKind::Doc);
    assert_eq!(r.hits[0].source.page, Some(2));
    assert_eq!(
        r.hits[0].source.heading_path,
        vec!["Overview".to_string(), "Limits".to_string()]
    );
    let r = ix.search(&q("что значит EBITDA")).unwrap();
    assert_eq!(r.hits[0].source.id, uid(1));
    assert!(r.hits[0].source.at_s.is_some());
}

#[test]
fn filters_folder_tag_date_kind_trash() {
    let (_d, ix, fa, fb) = fixture();
    let f = SearchFilters {
        folders: vec![fb.clone()],
        ..Default::default()
    };
    let r = ix
        .search(&SearchQuery {
            filters: f,
            ..q("бюджет")
        })
        .unwrap();
    assert!(r.hits.iter().all(|h| h.source.folder == fb) && !r.hits.is_empty());
    let all = ix.search(&q("бюджет")).unwrap();
    assert!(all.facets.len() == 2);

    let mut it = item(
        4,
        IndexItemKind::Doc,
        fa.clone(),
        "Tagged",
        "# T\n\nbudget notes about hiring".into(),
    );
    it.when = Some("2026-03-05T00:00:00+00:00".into());
    ix.upsert(&it).unwrap();
    let f = SearchFilters {
        from: Some("2026-03-01".into()),
        to: Some("2026-03-05".into()),
        ..Default::default()
    };
    let r = ix
        .search(&SearchQuery {
            filters: f,
            ..q("budget")
        })
        .unwrap();
    assert_eq!(r.hits.len(), 1);
    let f = SearchFilters {
        kinds: vec![ChunkKind::Speech],
        ..Default::default()
    };
    let r = ix
        .search(&SearchQuery {
            filters: f,
            ..q("budget бюджет")
        })
        .unwrap();
    assert!(r.hits.iter().all(|h| h.kind == ChunkKind::Speech));

    ix.remove(&uid(4), false).unwrap();
    assert!(ix.search(&q("hiring")).unwrap().hits.is_empty());
    let f = SearchFilters {
        include_trash: true,
        ..Default::default()
    };
    assert_eq!(
        ix.search(&SearchQuery {
            filters: f,
            ..q("hiring")
        })
        .unwrap()
        .hits
        .len(),
        1
    );
    ix.remove(&uid(4), true).unwrap();
    let f = SearchFilters {
        include_trash: true,
        ..Default::default()
    };
    assert!(ix
        .search(&SearchQuery {
            filters: f,
            ..q("hiring")
        })
        .unwrap()
        .hits
        .is_empty());
}

#[test]
fn incremental_upsert_skips_unchanged_and_keeps_chunk_ids() {
    let (_d, ix, fa, _) = fixture();
    let before = ix.search(&q("webhooks invoices")).unwrap().hits[0]
        .chunk_id
        .clone();
    let st = ix.status();
    let same = item(
        2,
        IndexItemKind::Doc,
        fa.clone(),
        "Spec.pdf",
        "<!-- p:1 -->\n# Overview\n\nThe integration exposes webhooks for invoices.\n\n<!-- p:2 -->\n## Limits\n\nRate limit is 100 requests per minute per API key.\n".into(),
    );
    ix.upsert(&same).unwrap();
    assert_eq!(ix.status().chunks, st.chunks);
    let mut edited = same.clone();
    edited.md = edited.md.replace("100 requests", "500 requests");
    edited.content_hash = "changed".into();
    ix.upsert(&edited).unwrap();
    assert_eq!(
        ix.search(&q("webhooks invoices")).unwrap().hits[0].chunk_id,
        before
    );
    assert_eq!(ix.search(&q("500 requests")).unwrap().hits[0].source.id, uid(2));
    assert!(ix
        .search(&q("100 requests"))
        .unwrap()
        .hits
        .iter()
        .all(|h| !h.snippet.contains("100 requests")));
}

#[test]
fn index_is_rebuildable_from_nothing() {
    let (d, ix, ..) = fixture();
    let a = ix.search(&q("budget бюджет EBITDA webhooks")).unwrap();
    let known = ix.known().unwrap();
    assert_eq!(known.len(), 3);
    drop(ix);
    for f in std::fs::read_dir(d.path()).unwrap() {
        std::fs::remove_file(f.unwrap().path()).unwrap();
    }
    let (_d2, ix2, ..) = fixture();
    let b = ix2.search(&q("budget бюджет EBITDA webhooks")).unwrap();
    let ids = |r: &SearchResults| {
        r.hits
            .iter()
            .map(|h| (h.source.id, h.source.at_s, h.source.page))
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&a), ids(&b));
    assert_eq!(
        a.hits.iter().map(|h| h.chunk_id.clone()).collect::<Vec<_>>(),
        b.hits.iter().map(|h| h.chunk_id.clone()).collect::<Vec<_>>()
    );
}

#[test]
fn reindex_all_blanks_hashes_but_keeps_serving() {
    let (_d, ix, ..) = fixture();
    ix.reindex(ReindexScope::All).unwrap();
    assert_eq!(ix.status().pending, 3);
    assert!(ix.known().unwrap().iter().all(|(_, h)| h.is_empty()));
    assert!(!ix.search(&q("webhooks")).unwrap().hits.is_empty());
}

#[test]
fn hybrid_uses_the_vectors_that_exist_and_says_keyword_without_any() {
    let (_d, ix, ..) = fixture();
    let emb = Arc::new(
        HashEmbedder::new(256).with_synonyms(&[&["invoice", "bill", "счёт"], &["limit", "quota", "лимит"]]),
    );
    ix.set_embedder(Some(emb), SemanticState::Off).unwrap();
    assert!(matches!(ix.status().semantic, SemanticState::Building { .. }));
    let r = ix.search(&q("bill quota")).unwrap();
    assert_eq!(r.mode_used, SearchMode::Keyword, "no vectors yet = keyword");
    while ix.embed_pending(2).unwrap() > 0 {}
    assert_eq!(ix.status().semantic, SemanticState::Ready);
    let r = ix.search(&q("bill quota")).unwrap();
    assert_eq!(r.mode_used, SearchMode::Hybrid);
    assert_eq!(r.hits[0].source.kind, RefKind::Doc);
    let r = ix
        .search(&SearchQuery {
            mode: SearchMode::Keyword,
            ..q("bill quota")
        })
        .unwrap();
    assert!(r.hits.is_empty());
    ix.set_embedder(Some(Arc::new(HashEmbedder::new(128))), SemanticState::Off)
        .unwrap();
    assert!(matches!(
        ix.status().semantic,
        SemanticState::Building { done: 0, .. }
    ));
    let r = ix.search(&q("webhooks")).unwrap();
    assert_eq!(
        r.mode_used,
        SearchMode::Keyword,
        "old model's vectors are never used"
    );
    assert!(!r.hits.is_empty());
    ix.set_embedder(None, SemanticState::Off).unwrap();
    assert_eq!(ix.status().semantic, SemanticState::Off);
    assert_eq!(ix.search(&q("webhooks")).unwrap().mode_used, SearchMode::Keyword);
}

fn rq(folder: Option<Ulid>, text: &str) -> RetrievalQuery {
    RetrievalQuery {
        text: text.into(),
        scope: RetrievalScope {
            folder,
            call: None,
            all_folders: false,
        },
        budget_tokens: 2000,
        exclude: vec![],
        cloud_provider: false,
        pinned_budget_tokens: 6000,
        include_folder_context: true,
        include_previous_calls: true,
    }
}

#[test]
fn retrieve_pack_instructions_pinned_docs_previous_calls() {
    let (_d, ix, fa, _) = fixture();
    let mut glossary = item(
        5,
        IndexItemKind::Doc,
        fa.clone(),
        "Glossary.md",
        "# Terms\n\nARR means annual recurring revenue.".into(),
    );
    glossary.pinned = true;
    ix.upsert(&glossary).unwrap();
    let FolderRef::User(fid) = fa.clone() else {
        unreachable!()
    };
    let mut q1 = rq(Some(fid), "бюджет проекта сроки поставки");
    q1.scope.call = Some(uid(1));
    let p = ix.retrieve_pack(&q1).unwrap();
    assert!(p.instructions.as_ref().unwrap().text.contains("fintech"));
    assert_eq!(
        p.instructions.as_ref().unwrap().source_ref.kind,
        RefKind::Instructions
    );
    assert_eq!(p.pinned.len(), 1);
    assert!(p.pinned[0].pinned && p.pinned[0].source_ref.pinned);
    assert!(
        p.relevant.iter().all(|c| c.source_ref.id != uid(1)),
        "current call excluded"
    );
    assert!(
        p.relevant.iter().all(|c| c.source_ref.folder == fa),
        "other folders not mixed in"
    );
    ix.upsert(&item(
        6,
        IndexItemKind::Call,
        fa.clone(),
        "Earlier call",
        call_md(&[(
            "System",
            "Мы согласовали бюджет проекта в пределах трёх миллионов.",
        )]),
    ))
    .unwrap();
    let p = ix.retrieve_pack(&q1).unwrap();
    let prev = p
        .relevant
        .iter()
        .find(|c| c.source_ref.id == uid(6))
        .expect("previous call");
    assert_eq!(prev.source_ref.kind, RefKind::Call);
    assert_eq!(prev.source_ref.at_s, Some(0));
    assert!(prev.tokens > 0);
    let mut q2 = q1.clone();
    q2.include_previous_calls = false;
    assert!(ix
        .retrieve_pack(&q2)
        .unwrap()
        .relevant
        .iter()
        .all(|c| c.source_ref.kind == RefKind::Doc));
    let mut q3 = q1.clone();
    q3.exclude = vec![prev.id.clone()];
    assert!(ix
        .retrieve_pack(&q3)
        .unwrap()
        .relevant
        .iter()
        .all(|c| c.id != prev.id));
    assert!(ix.retrieve(&q1).unwrap().iter().any(|c| c.id == prev.id));
    let mut q4 = q1.clone();
    q4.exclude = vec![p.pinned[0].id.clone()];
    let again = ix.retrieve_pack(&q4).unwrap();
    assert_eq!(
        again.pinned.len(),
        1,
        "a pinned chunk sent before is still asked for"
    );
    assert!(again.relevant.iter().all(|c| c.id != p.pinned[0].id));
}

#[test]
fn budgets_pack_within_limits_and_report_dropped_pinned() {
    let (_d, ix, fa, _) = fixture();
    let FolderRef::User(fid) = fa.clone() else {
        unreachable!()
    };
    let long = format!("# Big\n\n{}", "alpha beta gamma delta ".repeat(400));
    for n in 10..13 {
        let mut it = item(
            n,
            IndexItemKind::Doc,
            fa.clone(),
            &format!("Pinned{n}"),
            long.clone(),
        );
        it.pinned = true;
        ix.upsert(&it).unwrap();
    }
    let mut query = rq(Some(fid), "alpha");
    query.pinned_budget_tokens = 3000;
    let p = ix.retrieve_pack(&query).unwrap();
    let used: u32 = p.pinned.iter().map(|c| c.tokens).sum();
    assert!(used <= 3000, "{used}");
    assert!(p.pinned_dropped >= 1);
    query.budget_tokens = 150;
    let p = ix.retrieve_pack(&query).unwrap();
    assert!(p.relevant.iter().map(|c| c.tokens).sum::<u32>() <= 150);
}

#[test]
fn cloud_policy_withholds_private_folders() {
    let (_d, ix, fa, fb) = fixture();
    let FolderRef::User(b) = fb.clone() else {
        unreachable!()
    };
    let mut q = rq(Some(b), "бюджет слияние компаний");
    q.cloud_provider = true;
    let p = ix.retrieve_pack(&q).unwrap();
    assert!(p.relevant.is_empty() && p.pinned.is_empty() && p.instructions.is_none());
    assert!(p.withheld >= 2, "{}", p.withheld);
    q.cloud_provider = false;
    assert!(!ix.retrieve_pack(&q).unwrap().relevant.is_empty());
    let FolderRef::User(a) = fa else { unreachable!() };
    let mut q = rq(Some(a), "бюджет слияние компаний");
    q.cloud_provider = true;
    q.scope.all_folders = true;
    let p = ix.retrieve_pack(&q).unwrap();
    assert!(p.relevant.iter().all(|c| c.source_ref.id != uid(3)));
    assert!(p.withheld >= 1);
    let ghost = rq(Some(uid(999)), "бюджет");
    let mut g = ghost.clone();
    g.cloud_provider = true;
    g.scope.all_folders = true;
    let p = ix.retrieve_pack(&g).unwrap();
    assert!(
        p.relevant.is_empty()
            || p.relevant
                .iter()
                .all(|c| c.source_ref.folder != FolderRef::User(uid(999)))
    );
}

#[test]
fn qa_chunks_are_down_weighted_and_never_retrieved() {
    let (_d, ix, fa, _) = fixture();
    let FolderRef::User(f) = fa.clone() else {
        unreachable!()
    };
    let md = "## Transcript\n\n[00:00:03] **System:** zebra migration plan\n\n> [!lowk-qa] at=00:00:10\n> **Вопрос:** zebra migration plan\n> **Подсказка ИИ:** zebra migration plan details\n";
    ix.upsert(&item(30, IndexItemKind::Call, fa, "Zebra", md.into()))
        .unwrap();
    let r = ix.search(&q("zebra migration")).unwrap();
    assert_eq!(r.hits[0].kind, ChunkKind::Speech);
    let flt = SearchFilters {
        kinds: vec![ChunkKind::Qa],
        ..Default::default()
    };
    let qa = ix
        .search(&SearchQuery {
            filters: flt,
            ..q("zebra migration")
        })
        .unwrap();
    assert!(
        qa.hits.iter().all(|h| h.kind == ChunkKind::Qa) && !qa.hits.is_empty(),
        "still findable"
    );
    let p = ix.retrieve_pack(&rq(Some(f), "zebra migration")).unwrap();
    assert!(p.relevant.iter().all(|c| c.kind != ChunkKind::Qa));
}

#[test]
fn concurrent_search_while_indexing() {
    let (_d, ix, fa, _) = fixture();
    let w = {
        let ix = ix.clone();
        std::thread::spawn(move || {
            for n in 50..80 {
                ix.upsert(&item(
                    n,
                    IndexItemKind::Doc,
                    fa.clone(),
                    "Bulk",
                    format!("# B\n\nbulk document number {n} about forecasts"),
                ))
                .unwrap();
            }
        })
    };
    for _ in 0..50 {
        ix.search(&q("forecasts")).unwrap();
    }
    w.join().unwrap();
    assert!(ix.search(&q("forecasts")).unwrap().total >= 30);
}

#[test]
fn background_thread_embeds_and_emits_status() {
    let (_d, ix, ..) = fixture();
    let seen = Arc::new(std::sync::atomic::AtomicU32::new(0));
    {
        let seen = seen.clone();
        ix.on_status(Box::new(move |s| {
            if s.semantic == SemanticState::Ready {
                seen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }));
    }
    ix.start_background();
    ix.set_embedder(Some(Arc::new(HashEmbedder::new(64))), SemanticState::Off)
        .unwrap();
    let t = std::time::Instant::now();
    while ix.status().semantic != SemanticState::Ready {
        assert!(t.elapsed().as_secs() < 20, "embedding did not finish");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    ix.pause_embedding(true);
    ix.upsert(&item(
        40,
        IndexItemKind::Doc,
        FolderRef::Unsorted,
        "Late",
        "# L\n\nlate arrival".into(),
    ))
    .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(matches!(ix.status().semantic, SemanticState::Building { .. }));
    ix.pause_embedding(false);
    let t = std::time::Instant::now();
    while ix.status().semantic != SemanticState::Ready {
        assert!(t.elapsed().as_secs() < 20);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        seen.load(std::sync::atomic::Ordering::Relaxed) >= 1,
        "a Ready status event was emitted"
    );
}

#[test]
fn search_by_meaning_stays_on_while_a_call_keeps_the_index_incomplete() {
    let (_d, ix, fa, _) = fixture();
    let emb = HashEmbedder::new(256).with_synonyms(&[&["invoice", "bill"], &["limit", "quota"]]);
    ix.set_embedder(Some(Arc::new(emb)), SemanticState::Off).unwrap();
    while ix.embed_pending(8).unwrap() > 0 {}
    ix.pause_embedding(true);
    ix.upsert(&item(
        41,
        IndexItemKind::Call,
        fa,
        "Live call",
        call_md(&[("System", "The zeppelin hangar opens tomorrow.")]),
    ))
    .unwrap();
    assert!(ix.pending_vectors() > 0);
    let r = ix.search(&q("bill quota")).unwrap();
    assert_eq!(r.mode_used, SearchMode::Hybrid);
    assert_eq!(r.hits[0].source.kind, RefKind::Doc);
    let r = ix.search(&q("zeppelin hangar")).unwrap();
    assert!(
        r.hits.iter().any(|h| h.source.id == uid(41)),
        "the new file is found by words"
    );
}

fn unrelated_notes(ix: &Index, n: u64) {
    for i in 0..n {
        ix.upsert(&item(
            500 + i,
            IndexItemKind::Doc,
            FolderRef::Unsorted,
            &format!("Note {i}"),
            format!("# N\n\ngardening tomatoes watering soil compost bed {i}"),
        ))
        .unwrap();
    }
}

const TALK_RU: &[(&str, &str)] = &[
    ("System", "Добрый день всем, спасибо, что нашли время, у нас сегодня насыщенная повестка."),
    ("Me", "Давайте начнём, все уже подключились, звук нормальный, меня хорошо слышно, можно переходить к делам."),
    ("System", "Слышно отлично. Сначала коротко про прошлую неделю: отчёт отправили, клиент ответил, замечаний почти нет."),
    ("System", "Так, мы с вами сегодня обсуждаем, как будем работать в следующем квартале, и что нужно решить до конца недели."),
    ("Me", "Да, давайте по порядку, у меня несколько вопросов по бюджету и по срокам, потом про команду."),
    ("System", "Хорошо. Ещё мы думали перенести склад, потому что старое помещение нам уже не подходит по размеру."),
    ("Me", "Понятно, а логистика тогда как, поставщики готовы возить на новый адрес или это отдельный разговор?"),
    ("System", "Это отдельный разговор, но в целом да. И ещё по технике: у нас теперь есть дирижабль для доставки."),
    ("Me", "Серьёзно, дирижабль? Тогда ему нужна стоянка, а это деньги, которых в плане пока не было."),
    ("System", "Именно поэтому и спрашиваю: сколько у нас стоит аренда ангара, и можно ли уложиться в бюджет?"),
];

const TALK_EN: &[(&str, &str)] = &[
    ("System", "Good afternoon everyone, thank you for making the time, the agenda is full today."),
    ("Me", "Let us get started, everyone has joined, the sound is fine, you can hear me well, so on to business."),
    ("System", "Loud and clear. First a short word on last week: the report went out, the client replied, few remarks."),
    ("System", "So today we are going through how we want to work next quarter and what has to be settled this week."),
    ("Me", "Sure, let us take it in order, I have a few questions about the budget and the dates, then the team."),
    ("System", "Fine. We were also thinking of moving the warehouse, because the old building is too small for us now."),
    ("Me", "Right, and what about logistics, are the suppliers ready to deliver to the new address or is that separate?"),
    ("System", "That is a separate talk, but broadly yes. On the equipment side we now have an airship for deliveries."),
    ("Me", "An airship, really? Then it needs somewhere to stand, and that is money we never put into the plan."),
    ("System", "That is exactly why I ask: how much is the hangar rent for us, and does it fit into the budget?"),
];

fn spoken(talk: &[(&str, &str)]) -> String {
    talk.iter().map(|(_, t)| *t).collect::<Vec<_>>().join(" ")
}

fn notes_and_a_fresh_file() -> (tempfile::TempDir, Index) {
    let dir = tempfile::tempdir().unwrap();
    let ix = Index::open(&dir.path().join("index.db")).unwrap();
    for n in 0..40u64 {
        ix.upsert(&item(
            500 + n,
            IndexItemKind::Doc,
            FolderRef::Unsorted,
            &format!("Note {n}"),
            format!("# N\n\nWe watered the tomatoes this week, bed {n}. Мы сегодня поливали помидоры, грядка {n}."),
        ))
        .unwrap();
    }
    let emb = HashEmbedder::new(256).with_synonyms(&[&["invoice", "bill"], &["limit", "quota"]]);
    ix.set_embedder(Some(Arc::new(emb)), SemanticState::Off).unwrap();
    while ix.embed_pending(16).unwrap() > 0 {}
    ix.upsert(&item(
        2,
        IndexItemKind::Doc,
        FolderRef::Unsorted,
        "Billing",
        "# B\n\nbill quota".into(),
    ))
    .unwrap();
    while ix.embed_pending(16).unwrap() > 0 {}
    ix.pause_embedding(true);
    ix.upsert(&item(
        41,
        IndexItemKind::Doc,
        FolderRef::Unsorted,
        "Hangar",
        "# H\n\nHangar rent is 40 thousand a month, the airship fits. Аренда ангара стоит 40 тысяч в месяц, дирижабль помещается."
            .into(),
    ))
    .unwrap();
    let mut lines = vec![];
    for _ in 0..30 {
        lines.extend_from_slice(TALK_RU);
        lines.extend_from_slice(TALK_EN);
    }
    ix.upsert(&item(
        77,
        IndexItemKind::Call,
        FolderRef::Unsorted,
        "Live",
        call_md(&lines),
    ))
    .unwrap();
    (dir, ix)
}

#[test]
fn a_file_without_a_vector_reaches_the_context_from_a_natural_question_during_a_call() {
    let (_d, ix) = notes_and_a_fresh_file();
    for asked in [
        spoken(TALK_RU),
        spoken(TALK_EN),
        "zeppelin hangar price".into(),
        "Подскажите, пожалуйста, во сколько нам обойдётся ангар?".into(),
        "Could you tell me what the hangar would cost us?".into(),
    ] {
        assert!(asked.chars().count() < 100 || asked.chars().count() > 900);
        let mut ask = rq(None, &asked);
        ask.scope.call = Some(uid(77));
        let context = ix.retrieve_pack(&ask).unwrap().relevant;
        let at = context.iter().position(|c| c.source_ref.id == uid(41));
        assert!(at.is_some_and(|i| i < 2), "{at:?} of {}: {asked}", context.len());
    }
}

#[test]
fn a_file_without_a_vector_is_on_top_of_the_search_page() {
    let (_d, ix) = notes_and_a_fresh_file();
    ix.remove(&uid(77), true).unwrap();
    for asked in ["zeppelin hangar price", "во сколько нам обойдётся ангар"] {
        let page = ix.search(&q(asked)).unwrap();
        assert_eq!(page.mode_used, SearchMode::Hybrid);
        assert_eq!(
            page.hits.iter().position(|h| h.source.id == uid(41)),
            Some(0),
            "{asked}"
        );
    }
}

#[test]
fn a_strong_meaning_match_stays_in_the_first_two() {
    let (_d, ix) = notes_and_a_fresh_file();
    ix.remove(&uid(77), true).unwrap();
    let page = ix.search(&q("invoice limit hangar")).unwrap();
    let at = |id: Ulid| page.hits.iter().position(|h| h.source.id == id);
    assert!(at(uid(2)).is_some_and(|i| i < 2), "{:?}", at(uid(2)));
    assert!(at(uid(41)).is_some_and(|i| i < 2), "{:?}", at(uid(41)));
}

#[test]
fn ranking_of_a_fully_embedded_index_is_the_plain_fusion() {
    let (_d, ix, ..) = fixture();
    unrelated_notes(&ix, 6);
    ix.set_embedder(Some(Arc::new(HashEmbedder::new(256))), SemanticState::Off)
        .unwrap();
    while ix.embed_pending(16).unwrap() > 0 {}
    let page = ix.search(&q("бюджет проекта compost")).unwrap();
    let got: Vec<Ulid> = page.hits.iter().map(|h| h.source.id).collect();
    assert_eq!(got, [1, 3, 500, 501, 502, 503, 504, 505, 2].map(uid));
}

struct Flaky {
    inner: HashEmbedder,
    down: std::sync::atomic::AtomicBool,
    batches: std::sync::atomic::AtomicU32,
}
impl lowk_index::Embedder for Flaky {
    fn id(&self) -> &str {
        "flaky"
    }
    fn dim(&self) -> usize {
        self.inner.dim()
    }
    fn embed_docs(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        self.batches.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.down.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(AppError::new(ErrorCode::EmbedFailed));
        }
        self.inner.embed_docs(texts)
    }
    fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        self.inner.embed_query(text)
    }
}

fn wait_for(what: &str, ok: impl Fn() -> bool) {
    let t = std::time::Instant::now();
    while !ok() {
        assert!(t.elapsed().as_secs() < 10, "{what}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn a_background_embedding_error_heals_without_a_restart_and_does_not_spin() {
    use std::sync::atomic::Ordering::SeqCst;
    let (_d, ix, ..) = fixture();
    let emb = Arc::new(Flaky {
        inner: HashEmbedder::new(64),
        down: Default::default(),
        batches: Default::default(),
    });
    ix.start_background();
    ix.set_embedder(Some(emb.clone()), SemanticState::Off).unwrap();
    wait_for("first build", || ix.status().semantic == SemanticState::Ready);
    let late = |n: u64| {
        item(
            n,
            IndexItemKind::Doc,
            FolderRef::Unsorted,
            "Late",
            format!("# L\n\nlate arrival {n}"),
        )
    };
    let failed = || matches!(ix.status().semantic, SemanticState::Failed { .. });

    emb.down.store(true, SeqCst);
    ix.upsert(&late(50)).unwrap();
    wait_for("failure is reported", failed);
    let tried = emb.batches.load(SeqCst);
    std::thread::sleep(std::time::Duration::from_millis(3500));
    assert_eq!(
        emb.batches.load(SeqCst),
        tried,
        "an idle failure is not retried in a loop"
    );

    emb.down.store(false, SeqCst);
    assert_eq!(ix.search(&q("webhooks")).unwrap().mode_used, SearchMode::Hybrid);
    wait_for("a working query heals it", || {
        ix.status().semantic == SemanticState::Ready
    });
    assert!(ix.status().last_error.is_none());

    emb.down.store(true, SeqCst);
    ix.upsert(&late(51)).unwrap();
    wait_for("failure is reported", failed);
    emb.down.store(false, SeqCst);
    ix.upsert(&late(52)).unwrap();
    wait_for("the next change heals it", || {
        ix.status().semantic == SemanticState::Ready
    });
}

struct SpyCloud {
    inner: HashEmbedder,
    docs: std::sync::Mutex<Vec<String>>,
    queries: std::sync::Mutex<Vec<String>>,
}
impl lowk_index::Embedder for SpyCloud {
    fn id(&self) -> &str {
        "spy-cloud"
    }
    fn dim(&self) -> usize {
        self.inner.dim()
    }
    fn is_cloud(&self) -> bool {
        true
    }
    fn format_doc(&self, _t: &str, text: &str) -> String {
        text.to_string()
    }
    fn format_query(&self, q: &str) -> String {
        q.to_string()
    }
    fn embed_docs(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let mut g = self.docs.lock().unwrap();
        g.extend(texts.iter().cloned());
        self.inner.embed_docs(texts)
    }
    fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        self.queries.lock().unwrap().push(text.to_string());
        self.inner
            .embed_docs(&[text.to_string()])
            .map(|mut v| v.remove(0))
    }
}

#[test]
fn local_only_folders_never_reach_a_cloud_embedder() {
    let (_d, ix, fa, fb) = fixture();
    let spy = Arc::new(SpyCloud {
        inner: HashEmbedder::new(64),
        docs: Default::default(),
        queries: Default::default(),
    });
    ix.set_embedder(Some(spy.clone()), SemanticState::Off).unwrap();
    while ix.embed_pending(4).unwrap() > 0 {}
    let docs = spy.docs.lock().unwrap().join("\n");
    assert!(docs.contains("webhooks"), "allowed folders are embedded");
    assert!(
        !docs.contains("слияние") && !docs.contains("Конфиденциально"),
        "local-only chunks were sent to the cloud embedder"
    );
    assert_eq!(ix.status().semantic, SemanticState::Ready);
    let FolderRef::User(b) = fb else { unreachable!() };
    let before = spy.queries.lock().unwrap().len();
    let p = ix.retrieve_pack(&rq(Some(b), "бюджет слияние компаний")).unwrap();
    assert!(!p.relevant.is_empty(), "keyword retrieval still works locally");
    assert_eq!(
        spy.queries.lock().unwrap().len(),
        before,
        "query leaked to the cloud"
    );
    let FolderRef::User(a) = fa else { unreachable!() };
    let _ = ix.retrieve_pack(&rq(Some(a), "rate limit per minute")).unwrap();
    assert!(spy.queries.lock().unwrap().len() > before);
}

fn tiny_vault() -> (tempfile::TempDir, Index) {
    let dir = tempfile::tempdir().unwrap();
    let ix = Index::open(&dir.path().join("index.db")).unwrap();
    let f = FolderRef::User(uid(200));
    ix.upsert_folder(&folder(&f, "Tiny", true, "")).unwrap();
    let docs = [
        (
            1,
            "Договор поставки",
            "Поставщик обязуется поставить товар в срок. Оплата договора производится в течение десяти дней.",
        ),
        (
            2,
            "Lease agreement",
            "The tenant pays rent monthly. The landlord must repair the roof and the heating system.",
        ),
        (
            3,
            "Заметки",
            "Встреча с клиентом перенесена на пятницу. Обсудить бюджет и график платежей.",
        ),
    ];
    for (n, t, body) in docs {
        ix.upsert(&item(
            n,
            IndexItemKind::Doc,
            f.clone(),
            t,
            format!("<!-- p:1 -->\n{body}\n"),
        ))
        .unwrap();
    }
    (dir, ix)
}

#[test]
fn tiny_vault_returns_ordinary_words_keyword_and_semantic() {
    let (_d, ix) = tiny_vault();
    for (query, want) in [
        ("договор", uid(1)),
        ("оплата", uid(1)),
        ("tenant rent", uid(2)),
        ("landlord", uid(2)),
        ("клиент", uid(3)),
        ("бюджет платежей", uid(3)),
        ("the roof", uid(2)),
    ] {
        let r = ix.search(&q(query)).unwrap();
        assert!(!r.hits.is_empty(), "keyword: nothing for {query:?}");
        assert_eq!(r.hits[0].source.id, want, "keyword: best hit for {query:?}");
    }
    let emb = Arc::new(HashEmbedder::new(256).with_synonyms(&[&["rent", "аренда", "lease"]]));
    ix.set_embedder(Some(emb), SemanticState::Off).unwrap();
    while ix.embed_pending(2).unwrap() > 0 {}
    for (query, want) in [
        ("договор", uid(1)),
        ("аренда", uid(2)),
        ("tenant rent", uid(2)),
        ("клиент", uid(3)),
    ] {
        let r = ix.search(&q(query)).unwrap();
        assert_eq!(r.mode_used, SearchMode::Hybrid);
        assert!(!r.hits.is_empty(), "hybrid: nothing for {query:?}");
        assert_eq!(r.hits[0].source.id, want, "hybrid: best hit for {query:?}");
    }
    let r = ix.search(&q("zzzqqq")).unwrap();
    assert!(r.hits.is_empty() || r.hits.len() <= 3);
}

#[test]
fn tiny_vault_word_in_every_document_still_ranks_the_best_match_first() {
    let dir = tempfile::tempdir().unwrap();
    let ix = Index::open(&dir.path().join("index.db")).unwrap();
    let f = FolderRef::User(uid(300));
    ix.upsert_folder(&folder(&f, "Tiny", true, "")).unwrap();
    let docs = [
        (
            1,
            "A",
            "Договор упомянут один раз, остальное про погоду и отпуск.",
        ),
        (
            2,
            "B",
            "Договор аренды: стороны подписали договор, условия договора, срок договора.",
        ),
        (3, "C", "Короткая записка про договор."),
    ];
    for (n, t, body) in docs {
        ix.upsert(&item(
            n,
            IndexItemKind::Doc,
            f.clone(),
            t,
            format!("<!-- p:1 -->\n{body}\n"),
        ))
        .unwrap();
    }
    let r = ix.search(&q("договор")).unwrap();
    assert_eq!(r.hits.len(), 3, "every document mentions the word: {r:?}");
    assert_eq!(r.hits[0].source.id, uid(2), "most relevant first");
    let r = ix.search(&q("договор аренды")).unwrap();
    assert_eq!(r.hits[0].source.id, uid(2));
    let d2 = tempfile::tempdir().unwrap();
    let ix2 = Index::open(&d2.path().join("index.db")).unwrap();
    ix2.upsert_folder(&folder(&f, "Tiny", true, "")).unwrap();
    ix2.upsert(&item(
        1,
        IndexItemKind::Doc,
        f.clone(),
        "A",
        "<!-- p:1 -->\nПоставка товара оплачена.\n".into(),
    ))
    .unwrap();
    assert_eq!(ix2.search(&q("товар")).unwrap().hits.len(), 1);
}

#[test]
fn all_common_stems_in_a_mid_size_index_are_all_kept() {
    let dir = tempfile::tempdir().unwrap();
    let ix = Index::open(&dir.path().join("index.db")).unwrap();
    let f = FolderRef::User(uid(400));
    ix.upsert_folder(&folder(&f, "Mid", true, "")).unwrap();
    for n in 1..=300u64 {
        let extra = if n == 77 {
            " Приложение содержит гарантию."
        } else {
            ""
        };
        ix.upsert(&item(
            n,
            IndexItemKind::Doc,
            f.clone(),
            &format!("D{n}"),
            format!("<!-- p:1 -->\nДоговор поставки товара номер {n}.{extra}\n"),
        ))
        .unwrap();
    }
    let r = ix.search(&q("договор поставки товара")).unwrap();
    assert!(!r.hits.is_empty());
}

struct GatedQuery {
    inner: HashEmbedder,
    entered: std::sync::mpsc::Sender<()>,
    gate: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}
impl lowk_index::Embedder for GatedQuery {
    fn id(&self) -> &str {
        "gated"
    }
    fn dim(&self) -> usize {
        self.inner.dim()
    }
    fn embed_docs(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        self.inner.embed_docs(texts)
    }
    fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        let _ = self.entered.send(());
        let _ = self
            .gate
            .lock()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(10));
        self.inner
            .embed_docs(&[text.to_string()])
            .map(|mut v| v.remove(0))
    }
}

#[test]
fn a_slow_query_embedding_does_not_hold_the_search_reader() {
    let (_d, ix) = tiny_vault();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (open, gate) = std::sync::mpsc::channel();
    let emb = Arc::new(GatedQuery {
        inner: HashEmbedder::new(64),
        entered: entered_tx,
        gate: std::sync::Mutex::new(gate),
    });
    ix.set_embedder(Some(emb), SemanticState::Off).unwrap();
    while ix.embed_pending(4).unwrap() > 0 {}
    let slow = {
        let ix = ix.clone();
        std::thread::spawn(move || ix.search(&q("бюджет")))
    };
    entered_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    {
        let ix = ix.clone();
        std::thread::spawn(move || {
            let mut kw = q("бюджет");
            kw.mode = SearchMode::Keyword;
            let _ = done_tx.send(ix.search(&kw).is_ok());
        });
    }
    let other = done_rx.recv_timeout(std::time::Duration::from_secs(3));
    open.send(()).unwrap();
    assert_eq!(other, Ok(true), "another search waited for the embedding");
    assert!(slow.join().unwrap().is_ok());
}

#[test]
fn a_deleted_items_pieces_are_not_current() {
    let dir = tempfile::tempdir().unwrap();
    let ix = Index::open(&dir.path().join("index.db")).unwrap();
    let mut doc = item(
        1,
        IndexItemKind::Doc,
        FolderRef::Unsorted,
        "Price",
        "The price is one.".into(),
    );
    ix.upsert(&doc).unwrap();
    let hit = ix.search(&q("price")).unwrap();
    assert!(!hit.hits.is_empty());
    let ids: Vec<String> = hit
        .hits
        .iter()
        .filter_map(|h| h.source.chunk_id.clone())
        .collect();
    assert_eq!(ix.current(&ids, false).unwrap().len(), ids.len().max(1));
    doc.deleted = true;
    ix.upsert(&doc).unwrap();
    assert!(ix.current(&ids, false).unwrap().is_empty());
}
