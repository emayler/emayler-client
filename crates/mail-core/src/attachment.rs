use serde::{Deserialize, Serialize};

/// A single MIME header name/value pair on an attachment. Upstream models
/// both fields as nullable strings, so `None` serializes as JSON `null`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeaderPair {
    /// Header name, or `None` for a null header name upstream.
    #[serde(default)]
    pub name: Option<String>,
    /// Header value, or `None` for a null header value upstream.
    #[serde(default)]
    pub value: Option<String>,
}

/// A file attachment on a parsed message. The payload "body" is base64 text,
/// matching upstream, and "mimeType" is the attachment media type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    /// Stable attachment identifier within its message.
    pub attachment_id: String,
    /// Original filename.
    pub filename: String,
    /// MIME media type, serialized as "mimeType".
    pub mime_type: String,
    /// Size of the decoded attachment in bytes.
    pub size: u64,
    /// Base64-encoded attachment body.
    pub body: String,
    /// MIME headers carried by this attachment part.
    #[serde(default)]
    pub headers: Vec<HeaderPair>,
}

/// A serialized file used by draft creation and outgoing messages. Mirrors
/// upstream serializedFileSchema: name, type, size, lastModified, base64.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftAttachment {
    /// Original filename.
    pub name: String,
    /// MIME media type of the file.
    #[serde(rename = "type")]
    pub r#type: String,
    /// Size of the file in bytes.
    pub size: u64,
    /// Last-modified timestamp in milliseconds since the Unix epoch.
    pub last_modified: u64,
    /// Base64-encoded file contents.
    pub base64: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_uses_mime_type_camel_case() {
        let attachment = Attachment {
            attachment_id: "att-1".to_string(),
            filename: "report.pdf".to_string(),
            mime_type: "application/pdf".to_string(),
            size: 42,
            body: "aGVsbG8=".to_string(),
            headers: vec![HeaderPair {
                name: Some("Content-ID".to_string()),
                value: Some("<cid-1>".to_string()),
            }],
        };
        let json = serde_json::to_string(&attachment).expect("serialize attachment");
        assert!(json.contains("\"mimeType\":\"application/pdf\""), "{json}");
        assert!(json.contains("\"attachmentId\":\"att-1\""), "{json}");
        assert!(!json.contains("mime_type"), "{json}");
        let back: Attachment = serde_json::from_str(&json).expect("deserialize attachment");
        assert_eq!(back, attachment);
    }

    #[test]
    fn header_pair_nulls_are_serialized() {
        let pair = HeaderPair {
            name: None,
            value: None,
        };
        let json = serde_json::to_string(&pair).expect("serialize header pair");
        assert_eq!(json, r#"{"name":null,"value":null}"#);
    }

    #[test]
    fn draft_attachment_round_trip_camel_case() {
        let file = DraftAttachment {
            name: "a.txt".to_string(),
            r#type: "text/plain".to_string(),
            size: 5,
            last_modified: 123,
            base64: "aGVsbG8=".to_string(),
        };
        let json = serde_json::to_string(&file).expect("serialize draft attachment");
        assert!(json.contains("\"lastModified\":123"), "{json}");
        assert!(json.contains("\"type\":\"text/plain\""), "{json}");
        let back: DraftAttachment =
            serde_json::from_str(&json).expect("deserialize draft attachment");
        assert_eq!(back, file);
    }
}
