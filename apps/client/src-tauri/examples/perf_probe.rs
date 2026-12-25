//! perf_probe: OpenMayl storage/search/sanitizer performance harness.
//!
//! Generates a synthetic mailbox (default 10k messages) in a TEMP database
//! using only public mail-storage / mail-search / mail-security APIs, then
//! measures: upsert_message (+ upsert_body) throughput, list_threads with and
//! without stored summary_json snapshots, storage FTS search_messages,
//! mail-search execute_search (in-memory enumeration, the IPC path),
//! get_thread assembly (1-msg and 10-msg threads), HTML sanitization
//! throughput, IPC list payload size / body-leakage checks, and a deliberate
//! stored-summary leak experiment. Prints machine-readable BENCH/RESULT lines.
//!
//! Run: cargo run --release --example perf_probe [-- <n_msgs> [db_path]]
//! The temp DB is left in place (path printed as DB_PATH=...) so external
//! tooling (sqlite3 EXPLAIN QUERY PLAN / .timer) can inspect the same data.
//! The real application DB is never touched.

use std::time::{Duration, Instant};

use mail_core::{
    Attachment, HeaderPair, ListThreadsRequest, Mailbox, ParsedMessage, Participant, Tag,
    ThreadListSummary,
};
use mail_storage::{format_iso8601_utc, AccountRecord, MessageRecord, Storage};

const ACCOUNT: &str = "acct-perf";
const MAILBOX_INBOX: &str = "mb-inbox-perf";
const MAILBOX_SENT: &str = "mb-sent-perf";
const BASE_EPOCH: i64 = 1_735_689_600; // 2025-01-01T00:00:00Z
const ALL_MAIL_Q: &str = "NOT is:draft (is:inbox OR (is:sent AND to:me))";

fn pct(sorted_ms: &[f64], p: f64) -> f64 {
    if sorted_ms.is_empty() {
        return 0.0;
    }
    let idx = ((p / 100.0) * sorted_ms.len() as f64).ceil() as usize;
    sorted_ms[idx.saturating_sub(1).min(sorted_ms.len() - 1)]
}

fn bench<F: FnMut() -> usize>(label: &str, warmup: usize, iters: usize, mut f: F) -> usize {
    for _ in 0..warmup {
        std::hint::black_box(f());
    }
    let mut samples: Vec<f64> = Vec::with_capacity(iters);
    let mut last = 0usize;
    let wall = Instant::now();
    for _ in 0..iters {
        let t = Instant::now();
        last = f();
        samples.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    let total_ms = wall.elapsed().as_secs_f64() * 1000.0;
    let mut sorted = samples.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mean = samples.iter().sum::<f64>() / samples.len().max(1) as f64;
    println!(
        "BENCH {label} n={iters} p50_ms={:.3} p95_ms={:.3} mean_ms={:.3} min_ms={:.3} max_ms={:.3} wall_ms={total_ms:.1} last_count={last}",
        pct(&sorted, 50.0),
        pct(&sorted, 95.0),
        mean,
        sorted.first().copied().unwrap_or(0.0),
        sorted.last().copied().unwrap_or(0.0),
    );
    last
}

fn sender_for(i: usize) -> (&'static str, &'static str, &'static str) {
    // (name, email, category)
    match i % 8 {
        0 => ("Alice Anderson", "alice@example.com", "Personal"),
        1 => ("Bob Baker", "bob@example.com", "Personal"),
        2 => ("Carol Clark", "carol@example.com", "Updates"),
        3 => ("Dave Diaz", "dave@example.com", "Personal"),
        4 => ("Mega Shop", "promotions@megashop.example.com", "Promotions"),
        5 => ("Daily News", "news@dailyupdates.example.com", "Updates"),
        6 => ("Erin Ellis", "erin@example.com", "Personal"),
        _ => ("Frank Fox", "frank@example.com", "Updates"),
    }
}

fn body_for(i: usize, name: &str) -> String {
    let mut s = format!(
        "Hi {name},\n\nThis is performance probe message number {i} about project planning, \
         meeting notes, and delivery schedules for the coming quarter. \
         PERFBODYSENTINEL{i} marks this synthetic body so payload-leak checks can search for it. \
         Please review the attached figures and confirm the budget timeline before Friday.\n\n"
    );
    s.push_str(
        "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor \
         incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, quis nostrud \
         exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat. Duis aute irure \
         dolor in reprehenderit in voluptate velit esse cillum dolore eu fugiat nulla pariatur.\n\n",
    );
    if i.is_multiple_of(37) {
        s.push_str("Unusual token zebraquasar appears in this rare message for search tests.\n\n");
    }
    if i.is_multiple_of(10) {
        s.push_str(&format!(
            "Invoice INV-{i} payment due: please remit the outstanding invoice amount this week.\n\n"
        ));
    }
    if i.is_multiple_of(20) {
        s.push_str(
            "The quarterly report finance summary is attached for the board meeting. \
             Revenue, hiring, and roadmap items are covered in the quarterly report finance summary.\n\n",
        );
    }
    s.push_str("Regards,\nThe OpenMayl perf probe generator.\n");
    s
}

fn make_parsed(i: usize, thread_id: &str, multi: bool) -> ParsedMessage {
    let (sname, semail, category) = sender_for(i);
    let body = body_for(i, sname);
    let subject = if multi {
        format!("[Perf] Thread discussion {i} for quarterly planning")
    } else {
        format!("[Perf] Message {i}: quarterly planning and invoice {i}")
    };
    let recv = format_iso8601_utc(BASE_EPOCH + i as i64 * 3600);
    let mut tags = vec![Tag::system("INBOX", "Inbox")];
    tags.push(Tag {
        id: category.to_string(),
        name: category.to_string(),
        r#type: "category".to_string(),
    });
    if i.is_multiple_of(9) {
        tags.push(Tag::system("STARRED", "STARRED"));
    }
    ParsedMessage {
        id: format!("1001-{}", i + 1),
        connection_id: Some(ACCOUNT.to_string()),
        title: sname.to_string(),
        subject,
        tags,
        sender: Participant::new(sname, semail),
        to: vec![Participant::new("Perf User", "me@example.com")],
        cc: None,
        bcc: None,
        tls: true,
        received_on: recv,
        unread: !i.is_multiple_of(5),
        body: body.clone(),
        processed_html: format!("<p>{}</p>", body.replace('\n', "<br>")),
        blob_url: String::new(),
        decoded_body: Some(body.clone()),
        message_id: Some(format!("<perf{i}@example.com>")),
        thread_id: Some(thread_id.to_string()),
        attachments: None,
        is_draft: Some(false),
        ..ParsedMessage::default()
    }
}

fn marketing_html() -> String {
    let block = r#"<table width="600" cellpadding="0" cellspacing="0" style="border:1px solid #ddd"><tr><td>
<style>.hero{color:#123456;font-size:18px;margin:0;padding:10px} .cta{background-color:#0066cc;color:#ffffff}</style>
<h1 class="hero">Summer Sale - Up To 40% Off Everything</h1>
<p style="color:#333333;font-size:14px">Dear customer, our seasonal promotion is here with discounts on hundreds of products. Browse the catalogue, read the featured stories, and enjoy member-only pricing this week only.</p>
<p><a href="https://example.com/shop?utm_source=email" target="_blank" rel="noopener" style="color:#ffffff">Shop the sale now</a></p>
<img src="https://images.example.com/hero/banner-12345.jpg" alt="Sale banner" width="600" height="200">
<ul><li>Free shipping over $50</li><li>Extended returns for 60 days</li><li>Members earn double points</li></ul>
<table><tr><td>Product one</td><td>$19.99</td></tr><tr><td>Product two</td><td>$29.99</td></tr><tr><td>Product three</td><td>$9.99</td></tr></table>
<script>var tracker = 1; tracker++; // tracking pixel bootstrap</script>
<blockquote><p>Our customers love the quality and fast delivery.</p></blockquote>
<div style="display:none;font-size:0;line-height:0;max-height:0">preheader preview text hidden</div>
</td></tr></table>"#;
    let mut s = String::new();
    while s.len() < 51_200 {
        s.push_str(block);
        s.push('\n');
    }
    s
}

fn list_request(folder: &str, page: u32) -> ListThreadsRequest {
    ListThreadsRequest {
        folder: folder.to_string(),
        query: None,
        max_results: Some(page),
        label_ids: None,
        page_token: None,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let n_msgs: usize = args.get(1).and_then(|a| a.parse().ok()).unwrap_or(10_000);
    let db_path = args
        .get(2)
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("emayl_perf_probe.db"));
    for suffix in ["", "-wal", "-shm"] {
        let mut p = db_path.clone().into_os_string();
        p.push(suffix);
        let _ = std::fs::remove_file(std::path::PathBuf::from(p));
    }
    if let Some(parent) = db_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    println!(
        "PROBE_START n={n_msgs} os={} arch={}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    println!("DB_PATH={}", db_path.display());
    let probe_wall = Instant::now();

    let storage = Storage::open(&db_path).expect("open temp storage");
    // Round 3: verify open-time ANALYZE created sqlite_stat1 on this fresh DB
    // (external sqlite3 read; the Storage connection holds no open tx here).
    {
        match std::process::Command::new("sqlite3")
            .arg(db_path.as_os_str())
            .arg("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='sqlite_stat1';")
            .output()
        {
            Ok(o) => {
                let exists = String::from_utf8_lossy(&o.stdout).trim().to_string();
                println!("OPEN_STAT1_EXISTS={exists} sqlite3_status={}", o.status);
                if exists == "1" {
                    if let Ok(o2) = std::process::Command::new("sqlite3")
                        .arg(db_path.as_os_str())
                        .arg("SELECT tbl || '|' || idx || '|' || stat FROM sqlite_stat1 WHERE tbl='messages';")
                        .output()
                    {
                        println!(
                            "OPEN_STAT1_MESSAGES={}",
                            String::from_utf8_lossy(&o2.stdout).trim()
                        );
                    }
                }
            }
            Err(e) => println!("OPEN_STAT1_EXISTS=unavailable err={e}"),
        }
    }
    storage
        .upsert_account(&AccountRecord {
            id: ACCOUNT.to_string(),
            email: "me@example.com".to_string(),
            name: Some("Perf User".to_string()),
            provider_id: "imap".to_string(),
            status: "active".to_string(),
            is_default: true,
            created_at: String::new(),
            updated_at: String::new(),
        })
        .expect("upsert account");
    let mut inbox = Mailbox::new(MAILBOX_INBOX, ACCOUNT, "INBOX", 1001);
    inbox.special_use = Some("\\Inbox".to_string());
    inbox.delimiter = Some("/".to_string());
    storage
        .upsert_mailbox(&inbox)
        .expect("upsert inbox mailbox");
    let mut sent = Mailbox::new(MAILBOX_SENT, ACCOUNT, "Sent", 1001);
    sent.special_use = Some("\\Sent".to_string());
    sent.delimiter = Some("/".to_string());
    storage.upsert_mailbox(&sent).expect("upsert sent mailbox");

    // Layout: singles first (so the 1k checkpoint is 1000 threads), then
    // 10-message threads for the remaining ~10%.
    let multi_msgs = (n_msgs / 10 / 10) * 10;
    let single_msgs = n_msgs - multi_msgs;
    let multi_threads = multi_msgs / 10;
    let thread_of = |i: usize| -> String {
        if i < single_msgs {
            format!("t-single-{i:06}")
        } else {
            format!("t-multi-{:04}", (i - single_msgs) / 10)
        }
    };

    let mut upsert_elapsed = Duration::ZERO;
    let mut checkpoint_done = n_msgs < 1000;
    let mut bodies: Vec<(String, String, String)> = Vec::with_capacity(n_msgs);
    let t_insert_wall = Instant::now();
    for i in 0..n_msgs {
        let tid = thread_of(i);
        let parsed = make_parsed(i, &tid, i >= single_msgs);
        let html = parsed.processed_html.clone();
        let text = parsed.decoded_body.clone().unwrap_or_default();
        let mut record: MessageRecord =
            MessageRecord::from_parsed(ACCOUNT, MAILBOX_INBOX, &tid, (i + 1) as u64, &parsed)
                .expect("from_parsed");
        record.category = Some(sender_for(i).2.to_string());
        record.size = (parsed.body.len() + parsed.processed_html.len()) as u64;
        let t = Instant::now();
        storage.upsert_message(&record).expect("upsert_message");
        upsert_elapsed += t.elapsed();
        bodies.push((parsed.id.clone(), html, text));
        if !checkpoint_done && i + 1 == 1000 {
            checkpoint_done = true;
            println!("CHECKPOINT_1K_REACHED");
            let req = list_request("inbox", 50);
            bench("list_threads_no_summary_1k_page50", 3, 30, || {
                storage
                    .list_threads_for_account(ACCOUNT, &req, 50, None)
                    .expect("list 1k")
                    .threads
                    .len()
            });
            bench("search_messages_single_1k", 3, 30, || {
                storage
                    .search_messages("zebraquasar")
                    .expect("search 1k")
                    .len()
            });
            bench("get_thread_1msg_1k", 5, 50, || {
                storage
                    .get_thread(ACCOUNT, "t-single-000500")
                    .expect("get_thread 1k")
                    .messages
                    .len()
            });
            let plan1k = mail_search::parse_query("zebraquasar");
            bench("execute_search_single_1k", 1, 2, || {
                mail_search::execute_search(&storage, &plan1k)
                    .expect("execute_search 1k")
                    .len()
            });
        }
    }
    let insert_wall_ms = t_insert_wall.elapsed().as_secs_f64() * 1000.0;
    let upsert_ms = upsert_elapsed.as_secs_f64() * 1000.0;
    println!(
        "UPSERT_MESSAGE n={n_msgs} sync_ms={upsert_ms:.1} sync_per_sec={:.1} wall_ms={insert_wall_ms:.1}",
        n_msgs as f64 / (upsert_ms / 1000.0).max(0.001)
    );

    // Body blobs, mirroring sync (mail-sync engine.rs upsert_body per message).
    let t_body = Instant::now();
    let mut body_ms = 0.0f64;
    for (id, html, text) in &bodies {
        let t = Instant::now();
        storage
            .upsert_body(id, None, Some(html), Some(text))
            .expect("upsert_body");
        body_ms += t.elapsed().as_secs_f64() * 1000.0;
    }
    println!(
        "UPSERT_BODY n={} sync_ms={body_ms:.1} sync_per_sec={:.1} wall_ms={:.1}",
        bodies.len(),
        bodies.len() as f64 / (body_ms / 1000.0).max(0.001),
        t_body.elapsed().as_secs_f64() * 1000.0
    );
    println!(
        "COUNT_MESSAGES={}",
        storage.count_messages(ACCOUNT).expect("count")
    );

    // ---- 10k, NO stored summaries (summary_json absent == cleared) ----
    let req50 = list_request("inbox", 50);
    let req500 = list_request("inbox", 500);
    bench("list_threads_no_summary_10k_page50", 3, 30, || {
        storage
            .list_threads_for_account(ACCOUNT, &req50, 50, None)
            .expect("list no-sum")
            .threads
            .len()
    });
    bench("list_threads_no_summary_10k_page500", 1, 5, || {
        storage
            .list_threads_for_account(ACCOUNT, &req500, 500, None)
            .expect("list no-sum 500")
            .threads
            .len()
    });

    // get_thread assembly (unaffected by summaries)
    bench("get_thread_1msg_10k", 5, 100, || {
        storage
            .get_thread(ACCOUNT, "t-single-005000")
            .expect("get_thread 1msg")
            .messages
            .len()
    });
    bench("get_thread_10msg_10k", 3, 50, || {
        storage
            .get_thread(ACCOUNT, "t-multi-0000")
            .expect("get_thread 10msg")
            .messages
            .len()
    });

    // storage FTS search (list_threads-style tokenizer; LIMIT 100, blob per hit)
    for (label, q) in [
        ("single", "zebraquasar"),
        ("phrase_words", "quarterly report"),
        ("from_filter", "from:alice@example.com"),
        ("category_allmail_raw", ALL_MAIL_Q),
    ] {
        bench(&format!("search_messages_{label}_10k"), 3, 30, || {
            storage.search_messages(q).expect("search_messages").len()
        });
    }

    // mail-search execute_search: the actual IPC path (ipc.rs mail.listThreads with q).
    for (label, q) in [
        ("single", "zebraquasar"),
        ("phrase", "\"quarterly report\""),
        ("category_allmail", ALL_MAIL_Q),
        ("from_filter", "from:alice@example.com"),
    ] {
        let plan = mail_search::parse_query(q);
        let where_clause = mail_search::to_sql_where(&plan);
        println!(
            "SQLWHERE {label} clause={} params={:?}",
            where_clause.clause, where_clause.params
        );
        println!(
            "SQL_EXPLAIN_CANDIDATE {label} SELECT m.thread_id FROM messages m JOIN mailboxes mb ON mb.id = m.mailbox_id WHERE {} GROUP BY m.thread_id ORDER BY MAX(m.received_at) DESC, m.thread_id ASC",
            where_clause.clause
        );
        bench(&format!("execute_search_{label}_10k"), 1, 2, || {
            mail_search::execute_search(&storage, &plan)
                .expect("execute_search")
                .len()
        });
    }
    storage.analyze_messages().expect("analyze");
    println!("ANALYZE_MESSAGES_DONE");
    // ---- Round 2: IPC SQL fast-path (search_thread_ids + to_sql_search_query) ----
    for (label, q) in [
        ("single", "zebraquasar"),
        ("phrase", "\"quarterly report\""),
        ("from_filter", "from:alice@example.com"),
        ("category_allmail", ALL_MAIL_Q),
    ] {
        let plan = mail_search::parse_query(q);
        let eligible = mail_search::sql_fast_path_eligible(&plan);
        let query = mail_search::to_sql_search_query(&plan);
        println!(
            "SQLFAST {label} eligible={eligible} joins={:?} clause={} nparams={}",
            query.joins,
            query.clause,
            query.params.len()
        );
        bench(&format!("sql_search_{label}_10k"), 3, 30, || {
            storage
                .search_thread_ids(ACCOUNT, &query.joins, &query.clause, &query.params)
                .expect("sql search")
                .len()
        });
        // The search box's own path: the first page of 50, with summaries.
        bench(&format!("search_page_{label}"), 1, 15, || {
            storage
                .search_threads_page(ACCOUNT, &query.joins, &query.clause, &query.params, "inbox", None, 50, 0)
                .expect("search page")
                .threads
                .len()
        });
    }
    bench("count_by_folder_10k", 3, 20, || {
        storage
            .count_by_folder(ACCOUNT)
            .expect("count_by_folder")
            .iter()
            .map(|(_, c)| *c)
            .sum::<u64>() as usize
    });
    {
        let mut req_label = list_request("all", 50);
        req_label.label_ids = Some(vec!["STARRED".to_string()]);
        bench("list_threads_label_ids_starred_10k_page50", 1, 5, || {
            storage
                .list_threads_for_account(ACCOUNT, &req_label, 50, None)
                .expect("label list")
                .threads
                .len()
        });
    }

    // The exact list query (no FTS, inbox folder, page 50) for sqlite3 EXPLAIN.
    println!("LIST_SQL SELECT m.thread_id AS thread_id, MAX(m.account_id) AS account_id, MAX(t.summary_json) AS summary_json FROM messages m JOIN mailboxes mb ON mb.id = m.mailbox_id LEFT JOIN threads t ON t.id = m.thread_id WHERE (m.moved_to = 'INBOX' OR (m.moved_to IS NULL AND (lower(coalesce(mb.special_use, '')) LIKE '%inbox%' OR lower(mb.name) = 'inbox'))) AND NOT EXISTS (SELECT 1 FROM snoozed_threads st WHERE st.thread_id = m.thread_id AND st.account_id = m.account_id AND st.wake_at > strftime('%Y-%m-%dT%H:%M:%SZ', 'now')) AND NOT EXISTS (SELECT 1 FROM thread_labels tl WHERE tl.thread_id = m.thread_id AND tl.label_id = 'SNOOZED') GROUP BY m.thread_id ORDER BY MAX(m.received_at) DESC LIMIT 51 OFFSET 0");

    // ---- Populate stored summaries (sync backfill shape), then re-bench ----
    let t_backfill = Instant::now();
    let mut backfilled = 0usize;
    for i in 0..single_msgs {
        let tid = format!("t-single-{i:06}");
        let thread = storage
            .get_thread(ACCOUNT, &tid)
            .expect("backfill get_thread");
        if let Some(summary) = ThreadListSummary::from_thread(&thread) {
            let json = serde_json::to_string(&summary).expect("summary json");
            storage
                .upsert_thread_summary_json(ACCOUNT, &tid, &json)
                .expect("upsert summary");
            backfilled += 1;
        }
    }
    for tno in 0..multi_threads {
        let tid = format!("t-multi-{tno:04}");
        let thread = storage
            .get_thread(ACCOUNT, &tid)
            .expect("backfill get_thread multi");
        if let Some(summary) = ThreadListSummary::from_thread(&thread) {
            let json = serde_json::to_string(&summary).expect("summary json multi");
            storage
                .upsert_thread_summary_json(ACCOUNT, &tid, &json)
                .expect("upsert summary multi");
            backfilled += 1;
        }
    }
    println!(
        "SUMMARY_BACKFILL threads={backfilled} wall_ms={:.1} threads_per_sec={:.1}",
        t_backfill.elapsed().as_secs_f64() * 1000.0,
        backfilled as f64 / t_backfill.elapsed().as_secs_f64().max(0.001)
    );

    bench("list_threads_with_summary_10k_page50", 3, 30, || {
        storage
            .list_threads_for_account(ACCOUNT, &req50, 50, None)
            .expect("list sum")
            .threads
            .len()
    });
    bench("list_threads_with_summary_10k_page500", 1, 5, || {
        storage
            .list_threads_for_account(ACCOUNT, &req500, 500, None)
            .expect("list sum 500")
            .threads
            .len()
    });

    // IPC fast-path simulation (ipc.rs search branch): stored summary JSON
    // parsed directly, no thread assembly. Time 50 parses per call.
    let sample_ids: Vec<String> = (0..50)
        .map(|k| format!("t-single-{:06}", 9000usize.saturating_sub(k)))
        .collect();
    bench("ipc_stored_summary_parse50", 3, 20, || {
        let mut n = 0usize;
        for id in &sample_ids {
            if let Ok(Some(json)) = storage.get_stored_summary_json(ACCOUNT, id) {
                if serde_json::from_str::<ThreadListSummary>(&json).is_ok() {
                    n += 1;
                }
            }
        }
        n
    });

    // ---- Round 2: IPC summary-resolution costs (post-backfill) ----
    let matched_allmail: Vec<String> = {
        let plan = mail_search::parse_query(ALL_MAIL_Q);
        let query = mail_search::to_sql_search_query(&plan);
        storage
            .search_thread_ids(ACCOUNT, &query.joins, &query.clause, &query.params)
            .expect("matched allmail")
    };
    println!("MATCHED_ALLMAIL count={}", matched_allmail.len());
    let page50_ids: Vec<String> = matched_allmail.iter().take(50).cloned().collect();
    bench("ipc_summary_resolve_page50_strip_10k", 3, 20, || {
        let mut n = 0usize;
        for id in &page50_ids {
            if let Ok(Some(json)) = storage.get_stored_summary_json(ACCOUNT, id) {
                if let Ok(mut s) = serde_json::from_str::<ThreadListSummary>(&json) {
                    s.strip_bodies();
                    n += 1;
                }
            }
        }
        n
    });
    bench("ipc_sql_allmail_plus_page50_resolve_10k", 3, 20, || {
        let plan = mail_search::parse_query(ALL_MAIL_Q);
        let query = mail_search::to_sql_search_query(&plan);
        let ids = storage
            .search_thread_ids(ACCOUNT, &query.joins, &query.clause, &query.params)
            .expect("ipc sql allmail");
        let mut n = 0usize;
        for id in ids.iter().take(50) {
            if let Ok(Some(json)) = storage.get_stored_summary_json(ACCOUNT, id) {
                if let Ok(mut s) = serde_json::from_str::<ThreadListSummary>(&json) {
                    s.strip_bodies();
                    n += 1;
                }
            }
        }
        n
    });
    bench("ipc_filtered_resolve_all_allmail_inbox_10k", 1, 3, || {
        let mut hits = 0usize;
        for id in &matched_allmail {
            let summary = storage
                .get_stored_summary_json(ACCOUNT, id)
                .ok()
                .flatten()
                .and_then(|json| serde_json::from_str::<ThreadListSummary>(&json).ok());
            if let Some(mut s) = summary {
                s.strip_bodies();
                if s.labels.iter().any(|l| {
                    l.id.eq_ignore_ascii_case("INBOX") || l.name.eq_ignore_ascii_case("INBOX")
                }) || s.latest.tags.iter().any(|t| {
                    t.id.eq_ignore_ascii_case("INBOX") || t.name.eq_ignore_ascii_case("INBOX")
                }) {
                    hits += 1;
                }
            }
        }
        hits
    });

    // ---- IPC payload size + leakage (list page, summaries populated) ----
    let resp = storage
        .list_threads_for_account(ACCOUNT, &req50, 50, None)
        .expect("ipc list");
    let json = serde_json::to_string(&resp).expect("serialize list");
    let value = serde_json::to_value(&resp).expect("to_value list");
    let mut max_body = 0usize;
    let mut nonempty_bodies = 0usize;
    for t in &resp.threads {
        if let Some(s) = &t.summary {
            max_body = max_body
                .max(s.latest.body.len())
                .max(s.latest.processed_html.len());
            if !s.latest.body.is_empty() || !s.latest.processed_html.is_empty() {
                nonempty_bodies += 1;
            }
        }
    }
    println!(
        "IPC_LIST50 bytes={} value_bytes={} per_row={:.1} contains_perfbody_sentinel={} contains_decodedBody={} max_latest_body_or_html_len={max_body} rows_with_body={nonempty_bodies}",
        json.len(),
        serde_json::to_string(&value).expect("value json").len(),
        json.len() as f64 / 50.0,
        json.contains("PERFBODYSENTINEL"),
        json.contains("decodedBody"),
    );
    let thread10 = storage
        .get_thread(ACCOUNT, "t-multi-0000")
        .expect("thread10 json");
    println!(
        "IPC_GET_THREAD_10MSG bytes={}",
        serde_json::to_string(&thread10)
            .expect("ser thread10")
            .len()
    );

    // Deliberate leak experiment: a stored summary whose latest still carries
    // body/html/decodedBody/attachments (writer-side contract violation).
    {
        let parsed = ParsedMessage {
            id: "1001-999999".to_string(),
            title: "Leak Probe".to_string(),
            subject: "leak check".to_string(),
            tags: vec![Tag::system("INBOX", "Inbox")],
            sender: Participant::new("Leak", "leak@example.com"),
            to: vec![Participant::from_email("me@example.com")],
            received_on: "2099-01-01T00:00:00Z".to_string(),
            unread: false,
            body: "LEAKSENTINELBODY".to_string(),
            processed_html: "<p>LEAKSENTINELHTML</p>".to_string(),
            decoded_body: Some("LEAKSENTINELDECODED".to_string()),
            message_id: Some("<leak@example.com>".to_string()),
            thread_id: Some("t-leakcheck".to_string()),
            is_draft: Some(false),
            ..ParsedMessage::default()
        };
        let rec =
            MessageRecord::from_parsed(ACCOUNT, MAILBOX_INBOX, "t-leakcheck", 999999, &parsed)
                .expect("leak rec");
        storage.upsert_message(&rec).expect("leak upsert");
        let thread = storage
            .get_thread(ACCOUNT, "t-leakcheck")
            .expect("leak get_thread");
        let mut summary = ThreadListSummary::from_thread(&thread).expect("leak summary");
        summary.latest.body = "LEAKSENTINELBODY".to_string();
        summary.latest.processed_html = "<p>LEAKSENTINELHTML</p>".to_string();
        summary.latest.decoded_body = Some("LEAKSENTINELDECODED".to_string());
        summary.latest.attachments = Some(vec![Attachment {
            attachment_id: "a-leak".to_string(),
            filename: "leak.txt".to_string(),
            mime_type: "text/plain".to_string(),
            size: 14,
            body: "LEAKSENTINELB64".to_string(),
            headers: vec![HeaderPair {
                name: Some("Content-Type".to_string()),
                value: Some("text/plain".to_string()),
            }],
        }]);
        storage
            .upsert_thread_summary(ACCOUNT, "t-leakcheck", &summary)
            .expect("leak store summary");
        let page1 = storage
            .list_threads_for_account(ACCOUNT, &list_request("inbox", 1), 1, None)
            .expect("leak list");
        let leak_json = serde_json::to_string(&page1).expect("leak serialize");
        println!(
            "LEAK_TEST page1_bytes={} first_thread={} contains_body={} contains_html={} contains_decoded={} contains_attachment_b64={}",
            leak_json.len(),
            page1.threads.first().map(|t| t.id.as_str()).unwrap_or(""),
            leak_json.contains("LEAKSENTINELBODY"),
            leak_json.contains("LEAKSENTINELHTML"),
            leak_json.contains("LEAKSENTINELDECODED"),
            leak_json.contains("LEAKSENTINELB64"),
        );
    }

    // ---- Sanitize throughput ----
    let html = marketing_html();
    let once = mail_security::preprocess_email_html(&html).expect("sanitize once");
    println!(
        "SANITIZE_INPUT bytes={} output_bytes={} remote_images={}",
        html.len(),
        once.html.len(),
        once.has_remote_images
    );
    let iters = 100usize;
    let t_san = Instant::now();
    let mut out_len = 0usize;
    for _ in 0..iters {
        let r = mail_security::preprocess_email_html(&html).expect("sanitize bench");
        out_len = r.html.len();
        std::hint::black_box(&r);
    }
    let san_ms = t_san.elapsed().as_secs_f64() * 1000.0;
    println!(
        "SANITIZE_BENCH iters={iters} total_ms={san_ms:.1} per_msg_ms={:.3} input_mb_per_sec={:.2} output_len={out_len}",
        san_ms / iters as f64,
        (html.len() as f64 * iters as f64 / 1e6) / (san_ms / 1000.0).max(0.001)
    );

    // ---- Round 3 additions (post-backfill, pre-mutation benches first) ----
    {
        let plan_imp = mail_search::parse_query("is:important");
        let q_imp = mail_search::to_sql_search_query(&plan_imp);
        println!(
            "SQLFAST_R3 important clause={} params={:?}",
            q_imp.clause, q_imp.params
        );
        bench("sql_search_important_10k", 3, 30, || {
            storage
                .search_thread_ids(ACCOUNT, &q_imp.joins, &q_imp.clause, &q_imp.params)
                .expect("sql important")
                .len()
        });
        let mut req_unread = list_request("all", 50);
        req_unread.label_ids = Some(vec!["UNREAD".to_string()]);
        bench("list_threads_label_ids_unread_10k_page50", 1, 5, || {
            storage
                .list_threads_for_account(ACCOUNT, &req_unread, 50, None)
                .expect("unread list")
                .threads
                .len()
        });
        let ids_range = |start: usize, count: usize| -> Vec<String> {
            (start..start + count)
                .map(|i| format!("t-single-{i:06}"))
                .collect()
        };
        // move_thread with NO resolvable ARCHIVE mailbox: locations query +
        // dest lookup miss + tx(update+tag rewrite+summary delete), no enqueue.
        let move_ids = ids_range(0, 1000);
        let t = Instant::now();
        let mut moved: u64 = 0;
        for id in &move_ids {
            moved += storage
                .move_thread(ACCOUNT, id, "ARCHIVE")
                .expect("r3 move no dest");
        }
        let wall = t.elapsed().as_secs_f64() * 1000.0;
        println!(
            "R3_MOVE_NO_DEST n=1000 wall_ms={wall:.1} per_move_ms={:.3} rows={moved}",
            wall / 1000.0
        );
        // Create the Archive mailbox so the destination resolves, then the
        // same move goes through the outbox enqueue path (1 op/thread here).
        let archive = Mailbox::new("mb-archive-perf", ACCOUNT, "Archive", 1001);
        storage.upsert_mailbox(&archive).expect("archive mailbox");
        let outbox_before = storage.list_outbox(None).map(|v| v.len()).unwrap_or(0);
        let move_ids2 = ids_range(1000, 1000);
        let t = Instant::now();
        let mut moved2: u64 = 0;
        for id in &move_ids2 {
            moved2 += storage
                .move_thread(ACCOUNT, id, "ARCHIVE")
                .expect("r3 move with dest");
        }
        let wall = t.elapsed().as_secs_f64() * 1000.0;
        let outbox_after = storage.list_outbox(None).map(|v| v.len()).unwrap_or(0);
        println!(
            "R3_MOVE_WITH_DEST_ENQUEUE n=1000 wall_ms={wall:.1} per_move_ms={:.3} rows={moved2} outbox_before={outbox_before} outbox_after={outbox_after}",
            wall / 1000.0
        );
        // Bulk modify: generic label (per-thread set_thread_label + invalidate loop).
        let bulk_ids = ids_range(2000, 1000);
        let t = Instant::now();
        storage
            .modify_thread_labels(ACCOUNT, &bulk_ids, &["PERFBULK".to_string()], &[])
            .expect("r3 bulk generic modify");
        let wall = t.elapsed().as_secs_f64() * 1000.0;
        println!(
            "R3_MODIFY_BULK_GENERIC_1000 wall_ms={wall:.1} per_thread_ms={:.3}",
            wall / 1000.0
        );
        // Bulk modify: STARRED (per-thread flagged+label+tag rewrite + invalidate loop).
        let star_ids = ids_range(3000, 1000);
        let t = Instant::now();
        storage
            .modify_thread_labels(ACCOUNT, &star_ids, &["STARRED".to_string()], &[])
            .expect("r3 bulk starred modify");
        let wall = t.elapsed().as_secs_f64() * 1000.0;
        println!(
            "R3_MODIFY_BULK_STARRED_1000 wall_ms={wall:.1} per_thread_ms={:.3}",
            wall / 1000.0
        );
        // Invalidate-only loop (summaries still present for this range):
        // isolates the extra DELETE per mutation thread.
        let inv_ids = ids_range(4000, 1000);
        let t = Instant::now();
        for id in &inv_ids {
            storage
                .invalidate_thread_summary(ACCOUNT, id)
                .expect("r3 invalidate");
        }
        let wall = t.elapsed().as_secs_f64() * 1000.0;
        println!(
            "R3_INVALIDATE_ONLY_1000 wall_ms={wall:.1} per_thread_ms={:.3}",
            wall / 1000.0
        );
    }

    let db_bytes = std::fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
    let wal_bytes = std::fs::metadata(format!("{}-wal", db_path.display()))
        .map(|m| m.len())
        .unwrap_or(0);
    println!("DB_BYTES={db_bytes} WAL_BYTES={wal_bytes}");
    println!(
        "PROBE_DONE wall_ms={:.1}",
        probe_wall.elapsed().as_secs_f64() * 1000.0
    );
}
