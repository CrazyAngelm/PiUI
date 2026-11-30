//! The working-tree review shapes the broker reads through the host (the
//! changed files of a chat's folder and one file's diff). They are the wire
//! shapes of `workspace_review_v1`; Desktop re-exports them from `review_api`
//! so there is one definition and the JSON is unchanged.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ReviewArea {
    Staged,
    Unstaged,
    Untracked,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ReviewChange {
    Modified,
    Added,
    Deleted,
    TypeChanged,
    IntentToAdd,
    Conflict,
    Submodule,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReviewFileV1 {
    pub path: String,
    pub area: ReviewArea,
    pub change: ReviewChange,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed: Option<u64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub binary: bool,
    /// A staged rename: the path it came from (additive in v1).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub renamed_from: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum ReviewContentV1 {
    Text {
        text: String,
        hunks: usize,
        hunk_actions: bool,
    },
    Binary {
        #[serde(skip_serializing_if = "Option::is_none")]
        size: Option<u64>,
    },
    TooLarge {
        #[serde(skip_serializing_if = "Option::is_none")]
        size: Option<u64>,
    },
    Symlink {},
    Submodule {},
    Conflict {},
}
