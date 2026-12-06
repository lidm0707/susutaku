//! Artifacts: images and HTML pages an agent produced in chat or a card run,
//! kept after the work tree is gone so people can view and reuse them.
//! Pure model — the SQL lives in the backend's postgres adapter.

use serde::Serialize;

/// Largest file kept as an artifact (bytes); bigger files are skipped.
pub const ARTIFACT_MAX_BYTES: u64 = 5 * 1024 * 1024;
/// Most artifacts one chat turn or card run may store.
pub const ARTIFACT_MAX_PER_RUN: usize = 16;
/// Default and maximum page size for listing.
pub const ARTIFACT_LIST_DEFAULT: i64 = 60;
pub const ARTIFACT_LIST_MAX: i64 = 200;

/// File types worth showing inline. Anything else is not an artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactMedia {
    Png,
    Jpeg,
    Gif,
    Webp,
    Svg,
    Html,
}

/// What the UI does with an artifact: show a picture or run a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactDisplay {
    Image,
    Html,
}

impl ArtifactDisplay {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Html => "html",
        }
    }
}

impl ArtifactMedia {
    /// Classify by extension (case-insensitive); `None` = not an artifact.
    pub fn from_path(path: &str) -> Option<Self> {
        let ext = std::path::Path::new(path)
            .extension()
            .and_then(|e| e.to_str())?
            .to_ascii_lowercase();
        match ext.as_str() {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "gif" => Some(Self::Gif),
            "webp" => Some(Self::Webp),
            "svg" => Some(Self::Svg),
            "html" | "htm" => Some(Self::Html),
            _ => None,
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::Webp => "image/webp",
            Self::Svg => "image/svg+xml",
            Self::Html => "text/html; charset=utf-8",
        }
    }

    pub fn display(self) -> ArtifactDisplay {
        match self {
            Self::Html => ArtifactDisplay::Html,
            Self::Png | Self::Jpeg | Self::Gif | Self::Webp | Self::Svg => ArtifactDisplay::Image,
        }
    }
}

/// Where an artifact came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactSource {
    Chat,
    CardRun,
}

impl ArtifactSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::CardRun => "card_run",
        }
    }
}

/// A new artifact to store (bytes included).
#[derive(Debug, Clone)]
pub struct ArtifactNew {
    pub media: ArtifactMedia,
    /// File name shown to people (no directories).
    pub name: String,
    /// Path inside the work tree it came from.
    pub path: String,
    pub data: Vec<u8>,
    pub source: ArtifactSource,
    pub agent: String,
    pub thread_id: Option<String>,
    pub card_id: Option<i64>,
    pub project_id: Option<i64>,
}

/// Listing row: metadata only, the bytes come from the raw endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArtifactRow {
    pub id: i64,
    /// "image" | "html" — see [`ArtifactDisplay`].
    pub kind: String,
    pub name: String,
    pub path: String,
    pub mime: String,
    pub size: i64,
    /// "chat" | "card_run" — see [`ArtifactSource`].
    pub source: String,
    pub agent: String,
    pub thread_id: Option<String>,
    pub card_id: Option<i64>,
    pub project_id: Option<i64>,
    pub created_at: String,
}

/// Listing filter; every set field must match.
#[derive(Debug, Clone, Default)]
pub struct ArtifactFilter {
    pub project_id: Option<i64>,
    pub card_id: Option<i64>,
    pub thread_id: Option<String>,
    pub limit: Option<i64>,
}

impl ArtifactFilter {
    /// Page size clamped to `1..=ARTIFACT_LIST_MAX`.
    pub fn page_size(&self) -> i64 {
        self.limit
            .unwrap_or(ARTIFACT_LIST_DEFAULT)
            .clamp(1, ARTIFACT_LIST_MAX)
    }
}
