//! Fixture-driven tests for the stage-1 sanitizer: realistic marketing
//! mail, a quoted reply chain, a hostile payload, and plain/tabled mail.
//! Every fixture must also be idempotent under re-sanitization.

use mail_security::preprocess_email_html;

const MARKETING: &str = include_str!("fixtures/marketing.html");
const QUOTED: &str = include_str!("fixtures/quoted_reply.html");
const HOSTILE: &str = include_str!("fixtures/hostile.html");
const SIMPLE: &str = include_str!("fixtures/simple.html");
const TABLE: &str = include_str!("fixtures/table_report.html");

fn clean(html: &str) -> mail_security::SanitizedEmail {
    preprocess_email_html(html).expect("sanitize fixture")
}

#[test]
fn marketing_email_survives_sanitized() {
    let out = clean(MARKETING);
    // Remote hero image present, inline cid logo resolved.
    assert!(out.has_remote_images, "{}", out.html);
    assert_eq!(out.attachment_cids, vec!["shop-logo"]);
    // Tracking pixel and hidden preheader gone.
    assert!(!out.html.contains("tracker.example.com"), "{}", out.html);
    assert!(
        !out.html.contains("hidden") && !out.html.contains("Spring sale: 40%"),
        "{}",
        out.html
    );
    // Dangerous CSS gone, safe declarations kept.
    assert!(!out.html.contains("@import"), "{}", out.html);
    assert!(!out.html.contains("url("), "{}", out.html);
    assert!(!out.html.contains("@keyframes"), "{}", out.html);
    assert!(
        out.html.contains("background-color:#2563eb")
            || out.html.contains("background-color: #2563eb")
            || out.html.contains("#2563eb"),
        "{}",
        out.html
    );
    // Title removed, links hardened, unsubscribe mailto kept.
    assert!(!out.html.contains("<title"), "{}", out.html);
    assert!(out.html.contains("target=\"_blank\""), "{}", out.html);
    assert!(
        out.html.contains("rel=\"noopener noreferrer\""),
        "{}",
        out.html
    );
    assert!(
        out.html.contains("mailto:unsubscribe@shop.example.com"),
        "{}",
        out.html
    );
    // Table layout attributes survive.
    assert!(out.html.contains("cellpadding=\"0\""), "{}", out.html);
    assert!(out.html.contains("bgcolor=\"#f3f4f6\""), "{}", out.html);
}

#[test]
fn quoted_reply_chain_collapses_outermost_only() {
    let out = clean(QUOTED);
    // Exactly one generated toggle for the whole chain.
    assert_eq!(out.html.matches("quoted-toggle").count(), 1, "{}", out.html);
    assert!(out.html.contains("Show quoted text"), "{}", out.html);
    // Inner quote structure remains readable inside the toggle.
    assert!(out.html.contains("First draft attached"), "{}", out.html);
    // Link hardening applied, existing _self overwritten.
    assert!(out.html.contains("target=\"_blank\""), "{}", out.html);
    assert!(out.html.contains("tel:+15551234567"), "{}", out.html);
}

#[test]
fn hostile_email_is_neutralized() {
    let out = clean(HOSTILE);
    let lowered = out.html.to_ascii_lowercase();
    for needle in [
        "<script",
        "alert(",
        "javascript:",
        "data:text/html",
        "<iframe",
        "<form",
        "<input",
        "<button",
        "<object",
        "<embed",
        "<svg",
        "onload=",
        "onclick=",
        "onerror=",
        "onmouseover=",
        "onbegin=",
        "srcdoc=",
        "expression(",
        "url(javascript:",
        "evil.example",
        "hidden preview text",
        "xss-",
    ] {
        assert!(
            !lowered.contains(needle),
            "hostile residue {needle:?} in {}",
            out.html
        );
    }
    // Benign text of the message is retained.
    assert!(out.html.contains("You have won"), "{}", out.html);
}

#[test]
fn simple_and_tabled_mail_preserved() {
    let simple = clean(SIMPLE);
    assert!(simple.html.contains("<b>plain</b>"), "{}", simple.html);
    assert!(
        simple.html.contains("mailto:team@example.com"),
        "{}",
        simple.html
    );
    assert_eq!(simple.attachment_cids, vec!["signature-logo"]);
    assert!(!simple.has_remote_images);

    let table = clean(TABLE);
    assert!(table.html.contains("colspan=\"2\""), "{}", table.html);
    assert!(table.html.contains("bgcolor=\"#e5e7eb\""), "{}", table.html);
    assert!(table.html.contains("valign=\"top\""), "{}", table.html);
    assert!(table.html.contains("Café Metrics"), "{}", table.html);
    assert!(table.html.contains("quoted-toggle"), "{}", table.html);
}

#[test]
fn fixtures_are_idempotent() {
    for (name, fixture) in [
        ("marketing", MARKETING),
        ("quoted_reply", QUOTED),
        ("hostile", HOSTILE),
        ("simple", SIMPLE),
        ("table_report", TABLE),
    ] {
        let once = clean(fixture);
        let twice = clean(&once.html);
        assert_eq!(once.html, twice.html, "fixture {name} not idempotent");
        assert_eq!(
            once.has_remote_images, twice.has_remote_images,
            "fixture {name}"
        );
        assert_eq!(
            once.attachment_cids, twice.attachment_cids,
            "fixture {name}"
        );
    }
}
