use serde::{Deserialize, Serialize};

/// A marker attached to a parsed message. Mirrors the upstream tag object in
/// ParsedMessage: an "id", a display "name", and a "type" discriminator such
/// as "label", "system", or "category".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tag {
    /// Stable tag identifier, for example "INBOX" or a custom label id.
    pub id: String,
    /// Human-readable display name.
    pub name: String,
    /// Tag kind: "label", "system", or "category" upstream.
    #[serde(rename = "type")]
    pub r#type: String,
}

impl Tag {
    /// Creates a system tag with the given id and name.
    pub fn system(id: impl Into<String>, name: impl Into<String>) -> Self {
        Tag {
            id: id.into(),
            name: name.into(),
            r#type: "system".to_string(),
        }
    }

    /// Creates a user label tag with the given id and name.
    pub fn label(id: impl Into<String>, name: impl Into<String>) -> Self {
        Tag {
            id: id.into(),
            name: name.into(),
            r#type: "label".to_string(),
        }
    }
}

/// Minimal label reference used on thread responses and list summaries:
/// upstream sends only an "id" and a "name" in those payloads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabelRef {
    /// Stable label identifier.
    pub id: String,
    /// Human-readable display name.
    pub name: String,
}

/// Alias matching the role of LabelRef on thread payloads.
pub type ThreadLabel = LabelRef;

impl LabelRef {
    /// Creates a label reference from an id and a display name.
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        LabelRef {
            id: id.into(),
            name: name.into(),
        }
    }
}

/// Color pair for a user label, matching upstream label colors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabelColor {
    /// CSS background color for the label chip.
    pub background_color: String,
    /// CSS text color for the label chip.
    pub text_color: String,
}

/// Full user label as returned by label listing endpoints. Unlike LabelRef,
/// this carries the upstream "type", optional color, optional sub-labels,
/// and an optional message count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Label {
    /// Stable label identifier.
    pub id: String,
    /// Human-readable display name.
    pub name: String,
    /// Optional colors for rendering the label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<LabelColor>,
    /// Label kind upstream, for example "user" or "system".
    #[serde(rename = "type", default = "default_label_type")]
    pub r#type: String,
    /// Optional nested sub-labels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<Label>>,
    /// Optional number of messages carrying this label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
}

fn default_label_type() -> String {
    "user".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_serializes_type_field() {
        let tag = Tag::system("INBOX", "Inbox");
        let json = serde_json::to_string(&tag).expect("serialize tag");
        assert_eq!(json, r#"{"id":"INBOX","name":"Inbox","type":"system"}"#);
        let back: Tag = serde_json::from_str(&json).expect("deserialize tag");
        assert_eq!(back, tag);
        assert_eq!(Tag::label("l1", "Work").r#type, "label");
    }

    #[test]
    fn label_ref_is_id_and_name_only() {
        let label = LabelRef::new("INBOX", "Inbox");
        let json = serde_json::to_string(&label).expect("serialize label ref");
        assert_eq!(json, r#"{"id":"INBOX","name":"Inbox"}"#);
    }

    #[test]
    fn label_optional_fields_omitted() {
        let label = Label {
            id: "l1".to_string(),
            name: "Work".to_string(),
            color: None,
            r#type: "user".to_string(),
            labels: None,
            count: None,
        };
        let json = serde_json::to_string(&label).expect("serialize label");
        assert!(!json.contains("color"), "{json}");
        assert!(!json.contains("count"), "{json}");
        assert!(json.contains("\"type\":\"user\""), "{json}");
    }
}
