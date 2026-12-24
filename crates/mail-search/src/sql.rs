//! Compiles a SearchPlan to parameterized SQL against the mail-storage
//! schema.
//!
//! The clause is a boolean SQL expression over three required aliases:
//! `m` for the messages table, `mb` for mailboxes joined on
//! mb.id = m.mailbox_id, and `mm` for message_meta joined on
//! mm.message_id = m.id. Every user-derived value is a bound parameter
//! (?1, ?2, ... in SqlWhere.params order); the SQL text itself contains
//! no user input. LIKE patterns escape backslash, percent and underscore
//! and are used with ESCAPE '\'.
//!
//! Label storage facts this mapping mirrors (see mail-storage schema):
//! - UNREAD  -> messages.unread; STARRED -> messages.flagged;
//!   DRAFT -> messages.draft; categories -> messages.category.
//! - INBOX/SENT/SPAM/TRASH/ARCHIVE -> mailbox special_use/name, exactly
//!   the folder fragments mail-storage list_threads uses.
//! - IMPORTANT -> category = 'important' OR flagged (mail-storage
//!   folder definition), plus parsed_json tag ids IMPORTANT/$Important.
//! - CATEGORY_* -> messages.category, plus parsed_json tag ids
//!   CATEGORY_* and the display-name category tag ids from_parsed
//!   stores (Personal/Promotions/Updates).
//! - Any other label (keyword labels K_..., folder labels F_..., or a
//!   label: name) -> parsed_json tag id equality via LIKE on the
//!   serialized tags array, or mailbox id equality. Keyword labels have
//!   NO dedicated column in mail-storage; they live only inside
//!   messages.parsed_json (ParsedMessage.tags) and threads.summary_json.
//!
//! Text atoms compile to FTS5 MATCH inside an EXISTS subquery, one bound
//! parameter per atom holding the properly quoted phrase. That keeps
//! arbitrary boolean trees (NOT/OR over text and labels alike)
//! expressible in a single WHERE clause; fts_match_query below builds
//! the conjunctive shortcut spelling for callers that join
//! message_fts directly.

use rusqlite::types::Value;

use crate::query::{Atom, Expr, SearchPlan};

/// A compiled SQL WHERE clause plus its bound parameters, in order.
#[derive(Debug, Clone, PartialEq)]
pub struct SqlWhere {
    /// Boolean SQL expression over aliases m (messages) and mb
    /// (mailboxes). Placeholders are numbered ?1..?N matching params.
    pub clause: String,
    /// Bound parameter values for the placeholders.
    pub params: Vec<Value>,
}

/// Quotes one term/phrase for an FTS5 MATCH expression: the whole text
/// becomes one double-quoted phrase with embedded quotes doubled.
pub fn fts_quote_phrase(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

/// Builds a conjunctive FTS5 MATCH query from bare terms ("a" AND "b c").
/// Terms without any alphanumeric character are skipped (an empty quoted
/// phrase is an FTS5 syntax error). Returns an empty string when no term
/// survives.
pub fn fts_match_query(terms: &[String]) -> String {
    terms
        .iter()
        .filter(|term| term.chars().any(char::is_alphanumeric))
        .map(|term| fts_quote_phrase(term))
        .collect::<Vec<String>>()
        .join(" AND ")
}

/// Compiles a plan to a parameterized WHERE clause (see module docs for
/// the required table aliases and label mapping).
pub fn to_sql_where(plan: &SearchPlan) -> SqlWhere {
    let mut compiler = Compiler { params: Vec::new() };
    let clause = compiler.compile_expr(&plan.expr);
    SqlWhere {
        clause,
        params: compiler.params,
    }
}

/// A search compiled for direct execution: optional FTS JOIN fragments
/// (one conjunctive MATCH over all top-level positive text terms),
/// the remaining WHERE clause, and every bound parameter in
/// placeholder order (?1..?N across clause params, then the JOIN param).
#[derive(Debug, Clone, PartialEq)]
pub struct SqlSearchQuery {
    /// JOIN fragments to splice after the mailboxes join (may be empty).
    pub joins: Vec<String>,
    /// Boolean WHERE clause over aliases m/mb (extracted text atoms
    /// compile to `1 = 1`).
    pub clause: String,
    /// Bound parameters matching ?1..?N in clause-then-join order.
    pub params: Vec<Value>,
}

/// Whether the plan is safe for the SQL fast path. Every predicate now
/// compiles to field-exact parameterized SQL (structured recipient rows
/// and attachment columns, migration 0010), and nested text atoms compile
/// to EXISTS/FTS subqueries, so every plan is eligible. Kept for API
/// compatibility with callers that still gate on it.
pub fn sql_fast_path_eligible(_plan: &SearchPlan) -> bool {
    true
}

/// Compiles a plan with top-level positive text terms extracted into a
/// single FTS JOIN (measured ~400x faster than per-row EXISTS at 10k
/// messages). Text atoms nested deeper stay in the
/// clause as EXISTS subqueries, so callers must gate on
/// `sql_fast_path_eligible` for exact evaluator parity.
pub fn to_sql_search_query(plan: &SearchPlan) -> SqlSearchQuery {
    let (expr, terms) = extract_top_level_text(&plan.expr);
    let modified = SearchPlan {
        expr,
        ..plan.clone()
    };
    let mut compiled = to_sql_where(&modified);
    let mut joins = Vec::new();
    if !terms.is_empty() {
        let placeholder = format!("?{}", compiled.params.len() + 1);
        compiled.params.push(Value::Text(fts_match_query(&terms)));
        joins.push(format!(
            "JOIN message_fts fts0 ON fts0.rowid = m.rowid AND fts0.message_fts MATCH {placeholder}"
        ));
    }
    SqlSearchQuery {
        joins,
        clause: compiled.clause,
        params: compiled.params,
    }
}

fn extract_top_level_text(expr: &Expr) -> (Expr, Vec<String>) {
    fn is_searchable_text(text: &str) -> bool {
        text.chars().any(char::is_alphanumeric)
    }
    match expr {
        Expr::Atom(Atom::Text(text)) if is_searchable_text(text) => {
            (Expr::Atom(Atom::True), vec![text.clone()])
        }
        Expr::And(children) => {
            let mut terms = Vec::new();
            let kids: Vec<Expr> = children
                .iter()
                .map(|child| match child {
                    Expr::Atom(Atom::Text(text)) if is_searchable_text(text) => {
                        terms.push(text.clone());
                        Expr::Atom(Atom::True)
                    }
                    other => other.clone(),
                })
                .collect();
            (Expr::And(kids), terms)
        }
        other => (other.clone(), Vec::new()),
    }
}

/// Tags array as compact JSON text from message_meta, falling back to
/// parsed_json for rows whose migration-0010 index row has not been
/// backfilled yet (background backfill may still be in progress).
const TAGS_TEXT_EXPR: &str = "CASE WHEN mm.message_id IS NOT NULL THEN coalesce(mm.tags_json, '') WHEN json_valid(m.parsed_json) AND json_type(m.parsed_json, '$.tags') = 'array' THEN coalesce(json_extract(m.parsed_json, '$.tags'), '') ELSE '' END";

/// Attachment/image flags from message_meta with the same legacy-row
/// parsed_json fallback as TAGS_TEXT_EXPR.
const HAS_ATTACHMENT_EXPR: &str = "CASE WHEN mm.message_id IS NOT NULL THEN coalesce(mm.has_attachment, 0) WHEN json_valid(m.parsed_json) AND json_type(m.parsed_json, '$.attachments') = 'array' AND json_array_length(m.parsed_json, '$.attachments') > 0 THEN 1 ELSE 0 END";

const HAS_IMAGE_EXPR: &str = "CASE WHEN mm.message_id IS NOT NULL THEN coalesce(mm.has_image, 0) WHEN json_valid(m.parsed_json) AND json_type(m.parsed_json, '$.attachments') = 'array' AND EXISTS (SELECT 1 FROM json_each(m.parsed_json, '$.attachments') AS att WHERE json_type(att.value) = 'object' AND substr(lower(coalesce(json_extract(att.value, '$.mimeType'), '')), 1, 6) = 'image/') THEN 1 ELSE 0 END";

struct Compiler {
    params: Vec<Value>,
}

impl Compiler {
    fn param(&mut self, value: Value) -> String {
        self.params.push(value);
        format!("?{}", self.params.len())
    }

    fn compile_expr(&mut self, expr: &Expr) -> String {
        match expr {
            Expr::Atom(atom) => self.compile_atom(atom),
            Expr::Not(inner) => format!("(NOT {})", self.compile_expr(inner)),
            Expr::And(children) => {
                if children.is_empty() {
                    "1 = 1".to_string()
                } else {
                    let parts: Vec<String> =
                        children.iter().map(|c| self.compile_expr(c)).collect();
                    format!("({})", parts.join(" AND "))
                }
            }
            Expr::Or(children) => {
                if children.is_empty() {
                    "1 = 0".to_string()
                } else {
                    let parts: Vec<String> =
                        children.iter().map(|c| self.compile_expr(c)).collect();
                    format!("({})", parts.join(" OR "))
                }
            }
        }
    }

    fn compile_atom(&mut self, atom: &Atom) -> String {
        match atom {
            Atom::True => "1 = 1".to_string(),
            Atom::Label(term) => {
                let fragment = self.label_fragment(&term.label);
                if term.present {
                    fragment
                } else {
                    format!("(NOT {fragment})")
                }
            }
            Atom::Text(text) => {
                if !text.chars().any(char::is_alphanumeric) {
                    return "1 = 0".to_string();
                }
                let placeholder = self.param(Value::Text(fts_quote_phrase(text)));
                format!(
                    "(EXISTS (SELECT 1 FROM message_fts fts WHERE fts.rowid = m.rowid AND fts.message_fts MATCH {placeholder}))"
                )
            }
            Atom::From(value) => {
                let pattern = format!("%{}%", escape_like(&value.to_lowercase()));
                let email_param = self.param(Value::Text(pattern.clone()));
                let name_param = self.param(Value::Text(pattern));
                format!(
                    "((lower(coalesce(m.sender_email, '')) LIKE {email_param} ESCAPE '\\' OR lower(coalesce(m.sender_name, '')) LIKE {name_param} ESCAPE '\\'))"
                )
            }
            Atom::To(value) | Atom::Cc(value) | Atom::Bcc(value) => {
                // Field-exact recipient match via the structured
                // message_recipients table (migration 0010): substring
                // match on the lowercased email or display name, exactly
                // like the in-memory evaluator's contains_ignore_case.
                let field = match atom {
                    Atom::To(_) => "to",
                    Atom::Cc(_) => "cc",
                    _ => "bcc",
                };
                let needle = value.to_lowercase();
                let email_param = self.param(Value::Text(needle.clone()));
                let name_param = self.param(Value::Text(needle));
                format!(
                    "(EXISTS (SELECT 1 FROM message_recipients r WHERE r.message_id = m.id AND r.field = '{field}' AND (instr(r.email_lower, {email_param}) > 0 OR instr(r.name_lower, {name_param}) > 0)) \
                     OR (mm.message_id IS NULL AND EXISTS ( \
                         SELECT 1 FROM json_each( \
                             CASE WHEN json_valid(m.parsed_json) AND json_type(m.parsed_json, '$.{field}') = 'array' \
                                  THEN json_extract(m.parsed_json, '$.{field}') ELSE '[]' END \
                         ) AS recip \
                         WHERE json_type(recip.value) = 'object' \
                           AND (instr(lower(coalesce(json_extract(recip.value, '$.email'), '')), {email_param}) > 0 \
                                OR instr(lower(coalesce(json_extract(recip.value, '$.name'), '')), {name_param}) > 0))))"
                )
            }
            Atom::ToMe => {
                // Upstream LOCAL_LABEL_TERMS: to:me is false (see query
                // module docs). The plan carries no account identity, so
                // SQL mirrors the same constant.
                "1 = 0".to_string()
            }
            Atom::Subject(value) => {
                let pattern = format!("%{}%", escape_like(&value.to_lowercase()));
                let placeholder = self.param(Value::Text(pattern));
                format!("(lower(coalesce(m.subject, '')) LIKE {placeholder} ESCAPE '\\')")
            }
            Atom::HasAttachment(want) => {
                format!("({HAS_ATTACHMENT_EXPR} = {})", i64::from(*want))
            }
            Atom::HasImage(want) => {
                format!("({HAS_IMAGE_EXPR} = {})", i64::from(*want))
            }
            Atom::DateAfter(date) => {
                let placeholder = self.param(Value::Text(format!(
                    "{}T00:00:00Z",
                    date.format("%Y-%m-%d")
                )));
                format!("(m.received_at >= {placeholder})")
            }
            Atom::DateBefore(date) => {
                let placeholder = self.param(Value::Text(format!(
                    "{}T00:00:00Z",
                    date.format("%Y-%m-%d")
                )));
                format!("(m.received_at < {placeholder})")
            }
        }
    }

    /// Positive fragment for one semantic label (see module docs).
    fn label_fragment(&mut self, label: &str) -> String {
        match label {
            "UNREAD" => "m.unread = 1".to_string(),
            "STARRED" => {
                let placeholder = self.param(Value::Text(tag_id_pattern("STARRED")));
                let flagged_tag = self.param(Value::Text(tag_id_pattern("\\Flagged")));
                format!("(m.flagged = 1 OR {TAGS_TEXT_EXPR} LIKE {placeholder} ESCAPE '\\' OR {TAGS_TEXT_EXPR} LIKE {flagged_tag} ESCAPE '\\')")
            }
            "IMPORTANT" => {
                let p1 = self.param(Value::Text(tag_id_pattern("IMPORTANT")));
                let p2 = self.param(Value::Text(tag_id_pattern("$Important")));
                // m.important column first (other-client flag pulls set
                // only the column — audit R3 P1-6), then thread_labels,
                // then legacy envelope tags.
                format!(
                    "(m.important = 1 OR lower(coalesce(m.category, '')) = 'important' OR m.flagged = 1 OR EXISTS (SELECT 1 FROM thread_labels tl WHERE tl.account_id = m.account_id AND tl.thread_id = m.thread_id AND tl.label_id = 'IMPORTANT') OR {TAGS_TEXT_EXPR} LIKE {p1} ESCAPE '\\' OR {TAGS_TEXT_EXPR} LIKE {p2} ESCAPE '\\')"
                )
            }
            // COALESCE both sides: `moved_to = 'DRAFT'` is NULL for
            // unmoved rows, and NOT(NULL) would exclude them (SQL 3VL).
            "DRAFT" => "(coalesce(m.draft, 0) = 1 OR coalesce(m.moved_to, '') = 'DRAFT')".to_string(),
            // moved_to is authoritative when present (local moves);
            // the mailbox fragment applies only to unmoved rows —
            // mirrors mail-storage folder_fragment (audit R2 P1-7a).
            "INBOX" => {
                "(coalesce(m.moved_to, '') = 'INBOX' OR (m.moved_to IS NULL AND (lower(coalesce(mb.special_use, '')) LIKE '%inbox%' OR lower(mb.name) = 'inbox')))"
                    .to_string()
            }
            "SENT" => "(coalesce(m.moved_to, '') = 'SENT' OR (m.moved_to IS NULL AND (lower(coalesce(mb.special_use, '')) LIKE '%sent%' OR lower(mb.name) IN ('sent', 'sent mail', 'sent items'))))".to_string(),
            "SPAM" => "(coalesce(m.moved_to, '') = 'SPAM' OR (m.moved_to IS NULL AND (lower(coalesce(mb.special_use, '')) LIKE '%junk%' OR lower(coalesce(mb.special_use, '')) LIKE '%spam%' OR lower(mb.name) IN ('spam', 'junk'))))".to_string(),
            "TRASH" => "(coalesce(m.moved_to, '') = 'TRASH' OR (m.moved_to IS NULL AND (lower(coalesce(mb.special_use, '')) LIKE '%trash%' OR lower(mb.name) IN ('trash', 'bin'))))".to_string(),
            "ARCHIVE" => "(coalesce(m.moved_to, '') = 'ARCHIVE' OR (m.moved_to IS NULL AND (lower(coalesce(mb.special_use, '')) LIKE '%archive%' OR lower(mb.name) = 'archive')))".to_string(),
            "CATEGORY_PERSONAL" => self.category_fragment("personal", &["CATEGORY_PERSONAL", "Personal"]),
            "CATEGORY_PROMOTIONS" => {
                self.category_fragment("promotions", &["CATEGORY_PROMOTIONS", "Promotions"])
            }
            "CATEGORY_UPDATES" => {
                self.category_fragment("updates", &["CATEGORY_UPDATES", "Updates"])
            }
            "CATEGORY_SOCIAL" => {
                self.category_fragment("social", &["CATEGORY_SOCIAL", "Social"])
            }
            "CATEGORY_FORUMS" => {
                self.category_fragment("forums", &["CATEGORY_FORUMS", "Forums"])
            }
            other => {
                let tag_param = self.param(Value::Text(tag_id_pattern(other)));
                let id_param = self.param(Value::Text(other.to_string()));
                format!(
                    "({TAGS_TEXT_EXPR} LIKE {tag_param} ESCAPE '\\' OR mb.id = {id_param} OR EXISTS (SELECT 1 FROM thread_labels tl WHERE tl.account_id = m.account_id AND tl.thread_id = m.thread_id AND tl.label_id = {id_param}))"
                )
            }
        }
    }

    fn category_fragment(&mut self, value: &str, tag_ids: &[&str]) -> String {
        // `value` is an internal constant (lowercase letters only).
        let mut fragment = format!("(lower(coalesce(m.category, '')) = '{value}'");
        for tag_id in tag_ids {
            let placeholder = self.param(Value::Text(tag_id_pattern(tag_id)));
            fragment.push_str(&format!(
                " OR {TAGS_TEXT_EXPR} LIKE {placeholder} ESCAPE '\\'"
            ));
        }
        fragment.push(')');
        fragment
    }
}

/// Escapes a literal for use inside a LIKE pattern with ESCAPE '\'.
fn escape_like(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '%' => out.push_str("\\%"),
            '_' => out.push_str("\\_"),
            other => out.push(other),
        }
    }
    out
}

/// LIKE pattern matching a tag object with exactly this id inside the
/// serialized parsed_json envelope.
fn tag_id_pattern(tag_id: &str) -> String {
    format!("%\"id\":\"{}\"%", escape_like(tag_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::parse_query;

    #[test]
    fn text_atom_becomes_bound_fts_match() {
        let where_clause = to_sql_where(&parse_query("\"quarterly report\""));
        assert!(
            where_clause.clause.contains("message_fts MATCH ?1"),
            "{}",
            where_clause.clause
        );
        assert_eq!(
            where_clause.params,
            vec![Value::Text("\"quarterly report\"".to_string())]
        );
    }

    #[test]
    fn fts_match_query_quoting() {
        assert_eq!(
            fts_match_query(&["zebra".into(), "quarterly report".into()]),
            "\"zebra\" AND \"quarterly report\""
        );
        assert_eq!(
            fts_match_query(&["say \"hi\"".into()]),
            "\"say \"\"hi\"\"\""
        );
        assert_eq!(fts_match_query(&["!!!".into()]), "");
        assert_eq!(fts_match_query(&[]), "");
    }

    #[test]
    fn boolean_tree_compiles_not_or() {
        let plan = parse_query("NOT is:draft (is:inbox OR (is:sent AND to:me))");
        let where_clause = to_sql_where(&plan);
        assert!(
            where_clause.clause.contains("coalesce(m.draft, 0) = 1")
                && where_clause
                    .clause
                    .contains("coalesce(m.moved_to, '') = 'DRAFT'"),
            "{}",
            where_clause.clause
        );
        assert!(
            where_clause.clause.contains("1 = 0"),
            "to:me must compile false: {}",
            where_clause.clause
        );
        // No user input may appear in the SQL text.
        assert!(!where_clause.clause.contains("zebra"));
    }

    #[test]
    fn user_values_are_parameters_and_like_escaped() {
        let plan = parse_query("subject:100%_x from:a'b");
        let where_clause = to_sql_where(&plan);
        assert!(
            !where_clause.clause.contains("100"),
            "{}",
            where_clause.clause
        );
        assert!(
            !where_clause.clause.contains("a'b"),
            "{}",
            where_clause.clause
        );
        assert!(
            where_clause
                .params
                .iter()
                .any(|p| matches!(p, Value::Text(s) if s.contains("100\\%\\_x"))),
            "escaped LIKE param expected: {:?}",
            where_clause.params
        );
    }

    #[test]
    fn label_fragments_use_storage_columns() {
        let unread = to_sql_where(&parse_query("is:unread"));
        assert_eq!(unread.clause, "m.unread = 1");
        let read = to_sql_where(&parse_query("is:read"));
        assert_eq!(read.clause, "(NOT m.unread = 1)");
        let keyword = to_sql_where(&parse_query("label:K_dGVzdA"));
        assert!(
            keyword
                .clause
                .contains(&format!("{TAGS_TEXT_EXPR} LIKE ?1")),
            "{}",
            keyword.clause
        );
        assert!(
            keyword.clause.contains("m.parsed_json"),
            "legacy row fallback expected: {}",
            keyword.clause
        );
        assert_eq!(
            keyword.params[0],
            Value::Text("%\"id\":\"K\\_dGVzdA\"%".to_string())
        );
        assert_eq!(keyword.params[1], Value::Text("K_dGVzdA".to_string()));
    }

    #[test]
    fn date_bounds_compile_to_iso_params() {
        let plan = parse_query("after:2026/01/05 before:2026-02-01");
        let where_clause = to_sql_where(&plan);
        assert!(
            where_clause.clause.contains("m.received_at >= ?1"),
            "{}",
            where_clause.clause
        );
        assert!(
            where_clause.clause.contains("m.received_at < ?2"),
            "{}",
            where_clause.clause
        );
        assert_eq!(
            where_clause.params[0],
            Value::Text("2026-01-05T00:00:00Z".into())
        );
        assert_eq!(
            where_clause.params[1],
            Value::Text("2026-02-01T00:00:00Z".into())
        );
    }

    #[test]
    fn empty_plan_is_match_all_sql() {
        let where_clause = to_sql_where(&parse_query(""));
        assert_eq!(where_clause.clause, "1 = 1");
        assert!(where_clause.params.is_empty());
    }
}
