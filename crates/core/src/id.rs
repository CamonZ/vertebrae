use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::marker::PhantomData;
use std::str::FromStr;
use uuid::Uuid;

pub mod kind {
    macro_rules! kinds {
        ($($(#[$doc:meta])* $name:ident),* $(,)?) => {
            $(
                $(#[$doc])*
                #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
                pub enum $name {}
            )*
        };
    }

    kinds!(
        Task,
        Workflow,
        WorkflowTransition,
        Step,
        StepExecution,
        TaskRun,
        Project,
        User,
        Artifact,
        Notification,
        SessionLog,
        /// A repository that a project's owner declared. Renaming it or moving
        /// its remote keeps the ID.
        ProjectRepository,
    );
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id<K> {
    uuid: Uuid,
    kind: PhantomData<K>,
}

pub type TaskId = Id<kind::Task>;
pub type WorkflowId = Id<kind::Workflow>;
pub type WorkflowTransitionId = Id<kind::WorkflowTransition>;
pub type StepId = Id<kind::Step>;
pub type StepExecutionId = Id<kind::StepExecution>;
pub type TaskRunId = Id<kind::TaskRun>;
pub type ProjectId = Id<kind::Project>;
pub type UserId = Id<kind::User>;
pub type ArtifactId = Id<kind::Artifact>;
pub type NotificationId = Id<kind::Notification>;
pub type SessionLogId = Id<kind::SessionLog>;
pub type ProjectRepositoryId = Id<kind::ProjectRepository>;

impl<K> Id<K> {
    pub const fn from_uuid(uuid: Uuid) -> Self {
        Self {
            uuid,
            kind: PhantomData,
        }
    }

    pub const fn nil() -> Self {
        Self::from_uuid(Uuid::nil())
    }

    pub fn new_v4() -> Self {
        Self::from_uuid(Uuid::new_v4())
    }

    pub const fn as_uuid(&self) -> &Uuid {
        &self.uuid
    }

    pub fn short(&self) -> String {
        let mut text = self.to_string();
        text.truncate(8);
        text
    }

    #[cfg(any(test, feature = "test-support"))]
    pub const fn from_u128(value: u128) -> Self {
        Self::from_uuid(Uuid::from_u128(value))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fixture(label: &str) -> Self {
        Uuid::parse_str(label).map_or_else(
            |_| Self::from_uuid(Uuid::new_v5(&Uuid::NAMESPACE_OID, label.as_bytes())),
            Self::from_uuid,
        )
    }
}

impl<K> fmt::Debug for Id<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.uuid, f)
    }
}

impl<K> fmt::Display for Id<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.uuid.hyphenated(), f)
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn fixture_id(label: &str) -> String {
    TaskId::fixture(label).to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid id '{0}': expected a UUID")]
pub struct InvalidId(pub String);

impl<K> FromStr for Id<K> {
    type Err = InvalidId;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(value)
            .map(Self::from_uuid)
            .map_err(|_| InvalidId(value.to_string()))
    }
}

impl<K> From<Uuid> for Id<K> {
    fn from(uuid: Uuid) -> Self {
        Self::from_uuid(uuid)
    }
}

impl<K> From<Id<K>> for Uuid {
    fn from(id: Id<K>) -> Self {
        id.uuid
    }
}

impl<K> Serialize for Id<K> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de, K> Deserialize<'de> for Id<K> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = <std::borrow::Cow<'de, str>>::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(feature = "specta")]
impl<K> specta::Type for Id<K> {
    fn inline(
        type_map: &mut specta::TypeCollection,
        generics: specta::Generics,
    ) -> specta::DataType {
        <String as specta::Type>::inline(type_map, generics)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TaskKey {
    prefix: String,
    number: u32,
}

impl TaskKey {
    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    pub fn number(&self) -> u32 {
        self.number
    }
}

impl fmt::Display for TaskKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}", self.prefix, self.number)
    }
}

impl Serialize for TaskKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for TaskKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = <std::borrow::Cow<'de, str>>::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(feature = "specta")]
impl specta::Type for TaskKey {
    fn inline(
        type_map: &mut specta::TypeCollection,
        generics: specta::Generics,
    ) -> specta::DataType {
        <String as specta::Type>::inline(type_map, generics)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid task key '{0}': expected PREFIX-NUMBER such as VTB-1")]
pub struct InvalidTaskKey(pub String);

impl FromStr for TaskKey {
    type Err = InvalidTaskKey;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let invalid = || InvalidTaskKey(value.to_string());
        let (prefix, number) = value.split_once('-').ok_or_else(invalid)?;
        let mut chars = prefix.chars();
        let prefix_ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric())
            && prefix.len() <= 10;
        let number_ok = number.len() <= 9
            && number.starts_with(|c: char| ('1'..='9').contains(&c))
            && number.chars().all(|c| c.is_ascii_digit());
        if !(prefix_ok && number_ok) {
            return Err(invalid());
        }
        Ok(Self {
            prefix: prefix.to_ascii_uppercase(),
            number: number.parse().map_err(|_| invalid())?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskRef {
    Id(TaskId),
    Key(TaskKey),
    ShortId(String),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "invalid task reference '{0}': expected a full UUID, a task key (e.g. VTB-1), or an 8-character short ID"
)]
pub struct InvalidTaskRef(pub String);

pub fn is_short_id(value: &str) -> bool {
    (1..=8).contains(&value.len()) && value.chars().all(|c| c.is_ascii_hexdigit())
}

impl FromStr for TaskRef {
    type Err = InvalidTaskRef;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let value = value.trim();
        if let Ok(id) = value.parse() {
            return Ok(Self::Id(id));
        }
        if let Ok(key) = value.parse() {
            return Ok(Self::Key(key));
        }
        if is_short_id(value) {
            return Ok(Self::ShortId(value.to_ascii_lowercase()));
        }
        Err(InvalidTaskRef(value.to_string()))
    }
}

impl fmt::Display for TaskRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Id(id) => fmt::Display::fmt(id, f),
            Self::Key(key) => fmt::Display::fmt(key, f),
            Self::ShortId(prefix) => f.write_str(prefix),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::generators as gs;

    #[hegel::test(test_cases = 256)]
    fn id_round_trips_wire_string_and_short_prefix(tc: hegel::TestCase) {
        let raw = tc.draw(gs::integers::<u128>());

        let id = TaskId::from_u128(raw);
        let lower = id.to_string();
        assert_eq!(lower.parse::<TaskId>().unwrap(), id);
        assert_eq!(lower.to_ascii_uppercase().parse::<TaskId>().unwrap(), id);
        assert_eq!(serde_json::to_value(id).unwrap(), serde_json::json!(lower));
        assert_eq!(
            serde_json::from_value::<TaskId>(serde_json::json!(lower)).unwrap(),
            id
        );
        assert_eq!(id.short(), &lower[..8]);
        assert_eq!(lower.parse::<TaskRef>().unwrap(), TaskRef::Id(id));
        assert_eq!(
            id.short().parse::<TaskRef>().unwrap(),
            TaskRef::ShortId(id.short())
        );
    }

    #[hegel::test(test_cases = 256)]
    fn task_key_round_trips_case_insensitively(tc: hegel::TestCase) {
        let prefix = tc.draw(gs::from_regex("[a-zA-Z][a-zA-Z0-9]{0,9}"));
        let number = tc.draw(gs::integers::<u32>().min_value(1).max_value(999_999_999));

        let raw = format!("{prefix}-{number}");
        let expected = format!("{}-{number}", prefix.to_ascii_uppercase());
        let key: TaskKey = raw.parse().unwrap();
        assert_eq!(key.prefix(), prefix.to_ascii_uppercase());
        assert_eq!(key.number(), number);
        assert_eq!(key.to_string(), expected.as_str());
        assert_eq!(
            serde_json::to_value(&key).unwrap(),
            serde_json::json!(expected)
        );
        assert_eq!(
            &serde_json::from_value::<TaskKey>(serde_json::json!(raw)).unwrap(),
            &key
        );
        assert_eq!(raw.parse::<TaskRef>().unwrap(), TaskRef::Key(key));
    }

    #[hegel::test(test_cases = 256)]
    fn invalid_strings_are_rejected(tc: hegel::TestCase) {
        let bad = tc.draw(gs::from_regex(
            "[^0-9a-fA-F\\-]{1,16}|[0-9]{1,4}-[0-9]{1,4}",
        ));

        assert!(bad.parse::<TaskId>().is_err());
        assert!(serde_json::from_value::<TaskId>(serde_json::json!(bad)).is_err());
        assert!(bad.parse::<TaskKey>().is_err());
        assert!(bad.parse::<TaskRef>().is_err());
    }

    #[test]
    fn task_key_rejects_boundary_malformed_cases() {
        for bad in [
            "VTB",
            "VTB-0",
            "VTB-01",
            "1VTB-2",
            "ABCDEFGHIJK-1",
            "VTB-1x",
            "-1",
        ] {
            assert!(bad.parse::<TaskKey>().is_err(), "{bad}");
        }
    }
}
