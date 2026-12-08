//! Database record-id placeholder kept for compatibility during migration.

use serde::{Deserialize, Serialize};

/// Database Thing type placeholder (for compatibility during migration)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct Thing {
    pub tb: String,
    pub id: String,
}

impl Thing {
    pub fn to_raw(&self) -> String {
        self.id.clone()
    }
}

impl<T: Into<String>, U: Into<String>> From<(T, U)> for Thing {
    fn from((tb, id): (T, U)) -> Self {
        Self {
            tb: tb.into(),
            id: id.into(),
        }
    }
}

impl std::fmt::Display for Thing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.tb, self.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thing_from_tuple() {
        let thing = Thing::from(("tasks", "123"));
        assert_eq!(thing.tb, "tasks");
        assert_eq!(thing.id, "123");
    }

    #[test]
    fn thing_to_raw() {
        let thing = Thing {
            tb: "tasks".to_string(),
            id: "xyz".to_string(),
        };
        assert_eq!(thing.to_raw(), "xyz");
    }

    #[test]
    fn thing_display() {
        let thing = Thing {
            tb: "tasks".to_string(),
            id: "123".to_string(),
        };
        assert_eq!(thing.to_string(), "tasks:123");
    }
}
