use super::{Result, CHANGED};
use serde_json::{json, Value};
use std::path::Path;
use uuid::Uuid;

#[cfg(apple_intelligence)]
mod bridge {
    use super::*;
    use std::ffi::{c_char, CStr, CString};
    use tokio::sync::oneshot;

    extern "C" {
        pub fn emayl_apple_status() -> i32;
        fn emayl_apple_generate(
            rules: *const c_char,
            prompt: *const c_char,
            token: usize,
            finish: extern "C" fn(usize, i32, *const c_char),
        );
        fn emayl_apple_prewarm(rules: *const c_char);
    }

    extern "C" fn complete(token: usize, code: i32, output: *const c_char) {
        // Swift calls once, with a string valid only for the duration of this callback.
        let tx = unsafe { Box::from_raw(token as *mut oneshot::Sender<Result<String>>) };
        let result = if code == 0 && !output.is_null() {
            let text = unsafe { CStr::from_ptr(output) }
                .to_string_lossy()
                .trim()
                .to_owned();
            if text.is_empty() {
                Err(message(8))
            } else {
                Ok(text)
            }
        } else {
            // Detail is only an error type/case name from Swift, never mail text.
            let detail = if output.is_null() {
                String::new()
            } else {
                unsafe { CStr::from_ptr(output) }
                    .to_string_lossy()
                    .into_owned()
            };
            tracing::warn!(code, detail = %detail, "Apple Intelligence request failed");
            *super::LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner()) =
                format!("{code} {detail}");
            Err(message(code))
        };
        let _ = tx.send(result);
    }

    pub fn prewarm() {
        let rules = CString::new(super::super::INSTRUCTIONS).unwrap();
        unsafe {
            emayl_apple_prewarm(rules.as_ptr());
        }
    }

    /// One retry for transient failures (busy model, overlapping prewarm/request).
    pub async fn generate(prompt: &str) -> Result<String> {
        match generate_once(prompt).await {
            Err(e) if e == message(10) || e == message(11) => {
                tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                generate_once(prompt).await
            }
            other => other,
        }
    }

    async fn generate_once(prompt: &str) -> Result<String> {
        let generation = super::GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        let rules = CString::new(super::super::INSTRUCTIONS).unwrap();
        let input = CString::new(prompt).map_err(|_| message(4))?;
        let (tx, mut rx) = oneshot::channel::<Result<String>>();
        // The bridge copies both strings synchronously and owns the sender until completion.
        unsafe {
            emayl_apple_generate(
                rules.as_ptr(),
                input.as_ptr(),
                Box::into_raw(Box::new(tx)) as usize,
                complete,
            )
        };
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
        loop {
            match tokio::time::timeout(std::time::Duration::from_millis(100), &mut rx).await {
                Ok(Ok(result)) => return result,
                Ok(Err(_)) => return Err(message(4)),
                Err(_) => {
                    if super::GENERATION.load(std::sync::atomic::Ordering::SeqCst) != generation {
                        return Err(message(9));
                    }
                    if tokio::time::Instant::now() >= deadline {
                        return Err("Apple Intelligence timed out. Try a shorter request.");
                    }
                }
            }
        }
    }
}
#[cfg(apple_intelligence)]
pub use bridge::generate;
#[cfg(not(apple_intelligence))]
pub async fn generate(_: &str) -> Result<String> {
    Err(message(1))
}

/// Bumped by `cancel_apple`; an in-flight generation whose captured value no
/// longer matches returns promptly instead of holding the AI file lock until
/// the model finishes. The detached Swift work still completes on its own
/// and its result is dropped by the closed oneshot.
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Code and Swift error name of the most recent failed request (diagnostics and tests only).
pub static LAST_ERROR: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

pub fn cancel_apple() {
    GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(apple_intelligence)]
pub use bridge::prewarm;
#[cfg(not(apple_intelligence))]
pub fn prewarm() {}

pub fn status() -> i32 {
    #[cfg(apple_intelligence)]
    unsafe {
        bridge::emayl_apple_status()
    }
    #[cfg(not(apple_intelligence))]
    {
        1
    }
}
fn message(code: i32) -> &'static str {
    match code {
        1 => {
            "Apple Intelligence requires a supported Mac, macOS 26 or later and a compatible build."
        }
        2 => "Turn on Apple Intelligence in System Settings → Apple Intelligence & Siri.",
        3 => "The on-device model isn’t ready yet. It may still be downloading. Try again later.",
        4 => {
            "Apple Intelligence couldn’t complete this request. Try again, or shorten the request."
        }
        5 => "This text is too long for Apple Intelligence. Include less text and try again.",
        6 => "Apple Intelligence declined this request. Try rephrasing it.",
        7 => "Apple Intelligence doesn’t support this language or region.",
        8 => "Apple Intelligence returned no text. Try again.",
        9 => "Cancelled.",
        10 => "Apple Intelligence is busy right now. Wait a moment and try again.",
        11 => "Apple Intelligence is still working on another request. Try again in a moment.",
        12 => "Apple Intelligence’s language assets aren’t available right now. Check System Settings → Apple Intelligence & Siri, then try again.",
        14 => "Apple Intelligence took too long to answer. Try again, or shorten the request.",
        13 => "Apple Intelligence chose not to answer this one. Try again, or write the reply yourself.",
        _ => "Apple Intelligence is unavailable right now. Try again later.",
    }
}

pub fn info(enabled: bool) -> Value {
    let code = status();
    json!({"enabled":enabled,"available":code==0,"canEnable":code==2,
           "message":if code==0 {"Ready on this Mac"} else {message(code)}})
}

const PREF_ERROR: &str = "Could not access the on-device AI preference. Check Settings → AI.";
pub fn selected(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(value) => Uuid::parse_str(&value)
            .map(|id| Some(format!("apple-{id}")))
            .map_err(|_| PREF_ERROR),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(PREF_ERROR),
    }
}
pub fn set(path: &Path, enabled: bool) -> Result<()> {
    if enabled {
        let code = status();
        if code != 0 {
            return Err(message(code));
        }
        let temp = path.with_extension("tmp");
        std::fs::write(&temp, Uuid::new_v4().to_string()).map_err(|_| PREF_ERROR)?;
        std::fs::rename(temp, path).map_err(|_| PREF_ERROR)?;
    } else if let Err(e) = std::fs::remove_file(path) {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(PREF_ERROR);
        }
    }
    Ok(())
}

pub async fn route(request: super::Request, active: String) -> Result<Value> {
    use super::Request;
    match request {
        Request::Status | Request::Retry => {
            Ok(json!({"id":active,"provider":"apple","model":"On device"}))
        }
        Request::Ask {
            id,
            instruction,
            context,
            session_id,
        } if id == active => {
            let input = super::ask_input_apple(&instruction, &context, &session_id)?.0;
            Ok(json!(generate(&input).await?))
        }
        _ => Err(CHANGED),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn local_selection_blocks_stale_cloud_requests() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("apple-ai");
        assert_eq!(selected(&file), Ok(None));
        std::fs::write(&file, "bad").unwrap();
        assert!(selected(&file).is_err());
        std::fs::write(&file, Uuid::new_v4().to_string()).unwrap();
        let active = selected(&file).unwrap().unwrap();
        assert_eq!(
            route(super::super::Request::Status, active.clone())
                .await
                .unwrap()["provider"],
            "apple"
        );
        let stale = super::super::Request::Ask {
            id: "cloud".into(),
            instruction: "test".into(),
            context: "".into(),
            session_id: Uuid::new_v4().to_string(),
        };
        assert_eq!(route(stale, active).await, Err(CHANGED));
        set(&file, false).unwrap();
        assert_eq!(selected(&file), Ok(None));
    }
    #[test]
    fn every_status_code_maps_to_a_distinct_message() {
        let messages: Vec<&str> = (0..=14).map(message).collect();
        for code in 1..=14 {
            assert_ne!(message(code), message(0), "code {code} fell through");
        }
        assert!(message(2).contains("Turn on Apple Intelligence"));
        assert!(message(3).contains("downloading"));
        assert!(message(4).contains("shorten the request"));
        assert!(message(5).contains("too long"));
        assert!(message(6).contains("declined"));
        assert!(message(7).contains("language"));
        assert!(message(8).contains("no text"));
        let mut distinct = messages.clone();
        distinct.sort();
        distinct.dedup();
        assert_eq!(distinct.len(), messages.len());
    }
    #[cfg(apple_intelligence)]
    #[tokio::test]
    #[ignore = "requires Apple Intelligence enabled on the host"]
    async fn local_model_smoke() {
        use std::time::Instant;
        assert_eq!(status(), 0);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("apple-ai");
        set(&path, true).unwrap();
        let id = selected(&path).unwrap().unwrap();
        let ask = |instruction: &'static str, context: String| {
            let id = id.clone();
            async move {
                let request = serde_json::from_value(json!({
                    "action":"ask", "sessionId":Uuid::new_v4().to_string(), "id":id,
                    "instruction":instruction, "context":context
                }))
                .unwrap();
                route(request, id).await
            }
        };
        let context = "Our meeting is on Friday at noon. Can you join?".to_string();
        let started = Instant::now();
        let first = ask(
            "What day is the meeting? Reply with the weekday only.",
            context.clone(),
        )
        .await
        .unwrap();
        eprintln!(
            "apple cold call: {:?} -> {}",
            started.elapsed(),
            first.as_str().unwrap_or_default()
        );
        assert!(
            first.as_str().unwrap().to_lowercase().contains("friday"),
            "{first}"
        );
        prewarm();
        let started = Instant::now();
        let warm = ask(
            "Draft a short email reply confirming I can attend. Include the weekday.",
            context,
        )
        .await
        .unwrap();
        eprintln!(
            "apple warm call: {:?} -> {}",
            started.elapsed(),
            warm.as_str().unwrap_or_default()
        );
        assert!(
            warm.as_str().unwrap().to_lowercase().contains("friday"),
            "{warm}"
        );
        let long_context = format!(
            "Subject: Long thread\n\n{} Our meeting is on Friday at noon. Can you join?",
            "Background detail with no decision. ".repeat(1_500)
        );
        let started = Instant::now();
        let long = ask(
            "What day is the meeting? Reply with the weekday only.",
            long_context,
        )
        .await
        .unwrap();
        eprintln!(
            "apple long-context call: {:?} -> {}",
            started.elapsed(),
            long.as_str().unwrap_or_default()
        );
        assert!(
            long.as_str().unwrap().to_lowercase().contains("friday"),
            "{long}"
        );
        set(&path, false).unwrap();
        assert_eq!(selected(&path), Ok(None));
    }

    /// Synthetic mail only. Runs the exact path "Draft reply" takes and prints the
    /// real model output or the real Swift error for several variants.
    #[cfg(apple_intelligence)]
    #[tokio::test]
    #[ignore = "requires Apple Intelligence enabled on the host"]
    async fn draft_reply_repro() {
        const REPLY: &str = "Write a concise, natural reply to the original email. Follow any notes in my draft. Omit greetings, placeholders and signatures.";
        const FR: &str = "Bonjour,\n\nLes Prix des logiciels du Nord de décembre 2026 sont connus. Venez découvrir les lauréats sur northernsoftware.example/prix-decembre-2026\n\nVous n’avez pas encore réclamé votre fiche gratuite? Cliquez ici : https://northernsoftware.example/fiche?utm_source=nl&utm_campaign=dec2026&id=88231\n\nCordialement,\n";
        const EN: &str = "Hello,\n\nThe December 2026 Northern Software Awards are out. Come and see the winners at northernsoftware.example/awards-december-2026\n\nHaven’t claimed your free listing yet? Click here: https://northernsoftware.example/listing?utm_source=nl&utm_campaign=dec2026&id=88231\n\nBest regards,\n";
        const SIGNATURE: &str = "\nJordan Lavoie\nPublisher, Northern Software Directory\n1 800 555 0100 | jordan@northernsoftware.example\n";
        const FOOTER_FR: &str = "\nCet envoi vous est adressé par Northern Software Directory, 100 rue Exemple, Montréal, QC H0H 0H0, Canada. Pour vous désabonner, cliquez ici : https://northernsoftware.example/unsubscribe?u=88231&t=abcdef0123456789\nSent with NightOwl Mail\nSee it the way it was sent (with animation and sound): https://nightowl.example/view/abcdef0123456789\n";
        const FOOTER_EN: &str = "\nThis message was sent by Northern Software Directory, 100 Example Street, Montreal, QC H0H 0H0, Canada. To unsubscribe, click here: https://northernsoftware.example/unsubscribe?u=88231&t=abcdef0123456789\nSent with NightOwl Mail\nSee it the way it was sent (with animation and sound): https://nightowl.example/view/abcdef0123456789\n";
        let subject = "Les Prix des logiciels du Nord de décembre 2026 / December 2026 Northern Software Awards";
        let variants: Vec<(&str, String)> = vec![
            (
                "bilingual+sig+footer",
                format!("{subject}\n\n{FR}\n{EN}{SIGNATURE}{FOOTER_FR}{FOOTER_EN}"),
            ),
            (
                "bilingual no footer",
                format!("{subject}\n\n{FR}\n{EN}{SIGNATURE}"),
            ),
            (
                "french only+footer",
                format!("{subject}\n\n{FR}{SIGNATURE}{FOOTER_FR}"),
            ),
            (
                "french only no footer",
                format!("{subject}\n\n{FR}{SIGNATURE}"),
            ),
            (
                "english only+footer",
                format!("{subject}\n\n{EN}{SIGNATURE}{FOOTER_EN}"),
            ),
            (
                "english only no footer",
                format!("{subject}\n\n{EN}{SIGNATURE}"),
            ),
        ];
        assert_eq!(status(), 0);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("apple-ai");
        set(&path, true).unwrap();
        let id = selected(&path).unwrap().unwrap();
        let instruction = std::env::var("REPRO_INSTRUCTION").unwrap_or_else(|_| REPLY.to_string());
        for (name, body) in variants {
            for attempt in 1..=3 {
                let request = serde_json::from_value(json!({
                    "action":"ask", "sessionId":Uuid::new_v4().to_string(), "id":id,
                    "instruction":instruction, "context":format!("Original email\n{body}")
                }))
                .unwrap();
                let started = std::time::Instant::now();
                match route(request, id.clone()).await {
                    Ok(v) => eprintln!(
                        "[{name} #{attempt}] OK {:?}\n{}\n",
                        started.elapsed(),
                        v.as_str().unwrap_or_default()
                    ),
                    Err(e) => eprintln!(
                        "[{name} #{attempt}] ERR {:?} {e} :: {}\n",
                        started.elapsed(),
                        LAST_ERROR.lock().unwrap()
                    ),
                }
            }
        }
        set(&path, false).unwrap();
    }

    /// Synthetic emails of five kinds through the real "Draft reply" path. Writes
    /// `[{name, text}]` to `$DRAFT_OUT`. Instruction comes from `$REPLY_INSTRUCTION`.
    #[tokio::test]
    #[cfg(apple_intelligence)]
    #[ignore = "uses the real on-device model"]
    async fn draft_styles() {
        let reply = std::env::var("REPLY_INSTRUCTION").expect("REPLY_INSTRUCTION");
        let out = std::env::var("DRAFT_OUT").expect("DRAFT_OUT");
        let cases = [
            ("newsletter", "Original email\nThe AI ops digest: who owns your models?\n\nThis week: why one model is rarely enough, how teams scale ad spend with several models, and why ownership and accountability matter when AI tools go into production. Read the full issue on our site. Unsubscribe any time."),
            ("colleague question", "Original email\nQuick question about the Q3 numbers\n\nHi, did the Q3 revenue figure in the board deck include the Lyon contract, or is that booked in Q4? I want to be sure before I present on Thursday. Thanks, Marie"),
            ("meeting request", "Original email\nCan we meet next week?\n\nHello, I would like to walk you through the new onboarding flow. Are you free Tuesday at 2pm or Wednesday morning? It should take about 30 minutes. Best, Dan Okafor"),
            ("bilingual French marketing", "Original email\nLes Prix des logiciels du Nord / Northern Software Awards\n\nBonjour,\n\nLes Prix des logiciels du Nord de décembre 2026 sont connus. Venez découvrir les lauréats sur northernsoftware.example/prix. Vous n’avez pas encore réclamé votre fiche gratuite ? Cliquez ici : https://northernsoftware.example/fiche?utm_source=nl&id=88231\n\nHello,\n\nThe December 2026 Northern Software Awards are out. Haven’t claimed your free listing yet?\n\nJordan Lavoie\nPublisher\n\nSent with NightOwl Mail. See it the way it was sent. Unsubscribe | 1 rue Exemple, Montréal"),
            ("customer complaint", "Original email\nOrder 55120 arrived broken\n\nI ordered the standing desk three weeks ago and it arrived with a cracked leg. I have written twice and nobody answered. I want a replacement or a refund this week. Priya Natarajan"),
        ];
        assert_eq!(status(), 0);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("apple-ai");
        set(&path, true).unwrap();
        let id = selected(&path).unwrap().unwrap();
        let mut results = vec![];
        for (name, context) in cases {
            let request = serde_json::from_value(json!({
                "action":"ask", "sessionId":Uuid::new_v4().to_string(), "id":id,
                "instruction":reply, "context":context
            }))
            .unwrap();
            let text = match route(request, id.clone()).await {
                Ok(v) => v.as_str().unwrap_or_default().to_string(),
                Err(e) => format!("ERROR {e} :: {}", LAST_ERROR.lock().unwrap()),
            };
            results.push(json!({"name":name,"text":text}));
        }
        std::fs::write(out, serde_json::to_string_pretty(&results).unwrap()).unwrap();
        set(&path, false).unwrap();
    }

    /// Bisects which part of a reply request trips the guardrail (synthetic text only).
    #[cfg(apple_intelligence)]
    #[tokio::test]
    #[ignore = "requires Apple Intelligence enabled on the host"]
    async fn guardrail_bisect() {
        let reply = std::env::var("REPRO_INSTRUCTION").unwrap_or_else(|_| "Write a concise, natural reply to the original email. Follow any notes in my draft. Omit greetings, placeholders and signatures.".into());
        let head = "Original email\nDecember 2026 Northern Software Awards\n\nHello,\n\nThe December 2026 Northern Software Awards are out. Come and see the winners on our website.\n";
        let claim = "\nHaven’t claimed your free listing yet? Click here: https://northernsoftware.example/listing?utm_source=nl&utm_campaign=dec2026&id=88231\n";
        let claim_plain = "\nHaven’t claimed your free listing yet? Visit our website.\n";
        let sig = "\nBest regards,\nJordan Lavoie\nPublisher, Northern Software Directory\n1 800 555 0100 | jordan@northernsoftware.example\n";
        let sig_plain = "\nBest regards,\nJordan Lavoie\nPublisher, Northern Software Directory\n";
        let cases: Vec<(&str, String, String)> = vec![
            ("head", reply.clone(), head.into()),
            ("head+claim(url)", reply.clone(), format!("{head}{claim}")),
            ("head+claim(plain)", reply.clone(), format!("{head}{claim_plain}")),
            ("head+sig(phone,email)", reply.clone(), format!("{head}{sig}")),
            ("head+sig(plain)", reply.clone(), format!("{head}{sig_plain}")),
            ("head+claim(plain)+sig(plain)", reply.clone(), format!("{head}{claim_plain}{sig_plain}")),
            ("slash subject", reply.clone(), "Original email\nLes Prix / December 2026 Awards\n\nHello, winners are out.".into()),
            ("free listing question", reply.clone(), "Original email\nAwards\n\nHaven’t claimed your free listing yet? Visit our website.".into()),
        ];
        assert_eq!(status(), 0);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("apple-ai");
        set(&path, true).unwrap();
        let id = selected(&path).unwrap().unwrap();
        for (name, instruction, context) in cases {
            let request = serde_json::from_value(json!({
                "action":"ask", "sessionId":Uuid::new_v4().to_string(), "id":id,
                "instruction":instruction, "context":context
            }))
            .unwrap();
            match route(request, id.clone()).await {
                Ok(v) => eprintln!("[{name}] OK {}\n", v.as_str().unwrap_or_default()),
                Err(_) => eprintln!("[{name}] ERR {}\n", LAST_ERROR.lock().unwrap()),
            }
        }
        set(&path, false).unwrap();
    }
}
