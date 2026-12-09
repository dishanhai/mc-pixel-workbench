use std::{
    collections::{hash_map::DefaultHasher, HashSet},
    fs::{self, OpenOptions, TryLockError},
    hash::{Hash, Hasher},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::{
    workspace::{linked, read_limited},
    Error, Result,
};

const SCHEMA_VERSION: u32 = 1;
const MAX_FILE_BYTES: u64 = 256 * 1024;
const MAX_GROUPS: usize = 64;
const MAX_SWATCHES: usize = 1024;
const MAX_NAME: usize = 48;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectPalette {
    pub schema_version: u32,
    pub groups: Vec<PaletteGroup>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaletteGroup {
    pub id: String,
    pub name: String,
    pub swatches: Vec<PaletteSwatch>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaletteSwatch {
    pub id: String,
    pub name: String,
    pub rgba: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PaletteSnapshot {
    /// Opaque token for the saved file's bytes. It is not an asset revision.
    pub revision: String,
    #[serde(flatten)]
    pub palette: ProjectPalette,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PaletteCommit {
    #[serde(flatten)]
    pub snapshot: PaletteSnapshot,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swatch_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PaletteAction {
    CreateGroup {
        name: String,
    },
    RenameGroup {
        group_id: String,
        name: String,
    },
    DeleteGroup {
        group_id: String,
    },
    ReorderGroups {
        ids: Vec<String>,
    },
    AddSwatch {
        group_id: Option<String>,
        name: Option<String>,
        rgba: String,
    },
    RenameSwatch {
        group_id: String,
        swatch_id: String,
        name: String,
    },
    DeleteSwatch {
        group_id: String,
        swatch_id: String,
    },
    ReorderSwatches {
        group_id: String,
        ids: Vec<String>,
    },
}

#[derive(Debug)]
pub struct PaletteStore {
    path: PathBuf,
    // Keep the actual bytes so the write check is stronger than the UI token.
    baseline: Option<Vec<u8>>,
    snapshot: PaletteSnapshot,
}

impl PaletteStore {
    /// Opens an application-owned palette file. A missing file is an empty
    /// palette, and simply opening it never creates a directory or file.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let baseline = read_file(&path)?;
        let palette = match &baseline {
            Some(bytes) => {
                let palette = serde_json::from_slice(bytes)
                    .map_err(|err| invalid(format!("Invalid project palette: {err}")))?;
                validate(&palette)?;
                palette
            }
            None => ProjectPalette {
                schema_version: SCHEMA_VERSION,
                groups: Vec::new(),
            },
        };
        let snapshot = PaletteSnapshot {
            revision: revision(baseline.as_deref()),
            palette,
        };
        Ok(Self {
            path,
            baseline,
            snapshot,
        })
    }

    pub fn snapshot(&self) -> &PaletteSnapshot {
        &self.snapshot
    }

    /// Applies a user action to the committed palette. The snapshot is only
    /// changed after the save succeeds; no-op edits don't touch the file.
    pub fn apply(
        &mut self,
        expected_revision: &str,
        action: PaletteAction,
    ) -> Result<PaletteCommit> {
        if expected_revision != self.snapshot.revision {
            return Err(Error::PaletteConflict);
        }
        let mut palette = self.snapshot.palette.clone();
        let (group_id, swatch_id) = apply_action(&mut palette, action)?;
        if palette != self.snapshot.palette {
            validate(&palette)?;
            let bytes = serde_json::to_vec_pretty(&palette)
                .map_err(|err| invalid(format!("Cannot encode project palette: {err}")))?;
            if bytes.len() as u64 > MAX_FILE_BYTES {
                return Err(Error::Limit("Project palette is too large.".into()));
            }
            self.persist(&bytes)?;
            self.snapshot = PaletteSnapshot {
                revision: revision(Some(&bytes)),
                palette,
            };
            self.baseline = Some(bytes);
        } else {
            self.check_baseline()?;
        }
        Ok(PaletteCommit {
            snapshot: self.snapshot.clone(),
            group_id,
            swatch_id,
        })
    }

    fn check_baseline(&self) -> Result<()> {
        if read_file(&self.path)? != self.baseline {
            return Err(Error::PaletteConflict);
        }
        Ok(())
    }

    fn persist(&self, bytes: &[u8]) -> Result<()> {
        let dir = self
            .path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(dir)?;
        let mut lock_path = self.path.clone().into_os_string();
        lock_path.push(".lock");
        let lock_path = PathBuf::from(lock_path);
        check_regular_file(&lock_path)?;
        // Separate the advisory lock from the file we replace. Do not delete
        // this lock file: another workbench process may already have opened it.
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        lock.try_lock().map_err(|err| match err {
            TryLockError::WouldBlock => Error::PaletteConflict,
            TryLockError::Error(err) => err.into(),
        })?;
        self.check_baseline()?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(bytes)?;
        temp.as_file().sync_all()?;
        self.check_baseline()?;
        if self.baseline.is_some() {
            temp.persist(&self.path).map_err(|err| err.error)?;
        } else {
            temp.persist_noclobber(&self.path)
                .map_err(|err| match err.error.kind() {
                    io::ErrorKind::AlreadyExists => Error::PaletteConflict,
                    _ => err.error.into(),
                })?;
        }
        Ok(())
    }
}

fn check_regular_file(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() || linked(&meta) => {
            Err(invalid("Project palette storage must be a regular file."))
        }
        Ok(_) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

fn read_file(path: &Path) -> Result<Option<Vec<u8>>> {
    check_regular_file(path)?;
    match read_limited(path, MAX_FILE_BYTES) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(Error::Io(err)) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

fn revision(bytes: Option<&[u8]>) -> String {
    match bytes {
        None => "empty".into(),
        Some(bytes) => {
            let mut hash = DefaultHasher::new();
            bytes.hash(&mut hash);
            format!("{:016x}", hash.finish())
        }
    }
}

fn new_id() -> String {
    static NEXT_ID: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!(
        "{:x}-{:x}-{:x}",
        now.as_nanos(),
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    )
}

fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidPalette(message.into())
}

fn color(rgba: &str) -> Result<String> {
    let hex = rgba
        .strip_prefix('#')
        .filter(|hex| hex.len() == 8 && hex.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or_else(|| invalid("Project colors must use #RRGGBBAA."))?;
    if &hex[6..] == "00" {
        return Err(invalid("Fully transparent pixels aren't project swatches."));
    }
    Ok(rgba.to_ascii_uppercase())
}

fn name(value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > MAX_NAME || value.chars().any(char::is_control) {
        return Err(invalid(format!(
            "Palette names must contain 1 to {MAX_NAME} characters."
        )));
    }
    Ok(value.into())
}

fn collect_id<'a>(ids: &mut HashSet<&'a str>, id: &'a str) -> Result<()> {
    if id.is_empty()
        || id.len() > 64
        || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || !ids.insert(id)
    {
        return Err(invalid("Invalid or repeated project palette ID."));
    }
    Ok(())
}

fn validate(palette: &ProjectPalette) -> Result<()> {
    if palette.schema_version != SCHEMA_VERSION {
        return Err(invalid("Unsupported project palette version."));
    }
    if palette.groups.len() > MAX_GROUPS
        || palette
            .groups
            .iter()
            .map(|group| group.swatches.len())
            .sum::<usize>()
            > MAX_SWATCHES
    {
        return Err(Error::Limit(format!(
            "Project palette supports at most {MAX_GROUPS} groups and {MAX_SWATCHES} swatches."
        )));
    }
    let mut ids = HashSet::new();
    for group in &palette.groups {
        collect_id(&mut ids, &group.id)?;
        name(&group.name)?;
        let mut colors = HashSet::new();
        for swatch in &group.swatches {
            collect_id(&mut ids, &swatch.id)?;
            name(&swatch.name)?;
            if color(&swatch.rgba)? != swatch.rgba || !colors.insert(swatch.rgba.as_str()) {
                return Err(invalid(
                    "Malformed or duplicate color in a project palette group.",
                ));
            }
        }
    }
    Ok(())
}

fn group_mut<'a>(palette: &'a mut ProjectPalette, id: &str) -> Result<&'a mut PaletteGroup> {
    palette
        .groups
        .iter_mut()
        .find(|group| group.id == id)
        .ok_or_else(|| invalid("Project palette group no longer exists."))
}

fn swatch_index(group: &PaletteGroup, id: &str) -> Result<usize> {
    group
        .swatches
        .iter()
        .position(|swatch| swatch.id == id)
        .ok_or_else(|| invalid("Project palette swatch no longer exists."))
}

fn append_group(palette: &mut ProjectPalette, name: String) -> &mut PaletteGroup {
    palette.groups.push(PaletteGroup {
        id: new_id(),
        name,
        swatches: Vec::new(),
    });
    palette.groups.last_mut().expect("group appended")
}

fn reorder<T: Clone>(items: &mut Vec<T>, ids: &[String], id: impl Fn(&T) -> &str) -> Result<()> {
    if ids.len() != items.len() {
        return Err(invalid(
            "The new palette order must contain every item once.",
        ));
    }
    let mut seen = HashSet::new();
    let mut ordered = Vec::with_capacity(ids.len());
    for key in ids {
        if !seen.insert(key) {
            return Err(invalid("The new palette order repeats an item."));
        }
        let item = items
            .iter()
            .find(|item| id(item) == key)
            .ok_or_else(|| invalid("The new palette order contains an unknown item."))?;
        ordered.push(item.clone());
    }
    *items = ordered;
    Ok(())
}

fn apply_action(
    palette: &mut ProjectPalette,
    action: PaletteAction,
) -> Result<(Option<String>, Option<String>)> {
    match action {
        PaletteAction::CreateGroup { name: value } => {
            let group = append_group(palette, name(&value)?);
            return Ok((Some(group.id.clone()), None));
        }
        PaletteAction::RenameGroup {
            group_id,
            name: value,
        } => {
            group_mut(palette, &group_id)?.name = name(&value)?;
        }
        PaletteAction::DeleteGroup { group_id } => {
            let index = palette
                .groups
                .iter()
                .position(|group| group.id == group_id)
                .ok_or_else(|| invalid("Project palette group no longer exists."))?;
            palette.groups.remove(index);
        }
        PaletteAction::ReorderGroups { ids } => {
            reorder(&mut palette.groups, &ids, |group| &group.id)?;
        }
        PaletteAction::AddSwatch {
            group_id,
            name: value,
            rgba,
        } => {
            let rgba = color(&rgba)?;
            let group = match group_id {
                Some(id) => group_mut(palette, &id)?,
                None if palette.groups.is_empty() => {
                    append_group(palette, "\u{5e38}\u{7528}".into())
                }
                None => &mut palette.groups[0],
            };
            if let Some(swatch) = group.swatches.iter().find(|swatch| swatch.rgba == rgba) {
                return Ok((Some(group.id.clone()), Some(swatch.id.clone())));
            }
            let swatch = PaletteSwatch {
                id: new_id(),
                name: value
                    .map(|value| name(&value))
                    .transpose()?
                    .unwrap_or_else(|| rgba.clone()),
                rgba,
            };
            let receipt = (Some(group.id.clone()), Some(swatch.id.clone()));
            group.swatches.push(swatch);
            return Ok(receipt);
        }
        PaletteAction::RenameSwatch {
            group_id,
            swatch_id,
            name: value,
        } => {
            let group = group_mut(palette, &group_id)?;
            let index = swatch_index(group, &swatch_id)?;
            group.swatches[index].name = name(&value)?;
        }
        PaletteAction::DeleteSwatch {
            group_id,
            swatch_id,
        } => {
            let group = group_mut(palette, &group_id)?;
            let index = swatch_index(group, &swatch_id)?;
            group.swatches.remove(index);
        }
        PaletteAction::ReorderSwatches { group_id, ids } => {
            reorder(
                &mut group_mut(palette, &group_id)?.swatches,
                &ids,
                |swatch| &swatch.id,
            )?;
        }
    }
    Ok((None, None))
}
