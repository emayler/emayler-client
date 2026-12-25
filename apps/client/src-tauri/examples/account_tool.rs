//! Engine-path account management for the local OpenMayl app instance.
//! Uses the exact same crates + storage/keychain the app uses.
//!
//! Run:
//!   cargo run --example account_tool -- list
//!   cargo run --example account_tool -- remove <email>
//!   cargo run --example account_tool -- add <email> <password> [--name NAME]
//!   cargo run --example account_tool -- test <email>

use std::collections::HashMap;

use mail_security::secrets::{KeychainStore, Secret, SecretStore};
use mail_storage::{AccountRecord, ImapSettings, Storage};

fn db_path() -> std::path::PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    let base = format!("{home}/Library/Application Support/com.emayler.emayl");
    let dir = std::path::PathBuf::from(base).join("emayl");
    let _ = std::fs::create_dir_all(&dir);
    dir.join("emayl.db")
}

fn unique_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{nanos:x}")
}

fn print_accounts(storage: &Storage) {
    match storage.list_accounts() {
        Ok(accounts) => {
            if accounts.is_empty() {
                println!("(no accounts)");
            }
            for a in accounts {
                let settings = storage
                    .get_imap_settings(&a.id)
                    .ok()
                    .flatten()
                    .map(|s| format!("{}:{}/{}", s.imap_host, s.imap_port, s.imap_security))
                    .unwrap_or_else(|| "(no imap settings)".into());
                println!(
                    "{} | {} | {} | default={} | {}",
                    a.id, a.email, a.provider_id, a.is_default, settings
                );
            }
        }
        Err(e) => eprintln!("list failed: {e}"),
    }
}

fn remove(storage: &Storage, keychain: &KeychainStore, email: &str) {
    let accounts = match storage.list_accounts() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("list failed: {e}");
            std::process::exit(1);
        }
    };
    let mut removed = 0;
    for a in accounts.iter().filter(|a| a.email == email) {
        let _ = keychain.delete(&a.id);
        match storage.delete_account(&a.id) {
            Ok(_) => {
                println!("removed account {} ({}) + keychain entry", a.email, a.id);
                removed += 1;
            }
            Err(e) => eprintln!("delete {} failed: {e}", a.id),
        }
    }
    if removed == 0 {
        println!("no account matched {email}");
    }
}

fn storage_clone_at(path: std::path::PathBuf) -> Storage {
    // The SyncManager consumes an Arc<Storage>; open a second handle to the
    // same file (WAL) rather than refactoring Storage to be shareable here.
    Storage::open(path).expect("reopen db")
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(String::as_str).unwrap_or("list");
    let storage = match Storage::open(db_path()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("db open failed: {e}");
            std::process::exit(1);
        }
    };
    let keychain = KeychainStore::new();

    match cmd {
        "list" => print_accounts(&storage),
        "remove" => {
            let email = args.get(2).cloned().unwrap_or_default();
            remove(&storage, &keychain, &email);
            print_accounts(&storage);
        }
        "add" => {
            let email = args.get(2).cloned().unwrap_or_default();
            let password = args.get(3).cloned().unwrap_or_default();
            if email.is_empty() || password.is_empty() {
                eprintln!("usage: add <email> <password> [--name NAME]");
                std::process::exit(1);
            }
            let mut opts: HashMap<String, String> = HashMap::new();
            let mut i = 4;
            while i + 1 < args.len() {
                opts.insert(args[i].trim_start_matches('-').into(), args[i + 1].clone());
                i += 2;
            }
            let email = email.trim().to_lowercase();
            let existing = storage
                .list_accounts()
                .ok()
                .and_then(|a| a.into_iter().find(|x| x.email == email).map(|x| x.id))
                .unwrap_or_else(unique_id);
            let is_first = storage
                .list_accounts()
                .map(|a| a.is_empty())
                .unwrap_or(true);
            storage
                .upsert_account(&AccountRecord {
                    id: existing.clone(),
                    email: email.clone(),
                    name: opts.get("name").cloned(),
                    provider_id: "imap".into(),
                    status: "active".into(),
                    is_default: is_first,
                    created_at: String::new(),
                    updated_at: String::new(),
                })
                .expect("upsert account");
            let imap_host = opts
                .get("imap-host")
                .cloned()
                .unwrap_or_else(|| "imap.emayler.com".into());
            let smtp_host = opts
                .get("smtp-host")
                .cloned()
                .unwrap_or_else(|| "smtp.emayler.com".into());
            let imap_port: u16 = opts
                .get("imap-port")
                .and_then(|p| p.parse().ok())
                .unwrap_or(993);
            let smtp_port: u16 = opts
                .get("smtp-port")
                .and_then(|p| p.parse().ok())
                .unwrap_or(465);
            storage
                .upsert_imap_settings(&ImapSettings {
                    account_id: existing.clone(),
                    imap_host,
                    imap_port,
                    imap_security: "tls".into(),
                    imap_username: email.clone(),
                    smtp_host,
                    smtp_port,
                    smtp_security: "tls".into(),
                    smtp_username: email.clone(),
                    auth_method: "password".into(),
                    server_saves_sent: false,
                })
                .expect("upsert imap settings");
            keychain
                .put(&existing, &Secret::Password(password))
                .expect("keychain put");
            println!("account {email} ready (id {existing}); secret in keychain");
            print_accounts(&storage);
        }
        "test" => {
            let email = args.get(2).cloned().unwrap_or_default().to_lowercase();
            let account = storage
                .list_accounts()
                .ok()
                .and_then(|a| a.into_iter().find(|x| x.email == email))
                .unwrap_or_else(|| {
                    eprintln!("no such account: {email}");
                    std::process::exit(1);
                });
            // Dev-only bypass: PROBE_PASS overrides the keychain read, to test
            // the network path without fighting keychain ACL prompts during
            // development. The product always reads the keychain.
            let settings = storage
                .get_imap_settings(&account.id)
                .ok()
                .flatten()
                .expect("imap settings");
            let secret = match std::env::var("PROBE_PASS") {
                Ok(p) if !p.is_empty() => Secret::Password(p),
                _ => keychain
                    .get(&account.id)
                    .expect("keychain get")
                    .expect("secret present"),
            };
            let auth = mail_sync::manager::secret_to_auth(&secret, &settings)
                .await
                .expect("resolve credential");
            println!(
                "connecting as {} ({}) host {}:{} ...",
                account.email, account.id, settings.imap_host, settings.imap_port
            );
            match mail_sync::manager::TransportFactory::connect(
                &mail_sync::manager::ImapTransportFactory,
                &settings,
                &auth,
            )
            .await
            {
                Ok(mut transport) => {
                    match transport.list_folders().await {
                        Ok(folders) => {
                            println!("LIST ok ({} folders):", folders.len());
                            for f in folders.iter().take(20) {
                                println!("  {} flags={:?}", f.path, f.flags);
                            }
                        }
                        Err(e) => eprintln!("LIST failed: {e}"),
                    }
                    match transport
                        .status("INBOX", &["UIDNEXT", "UIDVALIDITY", "MESSAGES"])
                        .await
                    {
                        Ok(s) => println!("INBOX status: {s:?}"),
                        Err(e) => eprintln!("STATUS failed: {e}"),
                    }
                }
                Err(e) => {
                    eprintln!("CONNECT failed: {e}");
                    std::process::exit(2);
                }
            }
        }
        "sync" => {
            // Runs the engine's own SyncManager over the app's real DB.
            // account_tool created the keychain entry, so its read is
            // prompt-free (creator trust) — this unblocks engine verification
            // while the app binary's fresh signature still prompts.
            let email = args.get(2).cloned().unwrap_or_default().to_lowercase();
            let account = storage
                .list_accounts()
                .ok()
                .and_then(|a| a.into_iter().find(|x| x.email == email))
                .unwrap_or_else(|| {
                    eprintln!("no such account: {email}");
                    std::process::exit(1);
                });
            // Dev-only secret source: PROBE_PASS primes a MemoryStore, bypassing
            // the keychain (rebuilt dev binaries re-prompt per signature).
            let secrets: std::sync::Arc<dyn mail_security::secrets::SecretStore> =
                match std::env::var("PROBE_PASS") {
                    Ok(pw) if !pw.is_empty() => {
                        let mem = std::sync::Arc::new(mail_security::secrets::MemoryStore::new());
                        mem.put(&account.id, &Secret::Password(pw))
                            .expect("memory put");
                        mem
                    }
                    _ => std::sync::Arc::new(KeychainStore::new()),
                };
            let sync = std::sync::Arc::new(mail_sync::SyncManager::new(
                std::sync::Arc::new(storage_clone_at(db_path())),
                std::sync::Arc::new(mail_sync::NoopEvents),
                secrets,
            ));
            sync.add_account(&account.id);
            // main is already #[tokio::main]: await directly (a nested
            // Runtime::new().block_on() panics inside a running runtime).
            let mut total = 0u32;
            for pass in 0..10 {
                match sync.sync_now(&account.id).await {
                    Ok(run) => {
                        println!(
                            "pass {pass}: fetched={} complete={}",
                            run.fetched, run.complete
                        );
                        total += run.fetched;
                        if run.complete && pass > 0 {
                            break;
                        }
                    }
                    Err(e) => {
                        eprintln!("sync error: {e}");
                        std::process::exit(3);
                    }
                }
            }
            println!("total fetched: {total}");
            let db = storage_clone_at(db_path());
            println!(
                "mailboxes: {}",
                db.list_mailboxes(&account.id).map(|m| m.len()).unwrap_or(0)
            );
            println!("messages:  {}", db.count_messages(&account.id).unwrap_or(0));
        }
        "outbox" => {
            // Runs the engine's OutboxWorker over the app's real outbox queue
            // (shared DB). The app enqueues on send; whichever process holds
            // readable credentials delivers — that's the offline-outbox design.
            let secrets: std::sync::Arc<dyn mail_security::secrets::SecretStore> =
                match std::env::var("PROBE_PASS") {
                    Ok(pw) if !pw.is_empty() => {
                        let accounts = storage.list_accounts().expect("accounts");
                        let mem = std::sync::Arc::new(mail_security::secrets::MemoryStore::new());
                        for a in accounts {
                            mem.put(&a.id, &Secret::Password(pw.clone()))
                                .expect("memory put");
                        }
                        mem
                    }
                    _ => std::sync::Arc::new(KeychainStore::new()),
                };
            let storage = std::sync::Arc::new(storage_clone_at(db_path()));
            let worker = std::sync::Arc::new(mail_sync::OutboxWorker::new(
                storage.clone(),
                secrets,
                std::sync::Arc::new(mail_sync::NoopEvents),
                std::sync::Arc::new(mail_sync::ProtocolMessageSender::new()),
            ));
            let mut processed = 0u32;
            for _ in 0..40 {
                match worker.tick().await {
                    Ok(true) => processed += 1,
                    Ok(false) => break,
                    Err(e) => {
                        eprintln!("outbox error: {e}");
                        break;
                    }
                }
            }
            println!("outbox entries processed: {processed}");
            let db = storage_clone_at(db_path());
            for e in db.list_outbox(None).unwrap_or_default().iter().take(5) {
                println!("  entry {} state={} attempts={}", e.id, e.state, e.attempts);
            }
        }
        other => eprintln!("unknown command: {other}"),
    }
}
