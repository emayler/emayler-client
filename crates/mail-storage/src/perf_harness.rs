//! Ignored release-mode size/timing harness for storage format work.
//! Seeds messages the way the sync engine's ingest does (envelope with
//! body/processed_html/decoded_body set, plus raw MIME + processed HTML +
//! plain text blobs) and reports per-column bytes and hot-path timings.
//!
//! Run: cargo test -p mail-storage --release --lib perf_harness --offline -- --ignored --nocapture

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use mail_core::{Mailbox, ParsedMessage, Participant};

    use crate::records::{IngestMessage, MessageRecord};
    use crate::{format_iso8601_utc, AccountRecord, Storage};

    const MSGS: usize = 400;
    const THREAD_MSGS: usize = 50;
    const BODY_BYTES: usize = 20_000;

    fn body(seed: usize) -> String {
        // Varied pseudo-random prose so compression ratios are realistic
        // (a single repeated line would compress to ~1%).
        const WORDS: &[&str] = &[
            "quarterly",
            "zebra",
            "invoice",
            "project",
            "budget",
            "meeting",
            "harbor",
            "lantern",
            "vector",
            "meadow",
            "cobalt",
            "fjord",
            "granite",
            "harvest",
            "indigo",
            "juniper",
            "kindle",
            "lagoon",
            "mosaic",
            "nectar",
            "onyx",
            "pencil",
            "quartz",
            "rowan",
            "saffron",
            "tundra",
            "umbra",
            "velvet",
            "walnut",
            "xenon",
            "yonder",
            "zephyr",
            "atlas",
            "birch",
            "cinder",
            "delta",
            "ember",
            "flint",
            "garnet",
            "hazel",
            "ion",
            "jasper",
        ];
        let mut state = (seed as u64)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            .wrapping_add(1);
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            WORDS[((state >> 33) as usize) % WORDS.len()]
        };
        let mut text = String::with_capacity(BODY_BYTES);
        text.push_str(&format!("Message {seed}: "));
        while text.len() < BODY_BYTES {
            for _ in 0..12 {
                text.push_str(next());
                text.push(' ');
            }
            text.push_str("zebra invoice updates.\n");
        }
        text.truncate(BODY_BYTES);
        text
    }

    fn median(mut v: Vec<f64>) -> f64 {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[v.len() / 2]
    }

    #[test]
    #[ignore = "release harness: run with --release --ignored --nocapture"]
    fn perf_sizes_and_hot_paths() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("perf.db");
        let storage = Storage::open(&path).expect("open");
        storage
            .upsert_account(&AccountRecord::new("acc", "user@example.com", "imap"))
            .expect("account");
        let mut mb = Mailbox::new("acc/INBOX", "acc", "INBOX", 1000);
        mb.special_use = Some("\\Inbox".to_string());
        storage.upsert_mailbox(&mb).expect("mailbox");

        let threads = MSGS / THREAD_MSGS;
        let mut items: Vec<IngestMessage> = Vec::new();
        for i in 0..MSGS {
            let thread_id = format!("t-{}", i / THREAD_MSGS);
            let text = body(i);
            let html = format!("<p>{text}</p>");
            let raw = format!(
                "From: Sender <sender{i}@example.com>\r\nSubject: Thread {i}\r\n\
                 Content-Type: multipart/alternative; boundary=\"b\"\r\n\r\n--b\r\n\
                 Content-Type: text/plain\r\n\r\n{text}\r\n--b\r\n\
                 Content-Type: text/html\r\n\r\n{html}\r\n--b--\r\n"
            )
            .into_bytes();
            let mut parsed = ParsedMessage {
                id: format!("m-{i}"),
                connection_id: Some("acc".to_string()),
                title: "Sender".to_string(),
                subject: format!("Thread {i}"),
                sender: Participant::new("Sender", format!("sender{i}@example.com")),
                to: vec![Participant::new("User", "user@example.com")],
                received_on: format_iso8601_utc(1_767_225_600 + i as i64 * 60),
                unread: i % 2 == 0,
                body: html.clone(),
                processed_html: html.clone(),
                decoded_body: Some(text.clone()),
                message_id: Some(format!("<m-{i}@example.com>")),
                thread_id: Some(thread_id.clone()),
                ..ParsedMessage::default()
            };
            parsed.unread = i % 2 == 0;
            let record =
                MessageRecord::from_parsed("acc", "acc/INBOX", &thread_id, (i + 1) as u64, &parsed)
                    .expect("record");
            items.push(IngestMessage {
                record,
                raw_mime: Some(raw),
                processed_html: Some(html),
                body_text: Some(text),
                queue_new_mail: false,
            });
        }
        let t0 = Instant::now();
        for chunk in items.chunks(100) {
            storage.ingest_batch(chunk).expect("ingest");
        }
        eprintln!(
            "seed {MSGS} msgs ({threads} threads) in {:.2}s",
            t0.elapsed().as_secs_f64()
        );
        storage.analyze_messages().expect("analyze");

        // ---- sizes -----------------------------------------------------
        let conn = storage.lock().expect("lock");
        let sum = |sql: &str| -> i64 {
            match conn.query_row(sql, [], |r| r.get::<_, Option<i64>>(0)) {
                Ok(v) => v.unwrap_or(0),
                Err(e) => {
                    eprintln!("  sum failed for {sql}: {e}");
                    0
                }
            }
        };
        let db_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let wal_bytes = std::fs::metadata(path.with_extension("db-wal"))
            .map(|m| m.len())
            .unwrap_or(0);
        eprintln!("db file bytes: {db_bytes}  wal bytes: {wal_bytes}");
        for (label, sql) in [
            (
                "messages.body_text",
                "SELECT SUM(LENGTH(body_text)) FROM messages",
            ),
            (
                "messages.parsed_json",
                "SELECT SUM(LENGTH(parsed_json)) FROM messages",
            ),
            (
                "message_blobs.raw_mime",
                "SELECT SUM(LENGTH(raw_mime)) FROM message_blobs",
            ),
            (
                "message_blobs.processed_html",
                "SELECT SUM(LENGTH(processed_html)) FROM message_blobs",
            ),
            (
                "message_blobs.body_text",
                "SELECT SUM(LENGTH(body_text)) FROM message_blobs",
            ),
            (
                "threads.summary_json",
                "SELECT SUM(LENGTH(summary_json)) FROM threads",
            ),
            (
                "message_fts_data",
                "SELECT SUM(LENGTH(block)) FROM message_fts_data",
            ),
            (
                "message_fts_docsize",
                "SELECT SUM(LENGTH(sz)) FROM message_fts_docsize",
            ),
            ("message_meta", "SELECT COUNT(*) FROM message_meta"),
        ] {
            eprintln!("  {label}: {}", sum(sql));
        }
        match conn.prepare("SELECT name, SUM(pgsize) FROM dbstat GROUP BY name ORDER BY 2 DESC") {
            Ok(mut stmt) => {
                let rows = stmt
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
                    .expect("dbstat query");
                for row in rows {
                    let (name, bytes) = row.expect("dbstat row");
                    if bytes > 10_000 {
                        eprintln!("  dbstat {name}: {bytes}");
                    }
                }
            }
            Err(e) => eprintln!("  dbstat unavailable: {e}"),
        }
        for plan_sql in [
            "SELECT COUNT(DISTINCT m.thread_id) FROM messages m JOIN mailboxes mb ON mb.id = m.mailbox_id WHERE m.account_id='acc' AND m.unread=1",
            "SELECT b.message_id, b.raw_mime, b.processed_html, b.body_text FROM message_blobs b JOIN messages m ON m.id=b.message_id WHERE m.account_id='acc' AND m.thread_id='t-0'",
        ] {
            eprintln!("EXPLAIN {plan_sql}");
            let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {plan_sql}")).expect("eqp");
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(3))
                .expect("eqp rows");
            for row in rows {
                eprintln!("  {}", row.expect("eqp row"));
            }
        }
        drop(conn);

        // ---- timings ---------------------------------------------------
        let timeit = |name: &str, mut f: Box<dyn FnMut()>| {
            f();
            let mut samples = Vec::new();
            for _ in 0..5 {
                let t = Instant::now();
                f();
                samples.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            let m = median(samples.clone());
            eprintln!("{name}: median {m:.2} ms (all: {samples:?})");
        };
        timeit(
            "get_thread(50 msgs)",
            Box::new(|| {
                let th = storage.get_thread("acc", "t-0").expect("thread");
                std::hint::black_box(th.messages.len());
            }),
        );
        timeit(
            "count_by_folder",
            Box::new(|| {
                std::hint::black_box(storage.count_by_folder("acc").expect("counts"));
            }),
        );
        timeit(
            "unread_count inbox",
            Box::new(|| {
                std::hint::black_box(storage.unread_count("acc", "inbox").expect("unread"));
            }),
        );
        timeit(
            "list_threads page(50)",
            Box::new(|| {
                let req = mail_core::ListThreadsRequest {
                    folder: "inbox".to_string(),
                    max_results: Some(50),
                    ..Default::default()
                };
                std::hint::black_box(
                    storage
                        .list_threads_for_account("acc", &req, 50, None)
                        .expect("list"),
                );
            }),
        );

        let t = Instant::now();
        drop(storage);
        let reopened = Storage::open(&path).expect("reopen");
        eprintln!(
            "Storage::open (existing db): {:.2} ms",
            t.elapsed().as_secs_f64() * 1000.0
        );
        std::hint::black_box(reopened.schema_version().expect("version"));
    }
}
