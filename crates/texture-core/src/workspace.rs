use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    fs::{self, File, Metadata, OpenOptions, TryLockError},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use crate::{
    animation, audit, png_io, AssetSummary, Diff, Error, Finding, PixelEdit, Rect, Result, Snapshot,
};

const LOCK_NAME: &str = ".mc-pixel-workspace.lock";
const MAX_METADATA_BYTES: u64 = 256 * 1024;
const MAX_OPEN: usize = 32;
const MAX_ASSETS: usize = 20_000;
const MAX_CHANGES: usize = 65_536;
const MAX_UNDO: usize = 64;
const MAX_UNDO_PIXELS: usize = 262_144;

#[derive(Debug)]
pub struct Workspace {
    root: PathBuf,
    documents: HashMap<String, Document>,
    recent: VecDeque<String>,
    next_revision: u64,
    // This file must not be deleted or renamed while any process holds the lock.
    _lock: File,
}

#[derive(Debug)]
struct Document {
    current: Snapshot,
    format: Option<png_io::Format>,
    initial_png: Vec<u8>,
    initial_metadata: Option<Vec<u8>>,
    saved_pixels: Vec<u8>,
    undo: VecDeque<Vec<Delta>>,
    redo: Vec<Vec<Delta>>,
}

#[derive(Debug)]
struct Delta {
    offset: usize,
    before: [u8; 4],
    after: [u8; 4],
}

pub(crate) fn linked(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // This includes directory junctions, not only symlinks.
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn asset_relative(asset_id: &str) -> Result<PathBuf> {
    if asset_id.is_empty() || !asset_id.to_ascii_lowercase().ends_with(".png") {
        return Err(Error::InvalidAsset("Choose a relative .png path.".into()));
    }
    let mut result = PathBuf::new();
    for part in asset_id.split('/') {
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.ends_with(['.', ' '])
            || part.contains(['\\', ':', '\0'])
            || part.bytes().any(|b| b.is_ascii_control())
        {
            return Err(Error::InvalidAsset("Invalid relative texture path.".into()));
        }
        // Windows device names are not regular file names, even with extensions.
        #[cfg(windows)]
        {
            let base = part.split('.').next().unwrap_or("").to_ascii_uppercase();
            if matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                || (base.starts_with("COM") || base.starts_with("LPT"))
                    && base.chars().count() == 4
                    && base.ends_with(['1', '2', '3', '4', '5', '6', '7', '8', '9', '¹', '²', '³'])
            {
                return Err(Error::InvalidAsset(
                    "Windows device paths are not assets.".into(),
                ));
            }
        }
        result.push(part);
    }
    Ok(result)
}

fn file_relative(root: &Path, path: &Path) -> Result<String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| Error::InvalidAsset("Path escapes the workspace.".into()))?;
    relative
        .iter()
        .map(|p| {
            p.to_str()
                .ok_or_else(|| Error::InvalidAsset("Asset path isn't valid UTF-8.".into()))
        })
        .collect::<Result<Vec<_>>>()
        .map(|parts| parts.join("/"))
}

fn existing_file(root: &Path, relative: &Path) -> Result<PathBuf> {
    let mut path = root.to_path_buf();
    let mut iter = relative.iter().peekable();
    while let Some(part) = iter.next() {
        path.push(part);
        let metadata = fs::symlink_metadata(&path)?;
        let valid_kind = if iter.peek().is_some() {
            metadata.is_dir()
        } else {
            metadata.is_file()
        };
        if linked(&metadata) || !valid_kind {
            return Err(Error::InvalidAsset(
                "Textures and metadata must be regular files inside the workspace, not links."
                    .into(),
            ));
        }
    }
    let path = path.canonicalize()?;
    if !path.starts_with(root) {
        return Err(Error::InvalidAsset("Path escapes the workspace.".into()));
    }
    Ok(path)
}

pub(crate) fn read_limited(path: &Path, max: u64) -> Result<Vec<u8>> {
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    if len > max {
        return Err(Error::Limit(format!("File exceeds the {max}-byte limit.")));
    }
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(Error::Limit(format!("File exceeds the {max}-byte limit.")));
    }
    Ok(bytes)
}

fn read_metadata(root: &Path, relative: &Path) -> Result<Option<Vec<u8>>> {
    // Append to the actual filename without changing its extension.
    let mut name = relative
        .file_name()
        .expect("validated relative path")
        .to_os_string();
    name.push(".mcmeta");
    let metadata = relative.with_file_name(name);
    match existing_file(root, &metadata) {
        Ok(path) => read_limited(&path, MAX_METADATA_BYTES).map(Some),
        Err(Error::Io(err)) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

impl Workspace {
    pub fn new(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref().canonicalize()?;
        if !root.is_dir() {
            return Err(Error::InvalidAsset(
                "The selected workspace isn't a directory.".into(),
            ));
        }
        let lock_path = root.join(LOCK_NAME);
        match fs::symlink_metadata(&lock_path) {
            Ok(md) if linked(&md) || !md.is_file() => {
                return Err(Error::InvalidAsset(
                    "Workspace lock is not a regular file.".into(),
                ))
            }
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        lock.try_lock().map_err(|err| match err {
            TryLockError::WouldBlock => Error::Busy,
            TryLockError::Error(err) => err.into(),
        })?;
        Ok(Self {
            root,
            documents: HashMap::new(),
            recent: VecDeque::new(),
            next_revision: 0,
            _lock: lock,
        })
    }

    pub fn list_assets(&self) -> Result<Vec<AssetSummary>> {
        let mut assets = Vec::new();
        let mut directories = vec![self.root.clone()];
        while let Some(dir) = directories.pop() {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let md = fs::symlink_metadata(entry.path())?;
                if linked(&md) || entry.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                if md.is_dir() {
                    if !matches!(
                        entry.file_name().to_str(),
                        Some("target" | "node_modules" | "build")
                    ) {
                        directories.push(entry.path());
                    }
                } else if md.is_file()
                    && entry
                        .path()
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
                {
                    if assets.len() == MAX_ASSETS {
                        return Err(Error::Limit(format!(
                            "Workspace exceeds {MAX_ASSETS} PNGs; select a narrower directory."
                        )));
                    }
                    let asset_id = file_relative(&self.root, &entry.path())?;
                    // Apply the exact same path syntax as open, including Windows special names.
                    if asset_relative(&asset_id).is_ok() {
                        assets.push(AssetSummary {
                            asset_id,
                            size_bytes: md.len(),
                        });
                    }
                }
            }
        }
        assets.sort_by(|a, b| a.asset_id.cmp(&b.asset_id));
        Ok(assets)
    }

    fn ensure_open(&mut self, asset_id: &str) -> Result<String> {
        let relative = asset_relative(asset_id)?;
        let id = if self.documents.contains_key(asset_id) {
            asset_id.to_owned()
        } else {
            file_relative(&self.root, &existing_file(&self.root, &relative)?)?
        };
        if self.documents.contains_key(&id) {
            if let Some(index) = self.recent.iter().position(|asset| asset == &id) {
                self.recent.remove(index);
            }
        } else {
            let evict = if self.documents.len() == MAX_OPEN {
                let index = self.recent.iter().enumerate()
                    .filter(|(_, asset)| !self.documents[*asset].current.dirty)
                    .min_by_key(|(_, asset)| {
                        let doc = &self.documents[*asset];
                        !doc.undo.is_empty() || !doc.redo.is_empty()
                    })
                    .map(|(index, _)| index)
                    .ok_or_else(|| Error::Limit(format!(
                        "All {MAX_OPEN} cached textures have unsaved changes. Save or undo a draft to open another."
                    )))?;
                Some(index)
            } else {
                None
            };
            // Reload a snapshot with a fresh revision even when its bytes haven't changed.
            // The evicted cache entry may still have an outstanding MCP proposal.
            let doc = Document::load(&self.root, id.clone(), self.next_revision)?;
            reserve_revision(&mut self.next_revision)?;
            if let Some(index) = evict {
                let asset = self.recent.remove(index).expect("cached asset");
                self.documents.remove(&asset);
            }
            self.documents.insert(id.clone(), doc);
        }
        self.recent.push_back(id.clone());
        Ok(id)
    }

    /// Looks up the canonical asset ID in memory without opening it, touching its
    /// eviction order or checking the disk.
    pub fn cached_snapshot(&self, asset_id: &str) -> Option<&Snapshot> {
        self.documents.get(asset_id).map(|doc| &doc.current)
    }

    /// None invalidates receipts for an asset that is not currently cached.
    pub fn cached_revision(&self, asset_id: &str) -> Option<u64> {
        self.cached_snapshot(asset_id)
            .map(|snapshot| snapshot.revision)
    }

    pub fn open(&mut self, asset_id: &str) -> Result<Snapshot> {
        let id = self.ensure_open(asset_id)?;
        Ok(self.documents[&id].current.clone())
    }

    /// Explicitly discards the old draft on success. Revision IDs never rewind.
    pub fn reload(&mut self, asset_id: &str, expected_revision: u64) -> Result<Snapshot> {
        let id = self.ensure_open(asset_id)?;
        let doc = &self.documents[&id];
        doc.check_revision(expected_revision)?;
        let replacement = Document::load(&self.root, id.clone(), self.next_revision)?;
        reserve_revision(&mut self.next_revision)?;
        let snapshot = replacement.current.clone();
        self.documents.insert(id, replacement);
        Ok(snapshot)
    }

    pub fn preview(
        &mut self,
        asset_id: &str,
        expected_revision: u64,
        edits: &[PixelEdit],
    ) -> Result<Snapshot> {
        let id = self.ensure_open(asset_id)?;
        let doc = &self.documents[&id];
        doc.check_revision(expected_revision)?;
        doc.check_disk(&self.root)?;
        let deltas = doc.deltas(edits)?;
        let mut preview = doc.current.clone();
        for delta in deltas {
            preview.rgba[delta.offset..delta.offset + 4].copy_from_slice(&delta.after);
        }
        preview.writable = false;
        preview.alpha_writable = false;
        preview.can_undo = false;
        preview.can_redo = false;
        preview.read_only_reason = Some("This is a candidate preview, not a saved texture.".into());
        preview.dirty = preview.rgba != doc.saved_pixels;
        Ok(preview)
    }

    pub fn edit(
        &mut self,
        asset_id: &str,
        expected_revision: u64,
        edits: &[PixelEdit],
    ) -> Result<Snapshot> {
        let id = self.ensure_open(asset_id)?;
        let doc = self.documents.get_mut(&id).expect("known document");
        doc.check_revision(expected_revision)?;
        doc.check_disk(&self.root)?;
        let deltas = doc.deltas(edits)?;
        if !deltas.is_empty() {
            doc.current.revision = reserve_revision(&mut self.next_revision)?;
            doc.apply(&deltas, true);
            doc.redo.clear();
            doc.undo.push_back(deltas);
            let mut count: usize = doc.undo.iter().map(Vec::len).sum();
            while doc.undo.len() > MAX_UNDO || count > MAX_UNDO_PIXELS {
                count -= doc.undo.pop_front().expect("bounded undo stack").len();
            }
            doc.refresh_flags();
        }
        Ok(doc.current.clone())
    }

    pub fn undo(&mut self, asset_id: &str, expected_revision: u64) -> Result<Snapshot> {
        self.history(asset_id, expected_revision, false)
    }

    pub fn redo(&mut self, asset_id: &str, expected_revision: u64) -> Result<Snapshot> {
        self.history(asset_id, expected_revision, true)
    }

    fn history(
        &mut self,
        asset_id: &str,
        expected_revision: u64,
        forward: bool,
    ) -> Result<Snapshot> {
        let id = self.ensure_open(asset_id)?;
        let doc = self.documents.get_mut(&id).expect("known document");
        doc.check_revision(expected_revision)?;
        doc.check_disk(&self.root)?;
        if if forward {
            !doc.redo.is_empty()
        } else {
            !doc.undo.is_empty()
        } {
            doc.current.revision = reserve_revision(&mut self.next_revision)?;
            if forward {
                let stroke = doc.redo.pop().expect("checked nonempty");
                doc.apply(&stroke, true);
                doc.undo.push_back(stroke);
            } else {
                let stroke = doc.undo.pop_back().expect("checked nonempty");
                doc.apply(&stroke, false);
                doc.redo.push(stroke);
            }
            doc.refresh_flags();
        }
        Ok(doc.current.clone())
    }

    pub fn diff(&mut self, asset_id: &str) -> Result<Diff> {
        let id = self.ensure_open(asset_id)?;
        Ok(self.documents[&id].diff())
    }

    pub fn save(&mut self, asset_id: &str, expected_revision: u64) -> Result<Snapshot> {
        let id = self.ensure_open(asset_id)?;
        let doc = self.documents.get_mut(&id).expect("known document");
        doc.check_revision(expected_revision)?;
        let path = doc.check_disk(&self.root)?;
        if !doc.current.dirty {
            return Ok(doc.current.clone());
        }
        let format = doc
            .format
            .as_ref()
            .ok_or_else(|| Error::ReadOnly("The original PNG format is read-only.".into()))?;
        let png = png_io::encode_saved(&doc.current, format)?;
        let mut temp =
            tempfile::NamedTempFile::new_in(path.parent().expect("validated file path"))?;
        temp.write_all(&png)?;
        temp.as_file().sync_all()?;
        // Check both files after encoding and staging, immediately before the atomic replace.
        if doc.check_disk(&self.root)? != path {
            return Err(Error::ExternalChange);
        }
        temp.persist(&path).map_err(|err| err.error)?;
        doc.initial_png = png;
        doc.saved_pixels.clone_from(&doc.current.rgba);
        doc.refresh_flags();
        Ok(doc.current.clone())
    }

    pub fn audit(&mut self, asset_id: Option<&str>) -> Result<Vec<Finding>> {
        let requested = asset_id.map(|id| self.ensure_open(id)).transpose()?;
        audit::workspace(self, requested.as_deref())
    }

    pub(crate) fn audit_input(&self, id: &str) -> Result<(Snapshot, Vec<u8>, bool)> {
        if let Some(doc) = self.documents.get(id) {
            doc.check_disk(&self.root)?;
            let bytes = if doc.current.dirty {
                Vec::new()
            } else {
                doc.initial_png.clone()
            };
            return Ok((doc.current.clone(), bytes, true));
        }
        let doc = Document::load(&self.root, id.to_owned(), 0)?;
        Ok((doc.current, doc.initial_png, false))
    }
}

fn reserve_revision(next: &mut u64) -> Result<u64> {
    let revision = *next;
    *next = revision
        .checked_add(1)
        .ok_or_else(|| Error::Limit("Revision counter is full; reopen the workspace.".into()))?;
    Ok(revision)
}

impl Document {
    fn load(root: &Path, id: String, revision: u64) -> Result<Self> {
        let relative = asset_relative(&id)?;
        let path = existing_file(root, &relative)?;
        let initial_png = read_limited(&path, png_io::MAX_PNG_BYTES)?;
        let initial_metadata = read_metadata(root, &relative)?;
        let decoded = png_io::decode(&initial_png)?;
        let (animation, animation_error) =
            match animation::parse(initial_metadata.as_deref(), decoded.width, decoded.height) {
                Ok(animation) => (animation, None),
                Err(error) => (None, Some(error)),
            };
        let writable = decoded.format.is_some();
        let alpha_writable = decoded
            .format
            .as_ref()
            .is_some_and(|format| format.has_alpha());
        let saved_pixels = decoded.rgba.clone();
        let current = Snapshot {
            asset_id: id,
            revision,
            width: decoded.width,
            height: decoded.height,
            source_bit_depth: decoded.source_bit_depth,
            rgba: decoded.rgba,
            writable,
            alpha_writable,
            read_only_reason: decoded.read_only_reason,
            dirty: false,
            animation,
            animation_error,
            can_undo: false,
            can_redo: false,
        };
        Ok(Self {
            current,
            format: decoded.format,
            initial_png,
            initial_metadata,
            saved_pixels,
            undo: VecDeque::new(),
            redo: Vec::new(),
        })
    }

    fn check_revision(&self, expected: u64) -> Result<()> {
        let actual = self.current.revision;
        if expected != actual {
            return Err(Error::StaleRevision { expected, actual });
        }
        Ok(())
    }

    fn check_disk(&self, root: &Path) -> Result<PathBuf> {
        let relative = asset_relative(&self.current.asset_id)?;
        let verify = || -> Result<PathBuf> {
            let path = existing_file(root, &relative)?;
            if read_limited(&path, png_io::MAX_PNG_BYTES)? != self.initial_png
                || read_metadata(root, &relative)? != self.initial_metadata
            {
                return Err(Error::ExternalChange);
            }
            Ok(path)
        };
        match verify() {
            Err(Error::Io(err)) if err.kind() == io::ErrorKind::NotFound => {
                Err(Error::ExternalChange)
            }
            Err(Error::InvalidAsset(_) | Error::Limit(_)) => Err(Error::ExternalChange),
            result => result,
        }
    }

    fn deltas(&self, edits: &[PixelEdit]) -> Result<Vec<Delta>> {
        if edits.is_empty() {
            return Ok(Vec::new());
        }
        let Some(format) = &self.format else {
            return Err(Error::ReadOnly(
                self.current.read_only_reason.clone().unwrap_or_default(),
            ));
        };
        if edits.len() > MAX_CHANGES {
            return Err(Error::Limit(format!(
                "One stroke may change at most {MAX_CHANGES} texels."
            )));
        }
        let mut offsets = BTreeMap::new();
        for edit in edits {
            if edit.x >= self.current.width || edit.y >= self.current.height {
                return Err(Error::InvalidEdit(format!(
                    "Pixel ({},{}) is outside the texture.",
                    edit.x, edit.y
                )));
            }
            if !format.has_alpha() && edit.rgba[3] != 255 {
                return Err(Error::InvalidEdit(
                    "The source is RGB; this version does not add an alpha channel on save.".into(),
                ));
            }
            let offset = ((edit.y * self.current.width + edit.x) * 4) as usize;
            offsets.insert(offset, edit.rgba);
        }
        Ok(offsets
            .into_iter()
            .filter_map(|(offset, after)| {
                let before: [u8; 4] = self.current.rgba[offset..offset + 4]
                    .try_into()
                    .expect("validated pixel");
                (before != after).then_some(Delta {
                    offset,
                    before,
                    after,
                })
            })
            .collect())
    }

    fn apply(&mut self, edits: &[Delta], forward: bool) {
        for edit in edits {
            let value = if forward { edit.after } else { edit.before };
            self.current.rgba[edit.offset..edit.offset + 4].copy_from_slice(&value);
        }
    }

    fn refresh_flags(&mut self) {
        self.current.dirty = self.current.rgba != self.saved_pixels;
        self.current.can_undo = !self.undo.is_empty();
        self.current.can_redo = !self.redo.is_empty();
    }

    fn diff(&self) -> Diff {
        let mut changed_pixels = 0;
        let mut visible_changed_pixels = 0;
        let (mut left, mut top, mut right, mut bottom) =
            (self.current.width, self.current.height, 0, 0);
        for (index, (before, after)) in self
            .saved_pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(self.current.rgba.as_chunks::<4>().0)
            .enumerate()
        {
            if before == after {
                continue;
            }
            changed_pixels += 1;
            if before[3] != 0 || after[3] != 0 {
                visible_changed_pixels += 1;
            }
            let (x, y) = (
                index as u32 % self.current.width,
                index as u32 / self.current.width,
            );
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
        }
        Diff {
            asset_id: self.current.asset_id.clone(),
            revision: self.current.revision,
            changed_pixels,
            visible_changed_pixels,
            bounds: (changed_pixels > 0).then(|| Rect {
                x: left,
                y: top,
                width: right - left,
                height: bottom - top,
            }),
        }
    }
}
