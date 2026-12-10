//! Local authority for Minecraft texture editing. All paths are relative to an explicitly opened workspace.

mod animation;
mod audit;
mod palette;
mod png_io;
mod project_palette;
mod timeline;
mod version_merge;
mod workspace;
pub use version_merge::{compare_versions, publish_version_pair, TexturePair, VersionComparison};

pub use audit::audit_snapshot;
pub use palette::{
    summarize_palette, PaletteColor, PaletteScope, PaletteSummary, MAX_PALETTE_COLORS,
};
pub use png_io::{png_region, snapshot_png};
pub use project_palette::{
    PaletteAction, PaletteCommit, PaletteGroup, PaletteSnapshot, PaletteStore, PaletteSwatch,
    ProjectPalette,
};
pub use timeline::{TimelineAction, TimelineView};
pub use workspace::{
    import_texture_files, publish_new_png, ConnectedPattern, ConnectedPreview, HealthAction,
    HealthDraft, HealthReceipt, HealthRequest, HealthRun, Workspace,
};

use serde::{Deserialize, Serialize};
use std::{fmt, io};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    InvalidAsset(String),
    InvalidPng(String),
    Busy,
    StaleRevision { expected: u64, actual: u64 },
    ExternalChange,
    PaletteConflict,
    InvalidPalette(String),
    ReadOnly(String),
    InvalidEdit(String),
    UnsupportedConnection(String),
    InvalidConnection(String),
    MissingConnectionAtlas(String),
    Limit(String),
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Io(_) => "IO_ERROR",
            Self::InvalidAsset(_) => "INVALID_ASSET",
            Self::InvalidPng(_) => "INVALID_PNG",
            Self::Busy => "WORKSPACE_BUSY",
            Self::StaleRevision { .. } => "STALE_REVISION",
            Self::ExternalChange => "EXTERNAL_CHANGE",
            Self::PaletteConflict => "PALETTE_CONFLICT",
            Self::InvalidPalette(_) => "INVALID_PALETTE",
            Self::ReadOnly(_) => "READ_ONLY",
            Self::InvalidEdit(_) => "INVALID_EDIT",
            Self::UnsupportedConnection(_) => "CTM_UNSUPPORTED",
            Self::InvalidConnection(_) => "CTM_INVALID",
            Self::MissingConnectionAtlas(_) => "CTM_ATLAS_MISSING",
            Self::Limit(_) => "LIMIT_EXCEEDED",
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "{err}"),
            Self::InvalidAsset(s)
            | Self::InvalidPng(s)
            | Self::InvalidPalette(s)
            | Self::ReadOnly(s)
            | Self::InvalidEdit(s)
            | Self::UnsupportedConnection(s)
            | Self::InvalidConnection(s)
            | Self::MissingConnectionAtlas(s)
            | Self::Limit(s) => f.write_str(s),
            Self::Busy => {
                f.write_str("This workspace is already open in another workbench session.")
            }
            Self::StaleRevision { expected, actual } => {
                write!(
                    f,
                    "Edit based on revision {expected}, but the current revision is {actual}."
                )
            }
            Self::PaletteConflict => f.write_str(
                "The project palette changed or is being saved elsewhere. Refresh it before retrying.",
            ),
            Self::ExternalChange => f.write_str(
                "The PNG or its .png.mcmeta changed on disk. Reload it before editing or saving.",
            ),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetSummary {
    pub asset_id: String,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub asset_id: String,
    /// Opaque revision for the current workspace session, not a per-asset edit count.
    pub revision: u64,
    pub width: u32,
    pub height: u32,
    /// Source PNG channel depth; 16-bit sources are 8-bit previews only.
    pub source_bit_depth: u8,
    /// Straight RGBA8 in row-major order, including the RGB of fully transparent pixels.
    pub rgba: Vec<u8>,
    pub writable: bool,
    pub alpha_writable: bool,
    pub read_only_reason: Option<String>,
    pub dirty: bool,
    pub animation: Option<Animation>,
    pub animation_error: Option<String>,
    #[serde(default)]
    pub timeline: Option<TimelineView>,
    pub can_undo: bool,
    pub can_redo: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixelEdit {
    pub x: u32,
    pub y: u32,
    pub rgba: [u8; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Animation {
    pub frame_width: u32,
    pub frame_height: u32,
    pub frames: Vec<Frame>,
    pub interpolate: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Frame {
    pub index: u32,
    pub time: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Diff {
    pub asset_id: String,
    pub revision: u64,
    /// Includes RGB changes in completely transparent pixels.
    pub changed_pixels: u32,
    pub visible_changed_pixels: u32,
    pub bounds: Option<Rect>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub rule_id: String,
    pub severity: String,
    pub certainty: String,
    pub message: String,
    pub assets: Vec<FindingAsset>,
    pub evidence: serde_json::Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FindingAsset {
    pub asset_id: String,
    /// None means the finding refers to an unopened on-disk snapshot.
    pub revision: Option<u64>,
    pub source_frame: Option<u32>,
    /// Coordinates in the original texture sheet, not the preview.
    pub roi: Option<Rect>,
}
