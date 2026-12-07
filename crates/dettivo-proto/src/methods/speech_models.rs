//! `speech.models.add` and `speech.models.discover` (Linux additions):
//! register a local speech model file the catalogue does not list, and
//! take in catalogue models the Hugging Face cache already holds.

use serde::{Deserialize, Serialize};

use super::speech::ModelStatus;

/// `speech.models.add` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelAddParams {
    /// The provider whose engine loads it: `whisper` (a whisper.cpp ggml
    /// `.bin`) or `parakeet` (a `.gguf`).
    pub provider: String,
    /// The absolute path of the file on this machine.
    pub path: String,
    /// The model id `[speech] model` will name; the file stem when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The name to show; the id when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

/// `speech.models.add` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelAddResult {
    /// The file under the models directory is a hard link to the source
    /// rather than a copy.
    pub linked: bool,
    /// The model's row, `source = "custom"`.
    pub model: ModelStatus,
}

/// `speech.models.discover` params.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoverParams {
    /// Link or copy every match into the models directory; without it
    /// the matches are reported and nothing changes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub apply: bool,
}

/// What happened to one match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoverState {
    /// The checksum matched; nothing changed.
    Found,
    /// Hard-linked into the models directory.
    Linked,
    /// Copied into the models directory.
    Copied,
}

/// One catalogue model found in the cache.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveredModel {
    /// The provider.
    pub provider: String,
    /// The model id.
    pub model: String,
    /// The cache file whose SHA-256 is the catalogue's.
    pub source: String,
    /// What happened to it.
    pub state: DiscoverState,
}

/// `speech.models.discover` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoverResult {
    /// The hub directory that was searched; `null` when the environment
    /// names none.
    pub hub_dir: Option<String>,
    /// Every missing catalogue model the cache holds.
    pub models: Vec<DiscoveredModel>,
}
