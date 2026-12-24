//! IMAP folder mapping -- direct port of upstream folders.ts.
//!
//! Each system label (INBOX, SENT, DRAFT, SPAM, TRASH, ARCHIVE) maps to at
//! most one IMAP folder, chosen by: (1) literal INBOX, (2) SPECIAL-USE
//! attributes (RFC 6154), (3) multi-language name hints restricted to
//! top-level (or directly-under-INBOX) folders. Every other selectable
//! folder becomes a user label with id F_<base64url(path)>.

use base64::Engine as _;
use std::collections::HashMap;

/// System folder labels, in fixed sync-priority order (upstream
/// SYSTEM_FOLDER_LABELS).
pub const SYSTEM_FOLDER_LABELS: [SystemFolderLabel; 6] = [
    SystemFolderLabel::Inbox,
    SystemFolderLabel::Sent,
    SystemFolderLabel::Draft,
    SystemFolderLabel::Spam,
    SystemFolderLabel::Trash,
    SystemFolderLabel::Archive,
];

/// One of the six system folder labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SystemFolderLabel {
    /// INBOX system folder.
    Inbox,
    /// SENT system folder.
    Sent,
    /// DRAFT system folder.
    Draft,
    /// SPAM system folder.
    Spam,
    /// TRASH system folder.
    Trash,
    /// ARCHIVE system folder.
    Archive,
}

impl SystemFolderLabel {
    /// The upstream label id string (for example "INBOX").
    pub fn as_str(&self) -> &'static str {
        match self {
            SystemFolderLabel::Inbox => "INBOX",
            SystemFolderLabel::Sent => "SENT",
            SystemFolderLabel::Draft => "DRAFT",
            SystemFolderLabel::Spam => "SPAM",
            SystemFolderLabel::Trash => "TRASH",
            SystemFolderLabel::Archive => "ARCHIVE",
        }
    }

    /// Fixed sync rank (0 = highest priority), matching folderSyncOrder.
    pub fn rank(&self) -> usize {
        match self {
            SystemFolderLabel::Inbox => 0,
            SystemFolderLabel::Sent => 1,
            SystemFolderLabel::Draft => 2,
            SystemFolderLabel::Spam => 3,
            SystemFolderLabel::Trash => 4,
            SystemFolderLabel::Archive => 5,
        }
    }
}

/// One LIST entry as returned by the IMAP transport (path on the wire is
/// kept verbatim; decoding modified UTF-7 is the transport's job).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListEntry {
    /// Mailbox path as shown by LIST.
    pub path: String,
    /// Hierarchy delimiter, or None for a flat namespace.
    pub delimiter: Option<String>,
    /// LIST attribute flags (for example \HasNoChildren, \Sent).
    pub flags: Vec<String>,
}

/// A folder after system-label mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappedFolder {
    /// Mailbox path (usable verbatim in IMAP commands).
    pub path: String,
    /// Hierarchy delimiter, if any.
    pub delimiter: Option<String>,
    /// Label id: the system label, or F_<base64url(path)> for user folders.
    pub label_id: String,
    /// Display name with "/" as hierarchy separator (INBOX. prefix dropped).
    pub display_name: String,
    /// System label this folder was assigned to, if any.
    pub system: Option<SystemFolderLabel>,
    /// True for folders we never sync (NoSelect/Nonexistent/virtual views).
    pub skip: bool,
}

/// SPECIAL-USE mapping. \All, \Flagged and \Important are virtual views
/// ("skip"); the rest map to system labels.
fn special_use(flag_upper: &str) -> Option<Option<SystemFolderLabel>> {
    match flag_upper {
        "\\SENT" => Some(Some(SystemFolderLabel::Sent)),
        "\\DRAFTS" => Some(Some(SystemFolderLabel::Draft)),
        "\\JUNK" => Some(Some(SystemFolderLabel::Spam)),
        "\\TRASH" => Some(Some(SystemFolderLabel::Trash)),
        "\\ARCHIVE" => Some(Some(SystemFolderLabel::Archive)),
        "\\ALL" | "\\FLAGGED" | "\\IMPORTANT" => Some(None),
        _ => None,
    }
}

/// Multi-language name hints, verbatim from upstream folders.ts.
fn name_hints(label: SystemFolderLabel) -> &'static [&'static str] {
    match label {
        SystemFolderLabel::Inbox => &["inbox"],
        SystemFolderLabel::Sent => &[
            "sent",
            "sent items",
            "sent mail",
            "sent messages",
            "sent-mail",
            "gesendet",
            "gesendete elemente",
            "gesendete objekte",
            "envoyés",
            "éléments envoyés",
            "enviados",
            "elementos enviados",
            "posta inviata",
            "inviata",
            "verzonden",
            "verzonden items",
            "skickat",
            "отправленные",
        ],
        SystemFolderLabel::Draft => &[
            "drafts",
            "draft",
            "entwürfe",
            "brouillons",
            "borradores",
            "bozze",
            "concepten",
            "черновики",
        ],
        SystemFolderLabel::Spam => &[
            "junk",
            "spam",
            "junk e-mail",
            "junk email",
            "junk mail",
            "bulk mail",
            "spamverdacht",
            "courrier indésirable",
            "спам",
        ],
        SystemFolderLabel::Trash => &[
            "trash",
            "deleted",
            "deleted items",
            "deleted messages",
            "bin",
            "papierkorb",
            "gelöschte elemente",
            "corbeille",
            "éléments supprimés",
            "papelera",
            "cestino",
            "prullenbak",
            "корзина",
        ],
        SystemFolderLabel::Archive => &[
            "archive",
            "archives",
            "archiv",
            "archivio",
            "archivo",
            "archief",
            "архив",
        ],
    }
}

/// URL-safe base64 without padding (upstream toBase64Url).
pub fn to_base64url(value: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value.as_bytes())
}

/// Inverse of to_base64url (upstream fromBase64Url). Accepts unpadded input.
pub fn from_base64url(value: &str) -> Result<String, base64::DecodeError> {
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(value)?;
    Ok(String::from_utf8(bytes)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned()))
}

/// Prefix for user-folder label ids.
pub const USER_LABEL_PREFIX: &str = "F_";

/// URL-safe label id for a user folder.
pub fn folder_label_id(path: &str) -> String {
    format!("{USER_LABEL_PREFIX}{}", to_base64url(path))
}

/// Mailbox path encoded in a user-folder label id, if any.
pub fn folder_path_from_label_id(label_id: &str) -> Option<String> {
    let rest = label_id.strip_prefix(USER_LABEL_PREFIX)?;
    from_base64url(rest).ok()
}

fn leaf_name(entry: &ListEntry) -> &str {
    match &entry.delimiter {
        Some(delim) if !delim.is_empty() => entry
            .path
            .split(delim.as_str())
            .last()
            .unwrap_or(entry.path.as_str()),
        _ => entry.path.as_str(),
    }
}

fn display_name(entry: &ListEntry) -> String {
    // Dovecot/Courier nest everything under INBOX ("INBOX.Work"); drop that
    // prefix for display, then join hierarchy levels with "/".
    let mut path = entry.path.as_str();
    if let Some(delim) = &entry.delimiter {
        if !delim.is_empty() {
            if let Some(rest) = strip_inbox_prefix(path, delim) {
                path = rest;
            }
        }
        return path.split(delim.as_str()).collect::<Vec<_>>().join("/");
    }
    path.to_string()
}

/// Returns the remainder of `path` after a case-insensitive
/// "INBOX<delim>" prefix, when present and something follows it.
/// Boundary-safe: folder names are arbitrary UTF-8, and byte-slicing a
/// name like "1月の請求" at a fixed offset would panic (panic=abort in
/// release, so one folder name would crash the app).
fn strip_inbox_prefix<'a>(path: &'a str, delim: &str) -> Option<&'a str> {
    let prefix_len = "INBOX".len() + delim.len();
    if path.len() <= prefix_len {
        return None;
    }
    let head = path.get(..prefix_len)?;
    if head.eq_ignore_ascii_case(&format!("INBOX{delim}")) {
        path.get(prefix_len..)
    } else {
        None
    }
}

/// Maps LIST entries to labelled folders (upstream mapFolders, 3 passes).
pub fn map_folders(entries: &[ListEntry]) -> Vec<MappedFolder> {
    let flags_of = |entry: &ListEntry| -> Vec<String> {
        entry.flags.iter().map(|f| f.to_uppercase()).collect()
    };

    let mut assigned: HashMap<SystemFolderLabel, String> = HashMap::new();

    // Pass 1: INBOX is always the literal (case-insensitive) INBOX.
    for entry in entries {
        if entry.path.eq_ignore_ascii_case("INBOX") {
            assigned.insert(SystemFolderLabel::Inbox, entry.path.clone());
        }
    }
    // Pass 2: SPECIAL-USE attributes.
    for entry in entries {
        for flag in flags_of(entry) {
            if let Some(Some(label)) = special_use(&flag) {
                assigned.entry(label).or_insert_with(|| entry.path.clone());
            }
        }
    }
    // Pass 3: name heuristics, top-level (or directly under INBOX) only.
    // Depth = number of hierarchy components. Under INBOX.* the allowed
    // depth is 2 ("INBOX.Work" counts as 2); elsewhere depth must be 1.
    for label in SYSTEM_FOLDER_LABELS {
        if assigned.contains_key(&label) {
            continue;
        }
        let hints = name_hints(label);
        let found = entries.iter().find(|entry| {
            let flags = flags_of(entry);
            if flags
                .iter()
                .any(|f| f == "\\NOSELECT" || f == "\\NONEXISTENT")
            {
                return false;
            }
            if assigned.values().any(|p| p == &entry.path) {
                return false;
            }
            let (depth, under_inbox) = match &entry.delimiter {
                Some(delim) if !delim.is_empty() => {
                    let depth = entry.path.split(delim.as_str()).count();
                    let under = strip_inbox_prefix(&entry.path, delim).is_some();
                    (depth, under)
                }
                _ => (1, false),
            };
            if depth > if under_inbox { 2 } else { 1 } {
                return false;
            }
            let leaf = leaf_name(entry).to_lowercase();
            hints.iter().any(|hint| *hint == leaf)
        });
        if let Some(entry) = found {
            assigned.insert(label, entry.path.clone());
        }
    }

    let system_by_path: HashMap<&str, SystemFolderLabel> = assigned
        .iter()
        .map(|(label, path)| (path.as_str(), *label))
        .collect();

    entries
        .iter()
        .map(|entry| {
            let flags = flags_of(entry);
            let system = system_by_path.get(entry.path.as_str()).copied();
            let skip = flags
                .iter()
                .any(|f| f == "\\NOSELECT" || f == "\\NONEXISTENT")
                || (system.is_none() && flags.iter().any(|flag| special_use(flag) == Some(None)));
            MappedFolder {
                label_id: system
                    .map(|s| s.as_str().to_string())
                    .unwrap_or_else(|| folder_label_id(&entry.path)),
                display_name: system
                    .map(|s| s.as_str().to_string())
                    .unwrap_or_else(|| display_name(entry)),
                path: entry.path.clone(),
                delimiter: entry.delimiter.clone(),
                system,
                skip,
            }
        })
        .collect()
}

/// Fixed sync priority: system folders first (INBOX, SENT, DRAFT, SPAM,
/// TRASH, ARCHIVE), then user folders by path. Skipped folders excluded.
/// (Upstream sorts paths with localeCompare; byte order is used here --
/// the relative order of distinct paths can differ only for names whose
/// locale collation disagrees with codepoint order.)
pub fn folder_sync_order(folders: &[MappedFolder]) -> Vec<MappedFolder> {
    let rank = |folder: &MappedFolder| match folder.system {
        Some(label) => label.rank(),
        None => SYSTEM_FOLDER_LABELS.len(),
    };
    let mut ordered: Vec<MappedFolder> = folders.iter().filter(|f| !f.skip).cloned().collect();
    ordered.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.path.cmp(&b.path)));
    ordered
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, delim: Option<&str>, flags: &[&str]) -> ListEntry {
        ListEntry {
            path: path.to_string(),
            delimiter: delim.map(str::to_string),
            flags: flags.iter().map(|f| f.to_string()).collect(),
        }
    }

    #[test]
    fn system_labels_by_special_use_and_names() {
        let mapped = map_folders(&[
            entry("INBOX", Some("."), &[]),
            entry("Sent", Some("."), &["\\HasNoChildren", "\\Sent"]),
            entry("Drafts", Some("."), &["\\Drafts"]),
            entry("Junk", Some("."), &["\\Junk"]),
            entry("Trash", Some("."), &["\\Trash"]),
            entry("Archive", Some("."), &["\\Archive"]),
            entry("Work", Some("."), &["\\HasNoChildren"]),
        ]);
        let by_path: HashMap<&str, &MappedFolder> =
            mapped.iter().map(|f| (f.path.as_str(), f)).collect();
        assert_eq!(by_path["INBOX"].system, Some(SystemFolderLabel::Inbox));
        assert_eq!(by_path["INBOX"].label_id, "INBOX");
        assert_eq!(by_path["Sent"].system, Some(SystemFolderLabel::Sent));
        assert_eq!(by_path["Drafts"].system, Some(SystemFolderLabel::Draft));
        assert_eq!(by_path["Junk"].system, Some(SystemFolderLabel::Spam));
        assert_eq!(by_path["Trash"].system, Some(SystemFolderLabel::Trash));
        assert_eq!(by_path["Archive"].system, Some(SystemFolderLabel::Archive));
        assert_eq!(by_path["Work"].system, None);
        assert!(by_path["Work"].label_id.starts_with("F_"));
        assert_eq!(
            folder_path_from_label_id(&by_path["Work"].label_id),
            Some("Work".to_string())
        );
        assert!(!by_path["Work"].skip);
    }

    #[test]
    fn special_use_beats_name_hints() {
        // "Sent" by name, but \Archive wins for that folder; name hints then
        // look elsewhere for SENT (none here).
        let mapped = map_folders(&[
            entry("INBOX", Some("/"), &[]),
            entry("Sent", Some("/"), &["\\Archive"]),
        ]);
        let sent = mapped
            .iter()
            .find(|f| f.path == "Sent")
            .expect("sent entry");
        assert_eq!(sent.system, Some(SystemFolderLabel::Archive));
    }

    #[test]
    fn name_hints_and_depth_rules() {
        // Top-level German hint matches SENT; nested non-INBOX does not.
        let mapped = map_folders(&[
            entry("INBOX", Some("/"), &[]),
            entry("Gesendet", Some("/"), &[]),
            entry("Deep/Nested/Sent", Some("/"), &[]),
        ]);
        let by_path: HashMap<&str, &MappedFolder> =
            mapped.iter().map(|f| (f.path.as_str(), f)).collect();
        assert_eq!(by_path["Gesendet"].system, Some(SystemFolderLabel::Sent));
        assert_eq!(by_path["Deep/Nested/Sent"].system, None);
    }

    #[test]
    fn dovecot_inbox_nesting_display_and_depth2() {
        // INBOX.Trash (depth 2 under INBOX.) is eligible for TRASH by hint;
        // INBOX.Work stays a user folder displayed as "Work".
        let mapped = map_folders(&[
            entry("INBOX", Some("."), &[]),
            entry("INBOX.Trash", Some("."), &[]),
            entry("INBOX.Work", Some("."), &[]),
            entry("INBOX.Work.Projects", Some("."), &[]),
        ]);
        let by_path: HashMap<&str, &MappedFolder> =
            mapped.iter().map(|f| (f.path.as_str(), f)).collect();
        assert_eq!(
            by_path["INBOX.Trash"].system,
            Some(SystemFolderLabel::Trash)
        );
        assert_eq!(by_path["INBOX.Work"].display_name, "Work");
        assert_eq!(by_path["INBOX.Work.Projects"].display_name, "Work/Projects");
        assert_eq!(by_path["INBOX.Work"].system, None);
    }

    #[test]
    fn skip_noselect_nonexistent_and_virtual_special_use() {
        let mapped = map_folders(&[
            entry("INBOX", Some("/"), &[]),
            entry("Parent", Some("/"), &["\\NoSelect"]),
            entry("All Mail", Some("/"), &["\\All"]),
            entry("Flagged", Some("/"), &["\\Flagged"]),
            entry("Ghost", Some("/"), &["\\Nonexistent"]),
        ]);
        let by_path: HashMap<&str, &MappedFolder> =
            mapped.iter().map(|f| (f.path.as_str(), f)).collect();
        assert!(by_path["Parent"].skip);
        assert!(by_path["All Mail"].skip);
        assert!(by_path["Flagged"].skip);
        assert!(by_path["Ghost"].skip);
        assert!(!by_path["INBOX"].skip);
        let order = folder_sync_order(&mapped);
        assert_eq!(order.len(), 1);
        assert_eq!(order[0].path, "INBOX");
    }

    #[test]
    fn sync_order_system_rank_then_alpha() {
        let mapped = map_folders(&[
            entry("Zeta", Some("/"), &[]),
            entry("INBOX", Some("/"), &[]),
            entry("Alpha", Some("/"), &[]),
            entry("Sent Items", Some("/"), &[]),
        ]);
        let order = folder_sync_order(&mapped);
        let paths: Vec<&str> = order.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec!["INBOX", "Sent Items", "Alpha", "Zeta"]);
    }

    #[test]
    fn base64url_round_trip_unicode() {
        for value in ["INBOX", "Entwürfe", "A&B/C.D", "日本語"] {
            let encoded = to_base64url(value);
            assert!(!encoded.contains('+') && !encoded.contains('/') && !encoded.contains('='));
            assert_eq!(from_base64url(&encoded).expect("decode"), value);
        }
        assert_eq!(folder_path_from_label_id("INBOX"), None);
        assert_eq!(folder_path_from_label_id("F_"), Some(String::new()));
    }
}
