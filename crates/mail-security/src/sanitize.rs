//! Stage-1 email HTML sanitization, ported from upstream
//! apps/server/src/lib/email-processor.ts preprocessEmailHtml.
//!
//! Pipeline: ammonia allowlist pass (tags, attributes, URL schemes mirroring
//! upstream sanitize-html config), then a DOM pass over an owned tree built
//! from the scraper parse: link hardening, CSS filtering for style elements
//! and style attributes, quoted-text collapsing, tracker/preheader/title
//! removal, and data: scheme scrubbing outside img src.
//!
//! Documented deviations from the upstream implementation:
//! - Output is an HTML fragment (no html/head/body wrapper like cheerio).
//! - Link target is always overwritten to _blank (upstream preserved an
//!   existing target value; overwrite is what SECURITY_MODEL.md requires).
//! - All at-rules in style elements are dropped (upstream banned only
//!   import and keyframes; dropping every at-rule is the conservative read).
//! - style attributes are declaration-filtered too (SECURITY_MODEL requires
//!   it; upstream only filtered style elements).
//! - The two structural styles generated for collapsed quotes are kept
//!   verbatim (exact-string grandfathering) so re-sanitization is stable.

use std::collections::{HashMap, HashSet};

use once_cell::sync::Lazy;

use crate::SecurityResult;

/// Maximum DOM depth kept from the parsed fragment. Deeper subtrees are
/// dropped (children only) so hostile nesting cannot overflow the stack
/// in the recursive passes below.
const MAX_DEPTH: usize = 512;

/// Tags allowed by the ammonia pass: the enumerated sanitize-html default
/// set plus img, title, details, summary and style. Enumerated in full
/// because ammonia defaults differ from sanitize-html defaults.
const ALLOWED_TAGS: &[&str] = &[
    "a",
    "abbr",
    "acronym",
    "address",
    "area",
    "article",
    "aside",
    "b",
    "bdi",
    "bdo",
    "blockquote",
    "br",
    "caption",
    "center",
    "cite",
    "code",
    "col",
    "colgroup",
    "dd",
    "del",
    "details",
    "dfn",
    "div",
    "dl",
    "dt",
    "em",
    "figcaption",
    "figure",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "i",
    "img",
    "ins",
    "kbd",
    "li",
    "map",
    "mark",
    "nav",
    "ol",
    "p",
    "pre",
    "q",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "small",
    "span",
    "strike",
    "strong",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "time",
    "tr",
    "tt",
    "u",
    "ul",
    "var",
    "wbr",
    "title",
    "style",
];

/// Attributes allowed on every tag (upstream sanitize-html '*' entry), plus
/// data-theme-color so generated summaries survive a second pass.
const GENERIC_ATTRIBUTES: &[&str] = &[
    "class",
    "style",
    "align",
    "valign",
    "width",
    "height",
    "cellpadding",
    "cellspacing",
    "border",
    "bgcolor",
    "colspan",
    "rowspan",
    "data-theme-color",
];

/// CSS properties allowed in style elements and style attributes
/// (upstream CssSanitizer allowedProperties list, verbatim).
const ALLOWED_CSS_PROPERTIES: &[&str] = &[
    "color",
    "background-color",
    "font-size",
    "margin",
    "padding",
    "text-align",
    "border",
    "display",
];

/// Value substrings that make a CSS declaration unsafe (upstream banned the
/// url and expression functions; the scheme spellings are the same class).
const BANNED_CSS_VALUE_SUBSTRINGS: &[&str] = &[
    "url(",
    "expression(",
    "javascript:",
    "vbscript:",
    "data:",
    "-moz-binding",
    "behavior",
];

/// Hidden-preheader style substrings, ported verbatim (case-sensitive
/// substring checks, exactly as upstream).
const PREHEADER_HIDDEN_STYLES: &[&str] = &[
    "display:none",
    "display: none",
    "font-size:0",
    "font-size: 0",
    "line-height:0",
    "line-height: 0",
    "max-height:0",
    "max-height: 0",
    "mso-hide:all",
    "opacity:0",
    "opacity: 0",
];

/// Result of sanitizing one email body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SanitizedEmail {
    /// Sanitized HTML fragment, safe to store as processed_html.
    pub html: String,
    /// True when the sanitized HTML references any http(s) image.
    pub has_remote_images: bool,
    /// cid: identifiers referenced by img src attributes, in document
    /// order, deduplicated. Used to resolve inline attachments.
    pub attachment_cids: Vec<String>,
}

static SANITIZER: Lazy<ammonia::Builder<'static>> = Lazy::new(build_builder);

fn build_builder() -> ammonia::Builder<'static> {
    let mut builder = ammonia::Builder::default();
    builder.tags(ALLOWED_TAGS.iter().copied().collect());
    // script contents must never survive; style contents survive here and
    // are CSS-filtered in the DOM pass (ammonia would otherwise strip them,
    // and its own style filter panics when the style tag is allowed).
    builder.clean_content_tags(
        ["script", "iframe", "form", "object", "embed", "noscript"]
            .iter()
            .copied()
            .collect(),
    );
    builder.generic_attributes(GENERIC_ATTRIBUTES.iter().copied().collect());
    let mut tag_attributes: HashMap<&str, HashSet<&str>> = HashMap::new();
    tag_attributes.insert(
        "a",
        ["href", "name", "target", "rel"].iter().copied().collect(),
    );
    tag_attributes.insert("img", ["src", "alt"].iter().copied().collect());
    builder.tag_attributes(tag_attributes);
    // Global scheme list; data: on non-img attributes is scrubbed in the
    // DOM pass because ammonia has no per-tag scheme control.
    builder.url_schemes(
        ["http", "https", "mailto", "tel", "cid", "data"]
            .iter()
            .copied()
            .collect(),
    );
    builder.url_relative(ammonia::UrlRelative::PassThrough);
    // rel is set by our DOM pass; ammonia must not fight it (its validation
    // panics if rel is an allowed attribute while link_rel is set).
    builder.link_rel(None);
    builder
}

/// Sanitizes one email HTML body (stage 1, runs at sync time).
///
/// Runs the ammonia allowlist pass, then the DOM post-processing pass
/// described in the module docs. The output is idempotent:
/// sanitizing the output again yields the identical string.
pub fn preprocess_email_html(raw_html: &str) -> SecurityResult<SanitizedEmail> {
    let ammonia_output = SANITIZER.clean(raw_html).to_string();
    let document = scraper::Html::parse_fragment(&ammonia_output);
    let mut nodes: Vec<DomNode> = document
        .tree
        .root()
        .children()
        .filter_map(|child| convert_node(child, 0))
        .collect();

    remove_unwanted(&mut nodes);
    cleanup_pass(&mut nodes, false);
    collapse_quotes(&mut nodes);

    let mut stats = Stats {
        has_remote_images: false,
        cids: Vec::new(),
    };
    collect_stats(&nodes, &mut stats);
    let mut html = String::new();
    for node in &nodes {
        write_node(&mut html, node);
    }
    Ok(SanitizedEmail {
        html,
        has_remote_images: stats.has_remote_images,
        attachment_cids: stats.cids,
    })
}

/// True when the input contains no HTML tag at all, i.e. a MIME body that
/// is really plain text. A '<' starts a tag only when followed by a letter
/// (or '/' plus letter, '!' or '?') and a later '>' exists.
pub fn is_plain_text(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let next = bytes.get(i + 1).copied();
            let tag_like = match next {
                Some(c) if c.is_ascii_alphabetic() => true,
                Some(b'/') => bytes.get(i + 2).is_some_and(|c| c.is_ascii_alphabetic()),
                Some(b'!') | Some(b'?') => true,
                _ => false,
            };
            if tag_like && raw[i..].contains('>') {
                return false;
            }
        }
        i += 1;
    }
    true
}

/// Wraps plain text as simple HTML paragraphs: blank-line-separated
/// paragraphs, inner line breaks as br elements, fully escaped text.
/// Empty or whitespace-only input produces an empty string.
pub fn wrap_plain_text(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut paragraphs: Vec<String> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for line in normalized.split('\n') {
        if line.trim().is_empty() {
            if !current.is_empty() {
                paragraphs.push(render_paragraph(&current));
                current.clear();
            }
        } else {
            current.push(line);
        }
    }
    if !current.is_empty() {
        paragraphs.push(render_paragraph(&current));
    }
    paragraphs.join("\n")
}

fn render_paragraph(lines: &[&str]) -> String {
    let mut out = String::from("<p>");
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            out.push_str("<br>");
        }
        out.push_str(&escape_text(line));
    }
    out.push_str("</p>");
    out
}

fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

fn escape_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

// ---------- owned DOM ----------

enum DomNode {
    Element(Box<Elem>),
    Text(String),
}

struct Elem {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<DomNode>,
}

impl Elem {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn set_attr(&mut self, name: &str, value: &str) {
        if let Some(existing) = self.attrs.iter_mut().find(|(key, _)| key == name) {
            existing.1 = value.to_string();
        } else {
            self.attrs.push((name.to_string(), value.to_string()));
        }
    }

    fn remove_attr(&mut self, name: &str) {
        self.attrs.retain(|(key, _)| key != name);
    }

    fn has_class_token(&self, token: &str) -> bool {
        self.attr("class")
            .is_some_and(|class| class.split_ascii_whitespace().any(|c| c == token))
    }

    fn is_quoted_toggle(&self) -> bool {
        self.name == "details" && self.has_class_token("quoted-toggle")
    }
}

fn convert_node(node: ego_tree::NodeRef<'_, scraper::Node>, depth: usize) -> Option<DomNode> {
    match node.value() {
        scraper::Node::Element(element) => {
            let name = element.name.local.to_string();
            let attrs: Vec<(String, String)> = element
                .attrs
                .iter()
                .map(|(key, value)| (key.local.to_string(), value.to_string()))
                .collect();
            let children = if depth >= MAX_DEPTH {
                Vec::new()
            } else {
                node.children()
                    .filter_map(|child| convert_node(child, depth + 1))
                    .collect()
            };
            Some(DomNode::Element(Box::new(Elem {
                name,
                attrs,
                children,
            })))
        }
        scraper::Node::Text(text) => Some(DomNode::Text(text.text.to_string())),
        _ => None,
    }
}

fn write_node(out: &mut String, node: &DomNode) {
    match node {
        DomNode::Text(text) => out.push_str(&escape_text(text)),
        DomNode::Element(elem) => {
            out.push('<');
            out.push_str(&elem.name);
            for (key, value) in &elem.attrs {
                out.push(' ');
                out.push_str(key);
                out.push_str("=\"");
                out.push_str(&escape_attr(value));
                out.push('"');
            }
            out.push('>');
            if is_void_element(&elem.name) {
                return;
            }
            if elem.name == "style" {
                // Style content is raw text; the CSS filter guarantees no
                // '<' survives, so it cannot break out of the element.
                for child in &elem.children {
                    if let DomNode::Text(text) = child {
                        out.push_str(text);
                    } else {
                        write_node(out, child);
                    }
                }
            } else {
                for child in &elem.children {
                    write_node(out, child);
                }
            }
            out.push_str("</");
            out.push_str(&elem.name);
            out.push('>');
        }
    }
}

fn is_void_element(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

// ---------- pass 1: removals ----------

fn remove_unwanted(nodes: &mut Vec<DomNode>) {
    nodes.retain_mut(|node| match node {
        DomNode::Element(elem) => {
            if elem.name == "title" {
                return false;
            }
            if elem.name == "img" && is_tracker_image(elem) {
                return false;
            }
            if is_hidden_preheader(elem) {
                return false;
            }
            remove_unwanted(&mut elem.children);
            true
        }
        DomNode::Text(_) => true,
    });
}

fn parse_dimension_px(value: &str) -> Option<f64> {
    let trimmed = value.trim();
    let numeric = match trimmed.len().checked_sub(2) {
        Some(_)
            if trimmed.is_char_boundary(trimmed.len() - 2)
                && trimmed[trimmed.len() - 2..].eq_ignore_ascii_case("px") =>
        {
            trimmed[..trimmed.len() - 2].trim_end()
        }
        _ => trimmed,
    };
    if numeric.is_empty() {
        return None;
    }
    let parsed: f64 = numeric.parse().ok()?;
    if parsed.is_finite() && parsed >= 0.0 {
        Some(parsed)
    } else {
        None
    }
}

fn style_hides_image(style: &str) -> bool {
    for declaration in style.split(';') {
        let Some((prop, value)) = declaration.split_once(':') else {
            continue;
        };
        let prop = prop.trim().to_ascii_lowercase();
        let value = value
            .trim()
            .to_ascii_lowercase()
            .replace(char::is_whitespace, "");
        let value = value.strip_suffix("!important").unwrap_or(&value).trim();
        match prop.as_str() {
            "display" if value == "none" => return true,
            "visibility" if value == "hidden" || value == "collapse" => return true,
            "opacity" if value.parse::<f64>().is_ok_and(|opacity| opacity <= 0.0) => {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn is_tracker_image(elem: &Elem) -> bool {
    if style_hides_image(elem.attr("style").unwrap_or("")) {
        return true;
    }
    let Some(width) = elem.attr("width").and_then(parse_dimension_px) else {
        return false;
    };
    let Some(height) = elem.attr("height").and_then(parse_dimension_px) else {
        return false;
    };
    width <= 1.0 && height <= 1.0
}

fn is_hidden_preheader(elem: &Elem) -> bool {
    // Upstream selectors: .preheader, .preheaderText, [class*="preheader"].
    // The substring selector covers the two class selectors, so a single
    // case-sensitive contains check is equivalent.
    let class_matches = elem
        .attr("class")
        .is_some_and(|class| class.contains("preheader"));
    if !class_matches {
        return false;
    }
    let style = elem.attr("style").unwrap_or("");
    PREHEADER_HIDDEN_STYLES
        .iter()
        .any(|needle| style.contains(needle))
}

// ---------- pass 2: cleanup ----------

fn cleanup_pass(nodes: &mut [DomNode], parent_is_quoted_toggle: bool) {
    for node in nodes.iter_mut() {
        if let DomNode::Element(elem) = node {
            cleanup_element(elem, parent_is_quoted_toggle);
            let is_toggle = elem.is_quoted_toggle();
            cleanup_pass(&mut elem.children, is_toggle);
        }
    }
}

fn cleanup_element(elem: &mut Elem, parent_is_quoted_toggle: bool) {
    if elem.name == "style" {
        let css: String = elem
            .children
            .iter()
            .filter_map(|child| match child {
                DomNode::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        let filtered = filter_css_stylesheet(&css);
        elem.children = if filtered.is_empty() {
            Vec::new()
        } else {
            vec![DomNode::Text(filtered)]
        };
    }

    // Style attribute filtering, with exact-string grandfathering for the
    // two structural styles our collapse pass generates (details toggle
    // margin, summary cursor). The grandfathered values are constants, so
    // an attacker gains nothing beyond those fixed harmless declarations,
    // and re-sanitization stays byte-stable.
    let structural_style_ok = (elem.is_quoted_toggle()
        && elem
            .attr("style")
            .is_some_and(|value| value.trim() == "margin-top:1em;"))
        || (elem.name == "summary"
            && parent_is_quoted_toggle
            && elem
                .attr("style")
                .is_some_and(|value| value.trim() == "cursor:pointer;"));
    if !structural_style_ok {
        if let Some(style) = elem.attr("style").map(str::to_owned) {
            let filtered = filter_style_attribute(&style);
            if filtered.is_empty() {
                elem.remove_attr("style");
            } else {
                elem.set_attr("style", &filtered);
            }
        }
    }

    // Scheme scrub: data: is allowed only on img src. javascript: and
    // vbscript: never survive (ammonia already enforces this; belt and
    // braces for anything it passed through).
    let url_attrs: Vec<String> = elem
        .attrs
        .iter()
        .filter(|(key, _)| key == "href" || key == "src")
        .map(|(key, _)| key.clone())
        .collect();
    for key in url_attrs {
        let value = elem.attr(&key).unwrap_or("").to_string();
        let lowered = value
            .trim_start_matches(|c: char| c <= ' ')
            .to_ascii_lowercase();
        let banned = lowered.starts_with("javascript:")
            || lowered.starts_with("vbscript:")
            || (lowered.starts_with("data:") && !(elem.name == "img" && key == "src"));
        if banned {
            elem.remove_attr(&key);
        }
    }

    if elem.name == "a" {
        elem.set_attr("target", "_blank");
        elem.set_attr("rel", "noopener noreferrer");
    }
}

// ---------- pass 3: quote collapsing ----------

fn collapse_quotes(nodes: &mut Vec<DomNode>) {
    collapse_list(nodes, false);
}

fn collapse_list(nodes: &mut Vec<DomNode>, inside_toggle: bool) {
    let taken: Vec<DomNode> = std::mem::take(nodes);
    let mut out: Vec<DomNode> = Vec::with_capacity(taken.len());
    for node in taken {
        match node {
            DomNode::Element(mut elem) => {
                let is_toggle = elem.is_quoted_toggle();
                let inside = inside_toggle || is_toggle;
                let matches_quote =
                    elem.name == "blockquote" || elem.has_class_token("gmail_quote");
                if !inside && matches_quote {
                    let inner = std::mem::take(&mut elem.children);
                    let mut children = vec![DomNode::Element(Box::new(Elem {
                        name: "summary".to_string(),
                        attrs: vec![
                            ("style".to_string(), "cursor:pointer;".to_string()),
                            ("data-theme-color".to_string(), "muted".to_string()),
                        ],
                        children: vec![DomNode::Text("Show quoted text".to_string())],
                    }))];
                    children.extend(inner);
                    out.push(DomNode::Element(Box::new(Elem {
                        name: "details".to_string(),
                        attrs: vec![
                            ("class".to_string(), "quoted-toggle".to_string()),
                            ("style".to_string(), "margin-top:1em;".to_string()),
                        ],
                        children,
                    })));
                } else {
                    collapse_list(&mut elem.children, inside);
                    out.push(DomNode::Element(elem));
                }
            }
            other => out.push(other),
        }
    }
    *nodes = out;
}

// ---------- stats ----------

struct Stats {
    has_remote_images: bool,
    cids: Vec<String>,
}

fn collect_stats(nodes: &[DomNode], stats: &mut Stats) {
    for node in nodes {
        if let DomNode::Element(elem) = node {
            if elem.name == "img" {
                if let Some(src) = elem.attr("src") {
                    let trimmed = src.trim_start_matches(|c: char| c <= ' ');
                    let has_scheme = |scheme: &str| {
                        // .get(): byte-slicing a non-ASCII src at scheme.len()
                        // panics on non-char-boundary (panic=abort in release
                        // => one crafted mail kills the app, audit R2 P0).
                        trimmed
                            .get(..scheme.len())
                            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
                    };
                    if has_scheme("http://") || has_scheme("https://") {
                        stats.has_remote_images = true;
                    } else if has_scheme("cid:") {
                        // Preserve the original case of the identifier.
                        let cid = trimmed[4..].trim();
                        if !cid.is_empty() && !stats.cids.iter().any(|seen| seen == cid) {
                            stats.cids.push(cid.to_string());
                        }
                    }
                }
            }
            collect_stats(&elem.children, stats);
        }
    }
}

// ---------- CSS filtering ----------

fn filter_style_attribute(style: &str) -> String {
    let declarations = filter_declarations(style);
    declarations
        .iter()
        .map(|(prop, value)| format!("{prop}:{value}"))
        .collect::<Vec<String>>()
        .join("; ")
}

/// Parses a declaration block (the inside of a rule or a style attribute)
/// and keeps only allowlisted, safe declarations. "!important" suffixes
/// are stripped (conservative normalization).
fn filter_declarations(block: &str) -> Vec<(String, String)> {
    let mut kept = Vec::new();
    for declaration in split_declarations(block) {
        let Some((prop_raw, value_raw)) = declaration.split_once(':') else {
            continue;
        };
        let prop = prop_raw.trim().to_ascii_lowercase();
        if !ALLOWED_CSS_PROPERTIES.contains(&prop.as_str()) {
            continue;
        }
        let mut value = value_raw.trim().to_string();
        if let Some(stripped) = strip_important(&value) {
            value = stripped;
        }
        if value.is_empty() || !css_value_is_safe(&value) {
            continue;
        }
        kept.push((prop, value));
    }
    kept
}

fn strip_important(value: &str) -> Option<String> {
    let lowered = value.to_ascii_lowercase();
    if let Some(pos) = lowered.rfind("!important") {
        let head = value[..pos].trim_end().to_string();
        let tail = value[pos + "!important".len()..].trim();
        if tail.is_empty() {
            return Some(head);
        }
    }
    None
}

fn css_value_is_safe(value: &str) -> bool {
    if value.contains('<') || value.contains('>') || value.contains('@') {
        return false;
    }
    // CSS backslash escapes can spell banned tokens (u\72l( -> url()).
    // Reject them outright instead of trying to decode every escape form.
    if value.contains('\\') {
        return false;
    }
    let lowered = value.to_ascii_lowercase();
    if BANNED_CSS_VALUE_SUBSTRINGS
        .iter()
        .any(|banned| lowered.contains(banned))
    {
        return false;
    }
    // Unbalanced parentheses or quotes mean the value is malformed (or is
    // trying to smuggle the next declaration); drop it.
    let mut depth: i32 = 0;
    let mut quote: Option<char> = None;
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == '\\' {
                    chars.next();
                } else if c == q {
                    quote = None;
                }
            }
            None => match c {
                '"' | '\'' => quote = Some(c),
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth < 0 {
                        return false;
                    }
                }
                _ => {}
            },
        }
    }
    depth == 0 && quote.is_none()
}

/// Splits on top-level semicolons (paren- and quote-aware).
fn split_declarations(block: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut depth: i32 = 0;
    let mut quote: Option<char> = None;
    let mut chars = block.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                current.push(c);
                if c == '\\' {
                    if let Some(escaped) = chars.next() {
                        current.push(escaped);
                    }
                } else if c == q {
                    quote = None;
                }
            }
            None => match c {
                '"' | '\'' => {
                    quote = Some(c);
                    current.push(c);
                }
                '(' => {
                    depth += 1;
                    current.push(c);
                }
                ')' => {
                    depth -= 1;
                    current.push(c);
                }
                ';' if depth <= 0 => {
                    parts.push(std::mem::take(&mut current));
                }
                _ => current.push(c),
            },
        }
    }
    if !current.trim().is_empty() {
        parts.push(current);
    }
    parts
}

fn strip_css_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let bytes: Vec<char> = css.chars().collect();
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        match quote {
            Some(q) => {
                out.push(c);
                if c == '\\' && i + 1 < bytes.len() {
                    out.push(bytes[i + 1]);
                    i += 2;
                    continue;
                }
                if c == q {
                    quote = None;
                }
                i += 1;
            }
            None => {
                if c == '"' || c == '\'' {
                    quote = Some(c);
                    out.push(c);
                    i += 1;
                } else if c == '/' && bytes.get(i + 1) == Some(&'*') {
                    // Skip to closing marker (or EOF for unterminated).
                    i += 2;
                    while i < bytes.len() {
                        if bytes[i] == '*' && bytes.get(i + 1) == Some(&'/') {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                } else {
                    out.push(c);
                    i += 1;
                }
            }
        }
    }
    out
}

/// Filters a whole stylesheet: drops every at-rule (import, keyframes,
/// media, font-face, ...), keeps rules whose declarations survive the
/// allowlist, in deterministic "selector{prop:value;...}" form.
fn filter_css_stylesheet(css: &str) -> String {
    let cleaned = strip_css_comments(css);
    let chars: Vec<char> = cleaned.chars().collect();
    let mut rules: Vec<String> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        if chars[i] == '@' {
            i = skip_at_rule(&chars, i);
            continue;
        }
        // Read selector up to '{'.
        let selector_start = i;
        while i < chars.len() && chars[i] != '{' && chars[i] != '}' && chars[i] != ';' {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        if chars[i] != '{' {
            i += 1; // malformed chunk; skip the delimiter and resync
            continue;
        }
        let selector_raw: String = chars[selector_start..i].iter().collect();
        i += 1; // consume '{'
        let (block, next, closed) = read_block(&chars, i);
        i = next;
        if !closed {
            break;
        }
        let selector = selector_raw
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if selector.is_empty()
            || selector.contains('<')
            || selector.contains('@')
            || selector.to_ascii_lowercase().contains("expression(")
        {
            continue;
        }
        if block.contains('{') {
            // Nested rules are dropped wholesale (conservative).
            continue;
        }
        let declarations = filter_declarations(&block);
        if declarations.is_empty() {
            continue;
        }
        let body = declarations
            .iter()
            .map(|(prop, value)| format!("{prop}:{value}"))
            .collect::<Vec<String>>()
            .join(";");
        rules.push(format!("{selector}{{{body}}}"));
    }
    let joined = rules.join("\n");
    // Final safety net: filtered CSS must never contain '<' (it would be
    // serialized as raw style text).
    match joined.find('<') {
        Some(pos) => joined[..pos].trim_end().to_string(),
        None => joined,
    }
}

/// Skips one at-rule starting at the '@' at index start: either a
/// semicolon-terminated statement or a balanced-brace block.
/// Returns the index just past the rule.
fn skip_at_rule(chars: &[char], start: usize) -> usize {
    let mut i = start + 1;
    while i < chars.len() {
        match chars[i] {
            ';' => return i + 1,
            '{' => {
                let (_, next, _) = read_block(chars, i + 1);
                return next;
            }
            _ => i += 1,
        }
    }
    i
}

/// Reads a brace block whose opening brace was just consumed. Returns the
/// inner text, the index just past the matching close (or EOF), and
/// whether a matching close was found.
fn read_block(chars: &[char], start: usize) -> (String, usize, bool) {
    let mut depth: i32 = 1;
    let mut i = start;
    let mut inner = String::new();
    while i < chars.len() {
        match chars[i] {
            '{' => {
                depth += 1;
                inner.push(chars[i]);
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return (inner, i + 1, true);
                }
                inner.push(chars[i]);
            }
            c => inner.push(c),
        }
        i += 1;
    }
    (inner, i, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(html: &str) -> SanitizedEmail {
        preprocess_email_html(html).expect("sanitize")
    }

    #[test]
    fn script_and_event_handlers_stripped() {
        let out = clean("<p onclick=\"x()\">hi</p><script>alert(1)</script><img src=\"x.png\" onerror=\"alert(2)\">");
        assert!(!out.html.contains("<script"), "{}", out.html);
        assert!(!out.html.contains("onclick"), "{}", out.html);
        assert!(!out.html.contains("onerror"), "{}", out.html);
        assert!(!out.html.contains("alert"), "{}", out.html);
        assert!(out.html.contains("hi"), "{}", out.html);
    }

    #[test]
    fn dangerous_tags_removed() {
        let out = clean("<iframe src=\"https://evil.example\"></iframe><form action=\"https://evil.example\"><input name=\"q\"><button>go</button></form><object data=\"x\"></object><embed src=\"x\">after");
        assert!(!out.html.contains("<iframe"), "{}", out.html);
        assert!(!out.html.contains("<form"), "{}", out.html);
        assert!(!out.html.contains("<input"), "{}", out.html);
        assert!(!out.html.contains("<button"), "{}", out.html);
        assert!(!out.html.contains("<object"), "{}", out.html);
        assert!(out.html.contains("after"), "{}", out.html);
    }

    #[test]
    fn javascript_and_data_hrefs_removed_but_img_data_kept() {
        let out = clean("<a href=\"javascript:alert(1)\">x</a><a href=\"data:text/html;base64,PHNjcmlwdD4=\">y</a><img src=\"data:image/png;base64,iVBORw0KGgo=\">");
        assert!(!out.html.contains("javascript:"), "{}", out.html);
        assert!(!out.html.contains("data:text/html"), "{}", out.html);
        assert!(
            out.html.contains("data:image/png;base64,iVBORw0KGgo="),
            "{}",
            out.html
        );
    }

    #[test]
    fn tracker_pixels_removed() {
        let out = clean("<p>a</p><img src=\"https://t.example/p.gif\" width=\"1\" height=\"1\"><img src=\"https://t.example/q.gif\" width=\"0\" height=\"0\"><img src=\"https://t.example/big.gif\" width=\"2\" height=\"1\">");
        assert!(!out.html.contains("p.gif"), "{}", out.html);
        assert!(!out.html.contains("q.gif"), "{}", out.html);
        assert!(out.html.contains("big.gif"), "{}", out.html);
        // The only surviving remote image is the 2x1 (not a tracker).
        assert!(out.has_remote_images);
    }

    #[test]
    fn tracker_pixels_numeric_dimensions_and_hidden_styles_removed() {
        let out = clean(
            "<img src=\"https://t.example/decimal.gif\" width=\"1.0\" height=\"1\">\
             <img src=\"https://t.example/space.gif\" width=\" 1\" height=\" 1\">\
             <img src=\"https://t.example/px.gif\" width=\"1px\" height=\"1PX\">\
             <img src=\"https://t.example/frac.gif\" width=\"0.5\" height=\"0.5\">\
             <img src=\"https://t.example/none.gif\" style=\"display:none\">\
             <img src=\"https://t.example/space-none.gif\" style=\"display: none !important\">\
             <img src=\"https://t.example/vis.gif\" style=\"color:red; visibility: hidden\">\
             <img src=\"https://t.example/transparent.gif\" style=\"opacity: 0\">\
             <img src=\"https://t.example/big.gif\" width=\"2\" height=\"1\">\
             <img src=\"https://t.example/big-hidden.gif\" width=\"2\" height=\"2\" style=\"opacity:1\">",
        );
        for tracker in [
            "decimal.gif",
            "space.gif",
            "px.gif",
            "frac.gif",
            "none.gif",
            "space-none.gif",
            "vis.gif",
            "transparent.gif",
        ] {
            assert!(
                !out.html.contains(tracker),
                "{tracker} survived: {}",
                out.html
            );
        }
        assert!(out.html.contains("big.gif"), "{}", out.html);
        assert!(out.html.contains("big-hidden.gif"), "{}", out.html);
    }

    #[test]
    fn hidden_preheaders_removed_visible_kept() {
        let out = clean("<div class=\"preheader\" style=\"display:none\">secret preview</div><div class=\"preheader\" style=\"color:red\">visible preview</div><span class=\"preheaderText\" style=\"font-size: 0\">hidden2</span><span class=\"xpreheaderx\" style=\"opacity:0\">hidden3</span>");
        assert!(!out.html.contains("secret preview"), "{}", out.html);
        assert!(!out.html.contains("hidden2"), "{}", out.html);
        assert!(!out.html.contains("hidden3"), "{}", out.html);
        assert!(out.html.contains("visible preview"), "{}", out.html);
    }

    #[test]
    fn blockquotes_collapse_outermost_only() {
        let out = clean("<p>top</p><blockquote>outer <blockquote>inner</blockquote></blockquote>");
        assert_eq!(out.html.matches("quoted-toggle").count(), 1, "{}", out.html);
        assert!(out.html.contains("<summary"), "{}", out.html);
        assert!(out.html.contains("Show quoted text"), "{}", out.html);
        assert!(
            out.html.contains("<blockquote>inner</blockquote>"),
            "{}",
            out.html
        );
    }

    #[test]
    fn non_ascii_img_src_does_not_panic() {
        // Audit R2 P0: byte-slicing src at scheme length panicked
        // (panic=abort) on multibyte prefixes.
        for src in ["éééééé", "€€€€", "日本語テストです", "éééééépic"] {
            let out = clean(&format!("<img src=\"{src}\">"));
            assert!(!out.has_remote_images, "{src}: {out:?}");
        }
        assert!(clean("<img src=\"HTTPS://example.com/x.png\">").has_remote_images);
        assert!(clean("<img src=\"http://example.com/x.png\">").has_remote_images);
        let cid = clean("<img src=\"cid:logo123\">");
        assert!(
            cid.attachment_cids.iter().any(|c| c == "logo123"),
            "{cid:?}"
        );
    }

    #[test]
    fn gmail_quote_collapses_and_existing_toggle_skipped() {
        let out = clean("<div class=\"gmail_quote\">quoted</div>");
        assert_eq!(out.html.matches("quoted-toggle").count(), 1, "{}", out.html);
        let again = clean("<details class=\"quoted-toggle\" style=\"margin-top:1em;\"><summary style=\"cursor:pointer;\" data-theme-color=\"muted\">Show quoted text</summary><blockquote>q</blockquote></details>");
        assert_eq!(
            again.html.matches("quoted-toggle").count(),
            1,
            "{}",
            again.html
        );
        assert!(
            again.html.contains("<blockquote>q</blockquote>"),
            "{}",
            again.html
        );
    }

    #[test]
    fn anchors_get_blank_target_and_rel() {
        let out = clean("<a href=\"https://example.com\" target=\"_self\" rel=\"opener\">x</a><a href=\"https://example.com/2\">y</a>");
        assert!(out.html.contains("target=\"_blank\""), "{}", out.html);
        assert!(
            out.html.contains("rel=\"noopener noreferrer\""),
            "{}",
            out.html
        );
        assert!(!out.html.contains("_self"), "{}", out.html);
    }

    #[test]
    fn style_element_css_filtered() {
        let out = clean("<style>@import url(https://evil.example/x.css); .a{color:red;background-image:url(https://evil.example/bg.png);width:expression(alert(1))} @keyframes spin{from{margin:0}}</style><p class=\"a\">x</p>");
        assert!(!out.html.contains("@import"), "{}", out.html);
        assert!(!out.html.contains("url("), "{}", out.html);
        assert!(!out.html.contains("expression("), "{}", out.html);
        assert!(!out.html.contains("@keyframes"), "{}", out.html);
        assert!(out.html.contains("color:red"), "{}", out.html);
    }

    #[test]
    fn style_attribute_filtered() {
        let out = clean(
            "<p style=\"color:red;background-color:url(javascript:alert(1));position:fixed\">x</p>",
        );
        assert!(out.html.contains("color:red"), "{}", out.html);
        assert!(!out.html.contains("url("), "{}", out.html);
        assert!(!out.html.contains("position"), "{}", out.html);
    }

    #[test]
    fn css_backslash_escapes_rejected_in_style_attributes_and_blocks() {
        let attr = clean(
            "<p style=\"color:red;background-color:u\\72l(https://evil.example/x)\">\
             <span style=\"background-color:\\75rl(https://evil.example/y);color:blue\">y</span></p>",
        );
        assert!(!attr.html.contains('\\'), "{}", attr.html);
        assert!(!attr.html.contains("evil.example"), "{}", attr.html);
        assert!(attr.html.contains("color:red"), "{}", attr.html);
        assert!(attr.html.contains("color:blue"), "{}", attr.html);

        let block = clean(
            "<style>.a{background-color:u\\72l(https://evil.example/x);color:green}\
             .b{background-color:\\75rl(https://evil.example/y);margin:0}</style><p class=\"a b\">z</p>",
        );
        assert!(!block.html.contains('\\'), "{}", block.html);
        assert!(!block.html.contains("evil.example"), "{}", block.html);
        assert!(block.html.contains("color:green"), "{}", block.html);
        assert!(block.html.contains("margin:0"), "{}", block.html);
    }

    #[test]
    fn tables_and_attributes_survive() {
        let out = clean("<table cellpadding=\"4\" cellspacing=\"0\" border=\"0\"><tr><td align=\"center\" bgcolor=\"#eeeeee\" colspan=\"2\" valign=\"top\" width=\"200\">cell</td></tr></table>");
        for needle in [
            "cellpadding=\"4\"",
            "cellspacing=\"0\"",
            "border=\"0\"",
            "align=\"center\"",
            "bgcolor=\"#eeeeee\"",
            "colspan=\"2\"",
            "valign=\"top\"",
            "width=\"200\"",
        ] {
            assert!(
                out.html.contains(needle),
                "missing {needle} in {}",
                out.html
            );
        }
    }

    #[test]
    fn title_removed_and_utf8_intact() {
        let out = clean("<html><head><title>Hidden Title</title></head><body><p>café — naïve résumé \u{1f600}</p></body></html>");
        assert!(!out.html.contains("Hidden Title"), "{}", out.html);
        assert!(!out.html.contains("title"), "{}", out.html);
        assert!(
            out.html.contains("café — naïve résumé \u{1f600}"),
            "{}",
            out.html
        );
    }

    #[test]
    fn remote_images_and_cids_collected() {
        let out = clean("<img src=\"cid:logo-1\"><img src=\"https://cdn.example/a.png\"><img src=\"cid:logo-1\"><img src=\"CID:chart-2\">");
        assert!(out.has_remote_images);
        assert_eq!(out.attachment_cids, vec!["logo-1", "chart-2"]);
    }

    #[test]
    fn plain_text_detection_and_wrapping() {
        assert!(is_plain_text(""));
        assert!(is_plain_text("hello < world and 2 < 3"));
        assert!(is_plain_text("see <3 notes"));
        assert!(!is_plain_text("<p>hi</p>"));
        assert!(!is_plain_text("text </div> more"));
        assert!(!is_plain_text("<!-- hi -->"));
        let wrapped = wrap_plain_text("one <two>\nline2\n\nsecond & para");
        assert_eq!(
            wrapped,
            "<p>one &lt;two&gt;<br>line2</p>\n<p>second &amp; para</p>"
        );
        assert_eq!(wrap_plain_text(""), "");
        assert_eq!(wrap_plain_text("  \n\n "), "");
    }

    #[test]
    fn idempotence_on_inline_corpus() {
        let corpus = [
            "<p>Hello <b>world</b> <a href=\"https://example.com/?a=1&b=2\">link</a></p>",
            "<blockquote>quoted <a href=\"mailto:x@example.com\">mail</a></blockquote><p style=\"color:blue\">after</p>",
            "<style>p{margin:0;color:#111}</style><table><tr><td colspan=\"2\">c</td></tr></table>",
        ];
        for input in corpus {
            let once = clean(input);
            let twice = clean(&once.html);
            assert_eq!(once.html, twice.html, "not idempotent for {input}");
        }
    }
}
