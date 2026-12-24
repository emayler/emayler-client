use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::CoreError;

/// A mail category. Ids serialize to the exact upstream strings ("All Mail"
/// keeps its space), matching mailCategorySchema in upstream schemas.ts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Category {
    /// Important mail.
    Important,
    /// All mail (the upstream default category).
    #[default]
    AllMail,
    /// Personal mail.
    Personal,
    /// Promotions mail.
    Promotions,
    /// Updates mail.
    Updates,
    /// Unread mail pseudo-category.
    Unread,
}

impl Category {
    /// All categories in upstream display order.
    pub fn all() -> [Category; 6] {
        [
            Category::Important,
            Category::AllMail,
            Category::Personal,
            Category::Promotions,
            Category::Updates,
            Category::Unread,
        ]
    }

    /// The upstream category id string, for example "All Mail".
    pub fn as_str(&self) -> &'static str {
        match self {
            Category::Important => "Important",
            Category::AllMail => "All Mail",
            Category::Personal => "Personal",
            Category::Promotions => "Promotions",
            Category::Updates => "Updates",
            Category::Unread => "Unread",
        }
    }

    /// Display name. Upstream uses the id itself as the name for every
    /// default category, so this equals as_str().
    pub fn name(&self) -> &'static str {
        self.as_str()
    }

    /// Upstream searchValue query string for this category, preserved for
    /// UI compatibility. The engine translates these is: filters itself.
    pub fn search_value(&self) -> &'static str {
        match self {
            Category::Important => "is:important NOT is:sent NOT is:draft",
            Category::AllMail => "NOT is:draft (is:inbox OR (is:sent AND to:me))",
            Category::Personal => "is:personal NOT is:sent NOT is:draft",
            Category::Promotions => "is:promotions NOT is:sent NOT is:draft",
            Category::Updates => "is:updates NOT is:sent NOT is:draft",
            Category::Unread => "is:unread NOT is:sent NOT is:draft",
        }
    }

    /// Upstream display order (0-based).
    pub fn order(&self) -> u32 {
        match self {
            Category::Important => 0,
            Category::AllMail => 1,
            Category::Personal => 2,
            Category::Promotions => 3,
            Category::Updates => 4,
            Category::Unread => 5,
        }
    }

    /// Whether this is the upstream default category (All Mail).
    pub fn is_default(&self) -> bool {
        matches!(self, Category::AllMail)
    }

    /// Parses a category from its upstream id. Case and surrounding space
    /// are ignored, and "allmail" is accepted as an alias of "All Mail".
    pub fn parse(value: &str) -> Result<Category, CoreError> {
        Category::from_str(value)
    }
}

impl fmt::Display for Category {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Category {
    type Err = CoreError;

    fn from_str(value: &str) -> Result<Category, CoreError> {
        let normalized = value.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "important" => Ok(Category::Important),
            "all mail" | "allmail" | "all_mail" => Ok(Category::AllMail),
            "personal" => Ok(Category::Personal),
            "promotions" => Ok(Category::Promotions),
            "updates" => Ok(Category::Updates),
            "unread" => Ok(Category::Unread),
            _ => Err(CoreError::InvalidInput(format!(
                "unknown category: {value}"
            ))),
        }
    }
}

impl Serialize for Category {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Category {
    fn deserialize<D>(deserializer: D) -> Result<Category, D::Error>
    where
        D: Deserializer<'de>,
    {
        let text = String::deserialize(deserializer)?;
        Category::from_str(&text).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_ids_match_upstream_exactly() {
        assert_eq!(Category::Important.as_str(), "Important");
        assert_eq!(Category::AllMail.as_str(), "All Mail");
        assert_eq!(Category::Personal.as_str(), "Personal");
        assert_eq!(Category::Promotions.as_str(), "Promotions");
        assert_eq!(Category::Updates.as_str(), "Updates");
        assert_eq!(Category::Unread.as_str(), "Unread");
    }

    #[test]
    fn category_serde_and_parse() {
        assert_eq!(
            serde_json::to_string(&Category::AllMail).expect("serialize"),
            "\"All Mail\""
        );
        let parsed: Category = serde_json::from_str("\"All Mail\"").expect("deserialize");
        assert_eq!(parsed, Category::AllMail);
        assert_eq!(
            Category::parse("allmail").expect("parse alias"),
            Category::AllMail
        );
        assert_eq!(
            Category::parse("  PROMOTIONS ").expect("parse"),
            Category::Promotions
        );
        assert!(Category::parse("nope").is_err());
        assert!(Category::AllMail.is_default());
        assert_eq!(Category::default(), Category::AllMail);
        assert_eq!(
            Category::Unread.search_value(),
            "is:unread NOT is:sent NOT is:draft"
        );
        assert_eq!(Category::Important.order(), 0);
    }
}
