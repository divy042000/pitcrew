//! Task cards: the unit of work the hub hands to a worker.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Longest accepted card id. Ids become file and branch names.
const MAX_ID_LEN: usize = 64;

/// How hard a task is. The router uses it to pick a worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Difficulty {
    /// Mechanical change, such as a rename.
    Trivial,
    /// Ordinary feature work, tests or docs.
    Routine,
    /// Tricky logic or a hard bug.
    Hard,
    /// Design decisions. Stays with the hub by default.
    Architectural,
}

/// How much damage a wrong change could do.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    /// Easy to notice and undo.
    #[default]
    Low,
    /// Needs a careful review.
    Medium,
    /// Touches security, data or money.
    High,
}

/// What sort of work a card is. Autonomy and routing can differ by kind.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum CardKind {
    /// New behaviour.
    #[default]
    Feature,
    /// A bug fix.
    Fix,
    /// Tests only.
    Tests,
    /// Documentation only.
    Docs,
    /// A change that keeps behaviour the same.
    Refactor,
    /// Upkeep, such as formatting or a version bump.
    Chore,
}

impl CardKind {
    /// Every kind, in the order shown to people.
    pub const ALL: [Self; 6] = [
        Self::Feature,
        Self::Fix,
        Self::Tests,
        Self::Docs,
        Self::Refactor,
        Self::Chore,
    ];

    /// The name used in files.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Feature => "feature",
            Self::Fix => "fix",
            Self::Tests => "tests",
            Self::Docs => "docs",
            Self::Refactor => "refactor",
            Self::Chore => "chore",
        }
    }
}

/// An interface fixed before coding, so that cards done side by side fit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Contract {
    /// What it is, such as `function`, `http` or `data`.
    pub kind: String,
    /// Its name, such as `orders::list` or `GET /orders`.
    pub name: String,
    /// The exact signature or shape.
    pub shape: String,
}

/// What must be true for a card to be done.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Acceptance {
    /// Commands that must exit with status 0 in the job's worktree.
    #[serde(default)]
    pub commands: Vec<String>,
    /// Conditions a reviewer checks by reading the change.
    #[serde(default)]
    pub criteria: Vec<String>,
}

/// A worker forced by the hub instead of chosen by the router.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Target {
    /// Runner name, such as `codex`.
    pub cli: String,
    /// Model name; the runner's default when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// One small, self-contained piece of work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TaskCard {
    /// Unique id: ASCII letters, digits, `-` and `_` only.
    pub id: String,
    /// Short name.
    pub title: String,
    /// What the worker must achieve.
    pub goal: String,
    /// Paths in the brain with background, such as `prd.md#orders-api`.
    #[serde(default)]
    pub context_refs: Vec<String>,
    /// Files the worker is expected to change.
    #[serde(default)]
    pub files_in_scope: Vec<String>,
    /// How to tell the card is done.
    pub acceptance: Acceptance,
    /// How hard the task is.
    pub difficulty: Difficulty,
    /// How much damage a wrong change could do.
    #[serde(default)]
    pub risk: Risk,
    /// Ids of cards that must be merged first.
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Forces a worker; the router decides when absent.
    #[serde(default)]
    pub target: Option<Target>,
    /// Interfaces this card provides or relies on.
    #[serde(default)]
    pub contracts: Vec<Contract>,
    /// Files and folders the worker must not change.
    #[serde(default)]
    pub do_not_change: Vec<String>,
    /// What sort of work this is.
    #[serde(default)]
    pub kind: CardKind,
    /// The epic this card belongs to, if any.
    #[serde(default)]
    pub epic: Option<String>,
    /// Where the card's tests go. QA writes them before the code, and the coder
    /// can't change them.
    #[serde(default)]
    pub frozen_tests: Vec<String>,
    /// For background work: the position in `[backlog] goals` this card serves.
    #[serde(default)]
    pub backlog_goal: Option<usize>,
}

/// Why a card was rejected.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CardError {
    /// The id can't be used as a file and branch name.
    #[error(
        "card id `{0}` is invalid: use 1-{MAX_ID_LEN} ASCII letters, digits, `-` or `_`, starting with a letter or digit"
    )]
    BadId(String),
    /// A required text field is blank.
    #[error("card `{id}`: `{field}` must not be empty")]
    Empty {
        /// Card id.
        id: String,
        /// Field name.
        field: &'static str,
    },
    /// There is no way to tell when the card is done.
    #[error("card `{0}`: `acceptance` needs at least one command or criterion")]
    NoAcceptance(String),
    /// The card lists itself as a dependency.
    #[error("card `{0}` depends on itself")]
    SelfDependency(String),
    /// A test path points outside the project.
    #[error("card `{id}`: frozen test path `{path}` must be a relative path inside the project")]
    BadTestPath {
        /// Card id.
        id: String,
        /// The path.
        path: String,
    },
    /// The epic can't be used as a file name.
    #[error(
        "epic `{0}` is invalid: use 1-{MAX_ID_LEN} ASCII letters, digits, `-` or `_`, starting with a letter or digit"
    )]
    BadEpic(String),
}

/// Whether `id` is safe to use in file and branch names.
#[must_use]
pub fn is_valid_id(id: &str) -> bool {
    id.len() <= MAX_ID_LEN
        && id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

impl TaskCard {
    /// Checks the rules that the types alone can't express.
    pub fn validate(&self) -> Result<(), CardError> {
        for id in std::iter::once(&self.id).chain(&self.depends_on) {
            if !is_valid_id(id) {
                return Err(CardError::BadId(id.clone()));
            }
        }
        for (field, value) in [("title", &self.title), ("goal", &self.goal)] {
            if value.trim().is_empty() {
                return Err(CardError::Empty {
                    id: self.id.clone(),
                    field,
                });
            }
        }
        let blank = |v: &[String]| v.iter().all(|s| s.trim().is_empty());
        if blank(&self.acceptance.commands) && blank(&self.acceptance.criteria) {
            return Err(CardError::NoAcceptance(self.id.clone()));
        }
        if self.depends_on.contains(&self.id) {
            return Err(CardError::SelfDependency(self.id.clone()));
        }
        let inside = |p: &str| {
            let path = std::path::Path::new(p);
            !p.trim().is_empty()
                && path
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
        };
        if let Some(path) = self.frozen_tests.iter().find(|p| !inside(p)) {
            return Err(CardError::BadTestPath {
                id: self.id.clone(),
                path: path.clone(),
            });
        }
        if let Some(epic) = self.epic.as_ref().filter(|e| !is_valid_id(e)) {
            return Err(CardError::BadEpic(epic.clone()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn card() -> TaskCard {
        TaskCard {
            id: "C-0007".into(),
            title: "Add pagination".into(),
            goal: "Pages of 50 with a cursor.".into(),
            context_refs: vec![],
            files_in_scope: vec!["src/orders.rs".into()],
            acceptance: Acceptance {
                commands: vec!["cargo test".into()],
                criteria: vec![],
            },
            difficulty: Difficulty::Routine,
            risk: Risk::Low,
            depends_on: vec![],
            target: None,
            contracts: vec![],
            do_not_change: vec![],
            kind: CardKind::default(),
            epic: None,
            frozen_tests: vec![],
            backlog_goal: None,
        }
    }

    #[test]
    fn valid_card_round_trips() {
        let card = card();
        card.validate().unwrap();
        let json = serde_json::to_string(&card).unwrap();
        assert_eq!(serde_json::from_str::<TaskCard>(&json).unwrap(), card);
    }

    #[test]
    fn ids_that_could_escape_a_folder_are_rejected() {
        for bad in [
            "",
            "../x",
            "a/b",
            "a\\b",
            "-rf",
            "a b",
            "é",
            &"a".repeat(65),
        ] {
            let mut c = card();
            c.id = bad.to_string();
            assert!(matches!(c.validate(), Err(CardError::BadId(_))), "{bad:?}");
        }
        let mut c = card();
        c.depends_on = vec!["../up".into()];
        assert!(matches!(c.validate(), Err(CardError::BadId(_))));
    }

    #[test]
    fn blank_fields_and_self_dependency_are_rejected() {
        let mut c = card();
        c.goal = "  ".into();
        assert!(matches!(
            c.validate(),
            Err(CardError::Empty { field: "goal", .. })
        ));
        let mut c = card();
        c.acceptance.commands = vec![" ".into()];
        assert!(matches!(c.validate(), Err(CardError::NoAcceptance(_))));
        let mut c = card();
        c.depends_on = vec![c.id.clone()];
        assert!(matches!(c.validate(), Err(CardError::SelfDependency(_))));
    }

    #[test]
    fn a_bad_epic_is_rejected() {
        let mut c = card();
        c.epic = Some("../up".into());
        assert!(matches!(c.validate(), Err(CardError::BadEpic(_))));
        c.epic = Some("orders-api".into());
        assert!(c.validate().is_ok());
    }

    #[test]
    fn frozen_test_paths_must_stay_inside_the_project() {
        for bad in ["../x.rs", "/etc/x", "", "a/../../b"] {
            let mut c = card();
            c.frozen_tests = vec![bad.into()];
            assert!(
                matches!(c.validate(), Err(CardError::BadTestPath { .. })),
                "{bad:?}"
            );
        }
        let mut c = card();
        c.frozen_tests = vec!["tests/orders.rs".into(), "tests/data".into()];
        assert!(c.validate().is_ok());
    }

    #[test]
    fn old_cards_without_a_kind_still_load() {
        let json = r#"{"id":"a","title":"t","goal":"g","acceptance":{"criteria":["x"]},"difficulty":"routine"}"#;
        let c: TaskCard = serde_json::from_str(json).unwrap();
        assert_eq!(c.kind, CardKind::Feature);
        assert_eq!(c.epic, None);
    }

    #[test]
    fn card_schema_is_stable() {
        insta::assert_json_snapshot!(schemars::schema_for!(TaskCard));
    }
}
