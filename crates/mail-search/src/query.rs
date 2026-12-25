//! Gmail-style search query parsing.
//!
//! Grammar ported from upstream mail-search-overlay.ts (tokenizer plus
//! recursive-descent parser) merged with the operator set of upstream
//! imap/search.ts and the LOCAL_LABEL_TERMS table in driver/imap.ts:
//!
//! - implicit AND by juxtaposition, explicit AND, NOT and '-' negation;
//! - OR binds TIGHTER than implicit AND (the Gmail quirk upstream ports:
//!   "a b OR c" parses as "a AND (b OR c)");
//! - parentheses group as usual; {a b} is an OR group;
//! - operators are recognised case-insensitively (from:, to:, cc:, bcc:,
//!   subject:, has:, after:, before:, newer_than:, older_than:, label:,
//!   is:, in:, category:); AND/OR/NOT keywords are uppercase-only, exactly
//!   as upstream;
//! - unknown operators and unknown is:/in:/category: values fall back to
//!   bare text terms holding the whole original token (documented policy;
//!   upstream IMAP translation dropped them, but a local index can search
//!   them as text);
//! - unparseable queries (unbalanced parens, unterminated quote) fall back
//!   to one text term holding the raw query, instead of upstream's
//!   "cannot compile, defer to provider" (this API must return a plan).

use chrono::{Duration, NaiveDate};

use mail_core::Category;

/// A label identifier in semantic label space: upstream local-overlay
/// names such as UNREAD, STARRED, CATEGORY_PERSONAL, folder labels
/// INBOX/SENT/DRAFT/SPAM/TRASH/ARCHIVE, or a raw keyword/folder id from a
/// label: term (for example K_... or F_...).
pub type LabelId = String;

/// A requirement that a semantic label be present (or absent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelTerm {
    /// Semantic label name (see LabelId).
    pub label: LabelId,
    /// True when the label must be present; false when it must be absent
    /// (is:read is UNREAD with present=false).
    pub present: bool,
}

impl LabelTerm {
    /// Label must be present.
    pub fn present(label: impl Into<String>) -> Self {
        LabelTerm {
            label: label.into(),
            present: true,
        }
    }

    /// Label must be absent.
    pub fn absent(label: impl Into<String>) -> Self {
        LabelTerm {
            label: label.into(),
            present: false,
        }
    }
}

/// One searchable atom of a query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Atom {
    /// Matches everything (empty query, empty quoted term).
    True,
    /// A semantic label requirement.
    Label(LabelTerm),
    /// Free text / quoted phrase: FTS phrase match over subject, body
    /// text and sender email.
    Text(String),
    /// Sender contains the value (address or display name).
    From(String),
    /// A recipient (to) contains the value.
    To(String),
    /// A cc recipient contains the value.
    Cc(String),
    /// A bcc recipient contains the value.
    Bcc(String),
    /// to:me. Upstream LOCAL_LABEL_TERMS maps this to false forever
    /// (self-sent mail is deduplicated into INBOX, so it adds nothing);
    /// OpenMayl preserves that semantics in both SQL and evaluation.
    ToMe,
    /// Subject contains the value.
    Subject(String),
    /// Message has (true) or has not (false) any attachment.
    HasAttachment(bool),
    /// Message has (true) or has not (false) any image attachment.
    HasImage(bool),
    /// Received on or after this date (inclusive, day granularity).
    DateAfter(NaiveDate),
    /// Received before this date (exclusive, day granularity).
    DateBefore(NaiveDate),
}

/// Boolean expression tree over atoms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    /// Leaf atom.
    Atom(Atom),
    /// Logical negation.
    Not(Box<Expr>),
    /// Conjunction (juxtaposition in the query). Empty means match-all.
    And(Vec<Expr>),
    /// Disjunction. Empty means match-nothing.
    Or(Vec<Expr>),
}

impl Expr {
    /// Wraps an atom as an expression.
    pub fn atom(atom: Atom) -> Expr {
        Expr::Atom(atom)
    }

    /// True when this expression matches every message (empty query).
    pub fn is_match_all(&self) -> bool {
        matches!(self, Expr::Atom(Atom::True)) || matches!(self, Expr::And(v) if v.is_empty())
    }
}

/// A parsed search query: the faithful boolean tree plus flattened
/// convenience fields collected from top-level ANDed positive atoms.
/// Atoms under NOT or OR are not flattened (the tree retains them);
/// flattened from/to are last-wins when repeated; date_range is only
/// populated when both bounds were given as top-level atoms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchPlan {
    /// The full boolean expression tree.
    pub expr: Expr,
    /// Label requirements from top-level ANDed label atoms, in order.
    pub label_filters: Vec<LabelTerm>,
    /// Bare text / phrase terms from top-level ANDed text atoms.
    pub text_terms: Vec<String>,
    /// from: value, when a top-level from: atom exists.
    pub from: Option<String>,
    /// to: value, when a top-level to: atom exists.
    pub to: Option<String>,
    /// subject: values from top-level ANDed subject atoms.
    pub subject: Vec<String>,
    /// has:attachment polarity, when a top-level has: atom exists.
    pub has_attachment: Option<bool>,
    /// (after, before) dates, when both bounds are top-level atoms.
    pub date_range: Option<(NaiveDate, NaiveDate)>,
    /// mail-core category implied by top-level category atoms
    /// (category:personal/promotions/updates, is:personal/promotions/
    /// updates, is:important, is:unread). Social/forums have no mail-core
    /// Category variant and leave this None (the label filter still
    /// applies through the tree).
    pub category: Option<Category>,
}

impl Default for SearchPlan {
    fn default() -> Self {
        SearchPlan {
            expr: Expr::Atom(Atom::True),
            label_filters: Vec::new(),
            text_terms: Vec::new(),
            from: None,
            to: None,
            subject: Vec::new(),
            has_attachment: None,
            date_range: None,
            category: None,
        }
    }
}

impl SearchPlan {
    /// True when the plan matches every message (empty query).
    pub fn is_match_all(&self) -> bool {
        self.expr.is_match_all()
    }
}

/// Parses a Gmail-style query into a SearchPlan. Never fails: unknown
/// operators become text terms and unparseable queries fall back to a
/// single raw text term (see module docs).
pub fn parse_query(query: &str) -> SearchPlan {
    if query.trim().is_empty() {
        return SearchPlan::default();
    }
    match parse_inner(query) {
        Ok(expr) => SearchPlan::from_expr(expr),
        Err(_) => {
            let expr = Expr::Atom(Atom::Text(query.trim().to_string()));
            SearchPlan::from_expr(expr)
        }
    }
}

impl SearchPlan {
    fn from_expr(expr: Expr) -> SearchPlan {
        let mut plan = SearchPlan::default();
        let mut after: Option<NaiveDate> = None;
        let mut before: Option<NaiveDate> = None;
        collect_flat(&expr, &mut plan, &mut after, &mut before);
        plan.expr = expr;
        plan.date_range = match (after, before) {
            (Some(start), Some(end)) => Some((start, end)),
            _ => None,
        };
        plan
    }
}

fn collect_flat(
    expr: &Expr,
    plan: &mut SearchPlan,
    after: &mut Option<NaiveDate>,
    before: &mut Option<NaiveDate>,
) {
    match expr {
        Expr::And(children) => {
            for child in children {
                collect_flat(child, plan, after, before);
            }
        }
        Expr::Atom(atom) => collect_atom_flat(atom, plan, after, before),
        Expr::Not(_) | Expr::Or(_) => {}
    }
}

fn collect_atom_flat(
    atom: &Atom,
    plan: &mut SearchPlan,
    after: &mut Option<NaiveDate>,
    before: &mut Option<NaiveDate>,
) {
    match atom {
        Atom::Label(term) => {
            plan.label_filters.push(term.clone());
            if term.present {
                let category = match term.label.as_str() {
                    "CATEGORY_PERSONAL" => Some(Category::Personal),
                    "CATEGORY_PROMOTIONS" => Some(Category::Promotions),
                    "CATEGORY_UPDATES" => Some(Category::Updates),
                    "IMPORTANT" => Some(Category::Important),
                    "UNREAD" => Some(Category::Unread),
                    _ => None,
                };
                if category.is_some() {
                    plan.category = category;
                }
            }
        }
        Atom::Text(text) => {
            if !text.is_empty() {
                plan.text_terms.push(text.clone());
            }
        }
        Atom::From(value) => plan.from = Some(value.clone()),
        Atom::To(value) => plan.to = Some(value.clone()),
        Atom::Subject(value) => plan.subject.push(value.clone()),
        Atom::HasAttachment(polarity) => plan.has_attachment = Some(*polarity),
        Atom::DateAfter(date) => *after = Some(*date),
        Atom::DateBefore(date) => *before = Some(*date),
        Atom::True | Atom::Cc(_) | Atom::Bcc(_) | Atom::ToMe | Atom::HasImage(_) => {}
    }
}

// ---------- tokenizer (port of mail-search-overlay.ts tokenize) ----------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    LParen,
    RParen,
    LBrace,
    RBrace,
    Minus,
    Or,
    And,
    Not,
    Term(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ParseError {
    UnterminatedQuote,
    UnbalancedParens,
    UnexpectedEnd,
    UnexpectedToken,
    ExpectedRParen,
    ExpectedRBrace,
    TrailingTokens,
}

fn tokenize(query: &str) -> Result<Vec<Tok>, ParseError> {
    let chars: Vec<char> = query.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        match c {
            '(' => {
                tokens.push(Tok::LParen);
                i += 1;
                continue;
            }
            ')' => {
                tokens.push(Tok::RParen);
                i += 1;
                continue;
            }
            '{' => {
                tokens.push(Tok::LBrace);
                i += 1;
                continue;
            }
            '}' => {
                tokens.push(Tok::RBrace);
                i += 1;
                continue;
            }
            '-' if i + 1 < chars.len() && !chars[i + 1].is_whitespace() => {
                tokens.push(Tok::Minus);
                i += 1;
                continue;
            }
            _ => {}
        }
        let mut word = String::new();
        while i < chars.len() {
            let c = chars[i];
            if c.is_whitespace() || c == ')' || c == '{' || c == '}' {
                break;
            }
            if c == '"' {
                let start = i;
                let mut end = i + 1;
                while end < chars.len() && chars[end] != '"' {
                    end += 1;
                }
                if end >= chars.len() {
                    return Err(ParseError::UnterminatedQuote);
                }
                word.extend(&chars[start..=end]);
                i = end + 1;
                continue;
            }
            if c == '(' {
                // subject:(a b) groups belong to the operator; a bare
                // '(' starts a group instead.
                if !word.ends_with(':') {
                    break;
                }
                let start = i;
                let mut depth = 0i32;
                let mut closed = false;
                while i < chars.len() {
                    if chars[i] == '(' {
                        depth += 1;
                    } else if chars[i] == ')' {
                        depth -= 1;
                        if depth == 0 {
                            closed = true;
                            break;
                        }
                    }
                    i += 1;
                }
                if !closed {
                    return Err(ParseError::UnbalancedParens);
                }
                word.extend(&chars[start..=i]);
                i += 1;
                continue;
            }
            word.push(c);
            i += 1;
        }
        if word.is_empty() {
            return Err(ParseError::UnexpectedToken);
        }
        tokens.push(match word.as_str() {
            "OR" => Tok::Or,
            "AND" => Tok::And,
            "NOT" => Tok::Not,
            _ => Tok::Term(word),
        });
    }
    Ok(tokens)
}

// ---------- parser (port of mail-search-overlay.ts parse) ----------

struct Parser {
    tokens: Vec<Tok>,
    pos: usize,
}

fn parse_inner(query: &str) -> Result<Expr, ParseError> {
    let tokens = tokenize(query)?;
    let mut parser = Parser { tokens, pos: 0 };
    let node = parser.parse_and()?;
    if parser.pos != parser.tokens.len() {
        return Err(ParseError::TrailingTokens);
    }
    Ok(node)
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.pos)
    }

    // Gmail binds OR tighter than (implicit) AND: "a b OR c" is "a (b OR c)".
    fn parse_and(&mut self) -> Result<Expr, ParseError> {
        let mut nodes = Vec::new();
        while self.pos < self.tokens.len()
            && !matches!(self.peek(), Some(Tok::RParen) | Some(Tok::RBrace))
        {
            if matches!(self.peek(), Some(Tok::And)) {
                self.pos += 1;
                continue;
            }
            nodes.push(self.parse_or()?);
        }
        Ok(if nodes.len() == 1 {
            nodes.pop().unwrap_or(Expr::Atom(Atom::True))
        } else {
            Expr::And(nodes)
        })
    }

    fn parse_or(&mut self) -> Result<Expr, ParseError> {
        let mut nodes = vec![self.parse_unary()?];
        while matches!(self.peek(), Some(Tok::Or)) {
            self.pos += 1;
            nodes.push(self.parse_unary()?);
        }
        Ok(if nodes.len() == 1 {
            nodes.pop().unwrap_or(Expr::Atom(Atom::True))
        } else {
            Expr::Or(nodes)
        })
    }

    fn parse_unary(&mut self) -> Result<Expr, ParseError> {
        let token = self.tokens.get(self.pos).cloned();
        self.pos += 1;
        match token {
            None => Err(ParseError::UnexpectedEnd),
            Some(Tok::Minus) | Some(Tok::Not) => Ok(Expr::Not(Box::new(self.parse_unary()?))),
            Some(Tok::LParen) => {
                let node = self.parse_and()?;
                if self.tokens.get(self.pos) != Some(&Tok::RParen) {
                    return Err(ParseError::ExpectedRParen);
                }
                self.pos += 1;
                Ok(node)
            }
            Some(Tok::LBrace) => {
                let mut nodes = Vec::new();
                while self.pos < self.tokens.len() && self.peek() != Some(&Tok::RBrace) {
                    if matches!(self.peek(), Some(Tok::Or)) {
                        self.pos += 1;
                        continue;
                    }
                    nodes.push(self.parse_unary()?);
                }
                if self.tokens.get(self.pos) != Some(&Tok::RBrace) {
                    return Err(ParseError::ExpectedRBrace);
                }
                self.pos += 1;
                Ok(Expr::Or(nodes))
            }
            Some(Tok::Term(word)) => Ok(atom_from_term(&word)),
            Some(_) => Err(ParseError::UnexpectedToken),
        }
    }
}

// ---------- term -> atom ----------

fn unquote(value: &str) -> &str {
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        &value[1..value.len() - 1]
    } else {
        value
    }
}

fn text_atom(word: &str) -> Expr {
    let text = unquote(word);
    if text.is_empty() {
        Expr::Atom(Atom::True)
    } else {
        Expr::Atom(Atom::Text(text.to_string()))
    }
}

fn atom_from_term(word: &str) -> Expr {
    if word.starts_with('"') {
        return text_atom(word);
    }
    let Some(colon) = word.find(':') else {
        return text_atom(word);
    };
    let operator_raw = &word[..colon];
    if colon == 0
        || !operator_raw
            .chars()
            .all(|c| c.is_ascii_alphabetic() || c == '_')
    {
        return text_atom(word);
    }
    let value = unquote(&word[colon + 1..]);
    if value.is_empty() {
        // Operator with no value: upstream drops it; we keep the whole
        // token searchable as text (documented policy).
        return Expr::Atom(Atom::Text(word.to_string()));
    }
    let operator = operator_raw.to_ascii_lowercase();
    let fallback = || Expr::Atom(Atom::Text(word.to_string()));
    match operator.as_str() {
        "from" => Expr::Atom(Atom::From(value.to_string())),
        "to" => {
            if value.eq_ignore_ascii_case("me") {
                Expr::Atom(Atom::ToMe)
            } else {
                Expr::Atom(Atom::To(value.to_string()))
            }
        }
        "cc" => Expr::Atom(Atom::Cc(value.to_string())),
        "bcc" => Expr::Atom(Atom::Bcc(value.to_string())),
        "subject" => subject_atom(value),
        "is" => is_atom(value).map_or_else(fallback, Expr::Atom),
        "in" => in_atom(value).map_or_else(fallback, Expr::Atom),
        "category" => category_atom(value).map_or_else(fallback, Expr::Atom),
        "has" => match value.to_ascii_lowercase().as_str() {
            "attachment" => Expr::Atom(Atom::HasAttachment(true)),
            "image" => Expr::Atom(Atom::HasImage(true)),
            _ => fallback(),
        },
        "after" => match parse_date(value) {
            Some(date) => Expr::Atom(Atom::DateAfter(date)),
            None => fallback(),
        },
        "before" => match parse_date(value) {
            Some(date) => Expr::Atom(Atom::DateBefore(date)),
            None => fallback(),
        },
        "newer_than" => match relative_date(value) {
            Some(date) => Expr::Atom(Atom::DateAfter(date)),
            None => fallback(),
        },
        "older_than" => match relative_date(value) {
            Some(date) => Expr::Atom(Atom::DateBefore(date)),
            None => fallback(),
        },
        "label" => Expr::Atom(label_op_atom(value)),
        _ => fallback(),
    }
}

fn subject_atom(value: &str) -> Expr {
    if value.len() >= 2 && value.starts_with('(') && value.ends_with(')') {
        let inner = &value[1..value.len() - 1];
        let words: Vec<&str> = inner.split_whitespace().collect();
        if words.len() > 1 {
            return Expr::Or(
                words
                    .iter()
                    .map(|w| Expr::Atom(Atom::Subject((*w).to_string())))
                    .collect(),
            );
        }
        if let Some(only) = words.first() {
            return Expr::Atom(Atom::Subject(unquote(only).to_string()));
        }
        return Expr::Atom(Atom::True);
    }
    Expr::Atom(Atom::Subject(value.to_string()))
}

fn label_atom(label: &str, present: bool) -> Atom {
    Atom::Label(LabelTerm {
        label: label.to_string(),
        present,
    })
}

fn is_atom(value: &str) -> Option<Atom> {
    Some(match value.to_ascii_lowercase().as_str() {
        "unread" => label_atom("UNREAD", true),
        "read" => label_atom("UNREAD", false),
        "starred" => label_atom("STARRED", true),
        "unstarred" => label_atom("STARRED", false),
        "important" => label_atom("IMPORTANT", true),
        "sent" => label_atom("SENT", true),
        "draft" | "drafts" => label_atom("DRAFT", true),
        "inbox" => label_atom("INBOX", true),
        "spam" => label_atom("SPAM", true),
        "personal" => label_atom("CATEGORY_PERSONAL", true),
        "promotions" => label_atom("CATEGORY_PROMOTIONS", true),
        "updates" => label_atom("CATEGORY_UPDATES", true),
        _ => return None,
    })
}

fn in_atom(value: &str) -> Option<Atom> {
    Some(match value.to_ascii_lowercase().as_str() {
        "inbox" => label_atom("INBOX", true),
        "sent" => label_atom("SENT", true),
        "draft" | "drafts" => label_atom("DRAFT", true),
        "spam" | "junk" => label_atom("SPAM", true),
        "trash" | "bin" => label_atom("TRASH", true),
        "archive" => label_atom("ARCHIVE", true),
        _ => return None,
    })
}

fn category_atom(value: &str) -> Option<Atom> {
    Some(match value.to_ascii_lowercase().as_str() {
        "primary" | "personal" => label_atom("CATEGORY_PERSONAL", true),
        "promotions" => label_atom("CATEGORY_PROMOTIONS", true),
        "updates" => label_atom("CATEGORY_UPDATES", true),
        "social" => label_atom("CATEGORY_SOCIAL", true),
        "forums" => label_atom("CATEGORY_FORUMS", true),
        _ => return None,
    })
}

fn label_op_atom(value: &str) -> Atom {
    // Folder aliases select folder labels; anything else is a raw
    // keyword/folder label id (K_..., F_..., or a plain name).
    let lowered = value.to_ascii_lowercase();
    let label = match lowered.as_str() {
        "inbox" => "INBOX",
        "sent" => "SENT",
        "draft" | "drafts" => "DRAFT",
        "spam" | "junk" => "SPAM",
        "trash" | "bin" => "TRASH",
        "archive" => "ARCHIVE",
        _ => return label_atom(value, true),
    };
    label_atom(label, true)
}

// ---------- dates ----------

/// Parses a calendar date in YYYY/MM/DD or YYYY-MM-DD form (month and day
/// may be one or two digits, matching upstream parseDate).
pub fn parse_date(value: &str) -> Option<NaiveDate> {
    let normalized = value.replace('/', "-");
    let mut parts = normalized.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=9999).contains(&year) {
        return None;
    }
    NaiveDate::from_ymd_opt(year, month, day)
}

/// Parses upstream relative dates: N has been digit amount followed by
/// d (days), m (30-day months) or y (365-day years), relative to today
/// UTC. Returns the resulting calendar date.
pub fn relative_date(value: &str) -> Option<NaiveDate> {
    let lower = value.to_ascii_lowercase();
    let (digits, unit) = lower.split_at(lower.len().checked_sub(1)?);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let amount: i64 = digits.parse().ok()?;
    let days = match unit {
        "d" => amount,
        "m" => amount.checked_mul(30)?,
        "y" => amount.checked_mul(365)?,
        _ => return None,
    };
    let today = chrono::Utc::now().date_naive();
    today.checked_sub_signed(Duration::days(days))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label(label: &str, present: bool) -> Expr {
        Expr::Atom(Atom::Label(LabelTerm {
            label: label.to_string(),
            present,
        }))
    }

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).expect("valid date")
    }

    #[test]
    fn every_operator_parses() {
        let cases: Vec<(&str, Expr)> = vec![
            ("is:unread", label("UNREAD", true)),
            ("is:read", label("UNREAD", false)),
            ("is:starred", label("STARRED", true)),
            ("is:unstarred", label("STARRED", false)),
            ("is:important", label("IMPORTANT", true)),
            ("is:sent", label("SENT", true)),
            ("is:draft", label("DRAFT", true)),
            ("is:spam", label("SPAM", true)),
            ("is:inbox", label("INBOX", true)),
            ("in:sent", label("SENT", true)),
            ("in:draft", label("DRAFT", true)),
            ("in:drafts", label("DRAFT", true)),
            ("in:spam", label("SPAM", true)),
            ("in:trash", label("TRASH", true)),
            ("in:bin", label("TRASH", true)),
            ("in:archive", label("ARCHIVE", true)),
            ("in:inbox", label("INBOX", true)),
            ("is:personal", label("CATEGORY_PERSONAL", true)),
            ("category:primary", label("CATEGORY_PERSONAL", true)),
            ("category:personal", label("CATEGORY_PERSONAL", true)),
            ("category:promotions", label("CATEGORY_PROMOTIONS", true)),
            ("category:updates", label("CATEGORY_UPDATES", true)),
            ("category:social", label("CATEGORY_SOCIAL", true)),
            ("category:forums", label("CATEGORY_FORUMS", true)),
            ("to:me", Expr::Atom(Atom::ToMe)),
            (
                "from:alice@example.com",
                Expr::Atom(Atom::From("alice@example.com".into())),
            ),
            (
                "to:bob@example.com",
                Expr::Atom(Atom::To("bob@example.com".into())),
            ),
            (
                "cc:bob@example.com",
                Expr::Atom(Atom::Cc("bob@example.com".into())),
            ),
            ("subject:hello", Expr::Atom(Atom::Subject("hello".into()))),
            ("has:attachment", Expr::Atom(Atom::HasAttachment(true))),
            ("has:image", Expr::Atom(Atom::HasImage(true))),
            (
                "after:2026/01/05",
                Expr::Atom(Atom::DateAfter(date(2026, 1, 5))),
            ),
            (
                "before:2026-02-01",
                Expr::Atom(Atom::DateBefore(date(2026, 2, 1))),
            ),
            ("label:K_dGVzdA", label("K_dGVzdA", true)),
            ("label:sent", label("SENT", true)),
            ("zebra", Expr::Atom(Atom::Text("zebra".into()))),
        ];
        for (query, expected) in cases {
            let plan = parse_query(query);
            assert_eq!(plan.expr, expected, "query {query}");
        }
    }

    #[test]
    fn negation_forms() {
        assert_eq!(
            parse_query("-is:unread").expr,
            Expr::Not(Box::new(label("UNREAD", true)))
        );
        assert_eq!(
            parse_query("NOT is:sent").expr,
            Expr::Not(Box::new(label("SENT", true)))
        );
        assert_eq!(
            parse_query("-zebra").expr,
            Expr::Not(Box::new(Expr::Atom(Atom::Text("zebra".into()))))
        );
        assert_eq!(
            parse_query("zebra -is:unread").expr,
            Expr::And(vec![
                Expr::Atom(Atom::Text("zebra".into())),
                Expr::Not(Box::new(label("UNREAD", true))),
            ])
        );
    }

    #[test]
    fn or_binds_tighter_than_implicit_and() {
        // Upstream Gmail quirk: "a b OR c" == "a AND (b OR c)".
        assert_eq!(
            parse_query("is:starred is:unread OR is:important").expr,
            Expr::And(vec![
                label("STARRED", true),
                Expr::Or(vec![label("UNREAD", true), label("IMPORTANT", true)]),
            ])
        );
        assert_eq!(
            parse_query("{is:unread is:starred}").expr,
            Expr::Or(vec![label("UNREAD", true), label("STARRED", true)])
        );
        assert_eq!(
            parse_query("subject:a OR subject:b").expr,
            Expr::Or(vec![
                Expr::Atom(Atom::Subject("a".into())),
                Expr::Atom(Atom::Subject("b".into())),
            ])
        );
    }

    #[test]
    fn phrases_and_groups() {
        assert_eq!(
            parse_query("subject:\"quarterly report\"").expr,
            Expr::Atom(Atom::Subject("quarterly report".into()))
        );
        assert_eq!(
            parse_query("\"quarterly report\"").expr,
            Expr::Atom(Atom::Text("quarterly report".into()))
        );
        assert_eq!(
            parse_query("subject:(hello world)").expr,
            Expr::Or(vec![
                Expr::Atom(Atom::Subject("hello".into())),
                Expr::Atom(Atom::Subject("world".into())),
            ])
        );
        assert_eq!(
            parse_query("(is:unread OR is:starred) zebra").expr,
            Expr::And(vec![
                Expr::Or(vec![label("UNREAD", true), label("STARRED", true)]),
                Expr::Atom(Atom::Text("zebra".into())),
            ])
        );
    }

    #[test]
    fn date_parsing_both_formats_and_invalid() {
        assert_eq!(parse_date("2026/01/05"), Some(date(2026, 1, 5)));
        assert_eq!(parse_date("2026-1-5"), Some(date(2026, 1, 5)));
        assert_eq!(parse_date("2026/13/01"), None);
        assert_eq!(parse_date("not-a-date"), None);
        // Invalid dates fall back to text terms.
        assert_eq!(
            parse_query("after:soon").expr,
            Expr::Atom(Atom::Text("after:soon".into()))
        );
        let recent = parse_query("newer_than:7d");
        match recent.expr {
            Expr::Atom(Atom::DateAfter(d)) => {
                let delta = (chrono::Utc::now().date_naive() - d).num_days();
                assert!((6..=7).contains(&delta), "delta {delta}");
            }
            other => panic!("expected DateAfter, got {other:?}"),
        }
    }

    #[test]
    fn unknown_operators_become_text() {
        assert_eq!(
            parse_query("foo:bar").expr,
            Expr::Atom(Atom::Text("foo:bar".into()))
        );
        assert_eq!(
            parse_query("is:banana").expr,
            Expr::Atom(Atom::Text("is:banana".into()))
        );
        assert_eq!(
            parse_query("category:banana").expr,
            Expr::Atom(Atom::Text("category:banana".into()))
        );
    }

    #[test]
    fn unparseable_queries_fall_back_to_text() {
        assert_eq!(
            parse_query("(is:unread").expr,
            Expr::Atom(Atom::Text("(is:unread".into()))
        );
        assert_eq!(
            parse_query("subject:\"open").expr,
            Expr::Atom(Atom::Text("subject:\"open".into()))
        );
    }

    #[test]
    fn flattened_fields_from_conjunction() {
        let plan = parse_query(
            "is:unread zebra from:alice@example.com to:bob@example.com subject:hi has:attachment after:2026/01/01 before:2026-02-01",
        );
        assert_eq!(plan.label_filters, vec![LabelTerm::present("UNREAD")]);
        assert_eq!(plan.text_terms, vec!["zebra"]);
        assert_eq!(plan.from.as_deref(), Some("alice@example.com"));
        assert_eq!(plan.to.as_deref(), Some("bob@example.com"));
        assert_eq!(plan.subject, vec!["hi"]);
        assert_eq!(plan.has_attachment, Some(true));
        assert_eq!(plan.date_range, Some((date(2026, 1, 1), date(2026, 2, 1))));
        assert_eq!(plan.category, Some(Category::Unread));
        // Only one date bound: date_range stays None (tree retains it).
        let one_bound = parse_query("after:2026/01/01 zebra");
        assert_eq!(one_bound.date_range, None);
        assert_eq!(one_bound.text_terms, vec!["zebra"]);
    }

    #[test]
    fn empty_query_matches_all() {
        assert!(parse_query("").is_match_all());
        assert!(parse_query("   ").is_match_all());
        assert_eq!(parse_query(""), SearchPlan::default());
    }

    #[test]
    fn all_default_category_search_values_parse() {
        for category in Category::all() {
            let plan = parse_query(category.search_value());
            // Each searchValue must parse to a non-trivial boolean tree
            // (parse failures fall back to a single text atom).
            assert!(
                !matches!(plan.expr, Expr::Atom(Atom::Text(_))),
                "category {} searchValue {:?} fell back to text",
                category.as_str(),
                category.search_value()
            );
            assert!(!plan.expr.is_match_all(), "category {}", category.as_str());
        }
        // Spot-check the two structurally interesting ones.
        let all_mail = parse_query(Category::AllMail.search_value());
        assert_eq!(
            all_mail.expr,
            Expr::And(vec![
                Expr::Not(Box::new(label("DRAFT", true))),
                Expr::Or(vec![
                    label("INBOX", true),
                    Expr::And(vec![label("SENT", true), Expr::Atom(Atom::ToMe)]),
                ]),
            ])
        );
        let important = parse_query(Category::Important.search_value());
        assert_eq!(
            important.expr,
            Expr::And(vec![
                label("IMPORTANT", true),
                Expr::Not(Box::new(label("SENT", true))),
                Expr::Not(Box::new(label("DRAFT", true))),
            ])
        );
        assert_eq!(important.category, Some(Category::Important));
        assert_eq!(
            important.label_filters,
            vec![LabelTerm::present("IMPORTANT")],
            "NOTed atoms are not flattened"
        );
    }
}
